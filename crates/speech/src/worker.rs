use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use anyhow::Result;

use crate::SAMPLE_RATE;
use crate::model::ModelFile;
use crate::recording::{Event, Recording, Session, Stop, recording};

const LONGEST_SECONDS: usize = 5 * 60;

const SHORTEST_SECONDS: f32 = 0.3;

const SILENCE: f32 = 1e-4;

const UNLOAD_AFTER: Duration = Duration::from_secs(10 * 60);

const STOP_CHECK: Duration = Duration::from_millis(30);

const NO_SOUND: &str = "No sound came from the microphone. Check that it is on and chosen in System Settings, under Sound.";

pub(crate) enum Next {
    Audio(Vec<f32>),
    End,
    Cancelled,
}

pub(crate) trait Recognizer {
    fn listen(
        &mut self,
        next: &mut dyn FnMut() -> Next,
        heard: &mut dyn FnMut(String),
    ) -> Result<Option<Vec<f32>>>;

    fn transcribe(&mut self, speech: &[f32], words: &[String]) -> Result<String>;
}

pub(crate) trait Source {
    fn wait(&mut self, longest: Duration) -> Option<Vec<f32>>;
}

enum Command {
    Prepare,
    Record(Session, Vec<String>),
}

pub(crate) struct Worker {
    commands: Sender<Command>,
}

impl Worker {
    pub(crate) fn start<R: Recognizer>(
        models: PathBuf,
        file: ModelFile,
        load: impl Fn(&Path) -> Result<R> + Send + 'static,
        open: impl Fn(&Session) -> Result<Option<Box<dyn Source>>> + Send + 'static,
    ) -> Self {
        let (commands, received) = mpsc::channel();
        thread::Builder::new()
            .name("dictation".into())
            .spawn(move || {
                Desk {
                    models,
                    file,
                    load,
                    open,
                    recognizer: None,
                }
                .run(received)
            })
            .expect("a thread can be started");
        Self { commands }
    }

    pub(crate) fn prepare(&self) {
        self.commands.send(Command::Prepare).ok();
    }

    pub(crate) fn record(&self, words: Vec<String>) -> Recording {
        let (recording, session) = recording();
        if let Err(refused) = self.commands.send(Command::Record(session, words))
            && let Command::Record(session, _) = refused.0
        {
            session.send(Event::Failed(
                "Dictation stopped working. Restart Polar Code to use it again.".into(),
            ));
        }
        recording
    }
}

struct Desk<R, L, O> {
    models: PathBuf,
    file: ModelFile,
    load: L,
    open: O,
    recognizer: Option<R>,
}

impl<R, L, O> Desk<R, L, O>
where
    R: Recognizer,
    L: Fn(&Path) -> Result<R>,
    O: Fn(&Session) -> Result<Option<Box<dyn Source>>>,
{
    fn run(mut self, commands: Receiver<Command>) {
        loop {
            match commands.recv_timeout(UNLOAD_AFTER) {
                Ok(Command::Prepare) => {
                    if self.file.is_in(&self.models) {
                        self.recognizer().ok();
                    }
                }
                Ok(Command::Record(session, words)) => {
                    if session.cancelled() {
                        continue;
                    }
                    if let Err(error) = self.record(&session, &words) {
                        session.send(Event::Failed(format!("{error:#}")));
                    }
                }
                Err(RecvTimeoutError::Timeout) => self.recognizer = None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    fn recognizer(&mut self) -> Result<&mut R> {
        let recognizer = match self.recognizer.take() {
            Some(recognizer) => recognizer,
            None => (self.load)(&self.file.path(&self.models))?,
        };
        Ok(self.recognizer.insert(recognizer))
    }

    fn record(&mut self, session: &Session, words: &[String]) -> Result<()> {
        if !self.file.is_in(&self.models) {
            self.file
                .download(&self.models, session)
                .map_err(|error| error.context("Could not download the speech model"))?;
            if !session.cancelled() {
                session.send(Event::Downloaded);
            }
            return Ok(());
        }
        let Some(source) = (self.open)(session)? else {
            return Ok(());
        };
        session.send(Event::Listening);

        let mut source = Some(source);
        let mut samples = 0;
        let mut next = || {
            let stop = session.stop();
            if stop == Some(Stop::Cancel) {
                source = None;
                return Next::Cancelled;
            }
            let Some(open) = &mut source else {
                return Next::End;
            };
            let audio = open.wait(STOP_CHECK);
            samples += audio.as_ref().map_or(0, Vec::len);
            if audio.is_none()
                || stop == Some(Stop::Finish)
                || samples >= LONGEST_SECONDS * SAMPLE_RATE as usize
            {
                source = None;
                session.send(Event::Finishing);
            }
            Next::Audio(audio.unwrap_or_default())
        };
        let recognizer = self.recognizer()?;
        let heard = recognizer.listen(&mut next, &mut |text| session.send(Event::Heard(text)))?;
        let Some(speech) = heard else {
            return Ok(());
        };
        if (speech.len() as f32) < SHORTEST_SECONDS * SAMPLE_RATE as f32 {
            session.send(Event::Finished(String::new()));
            return Ok(());
        }
        if speech.iter().all(|sample| sample.abs() < SILENCE) {
            session.send(Event::Failed(NO_SOUND.into()));
            return Ok(());
        }
        let text = recognizer.transcribe(&speech, words)?;
        session.send(Event::Finished(text));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    struct Counter;

    impl Recognizer for Counter {
        fn listen(
            &mut self,
            next: &mut dyn FnMut() -> Next,
            heard: &mut dyn FnMut(String),
        ) -> Result<Option<Vec<f32>>> {
            let mut speech = Vec::new();
            loop {
                match next() {
                    Next::Audio(samples) => {
                        speech.extend(samples);
                        heard(format!("{} so far", speech.len()));
                    }
                    Next::End => return Ok(Some(speech)),
                    Next::Cancelled => return Ok(None),
                }
            }
        }

        fn transcribe(&mut self, speech: &[f32], words: &[String]) -> Result<String> {
            Ok(format!("{} samples, {}", speech.len(), words.join("+")))
        }
    }

    struct Tone {
        level: f32,
        chunk: usize,
        left: Option<usize>,
        open: Arc<AtomicUsize>,
    }

    impl Source for Tone {
        fn wait(&mut self, _: Duration) -> Option<Vec<f32>> {
            thread::sleep(Duration::from_millis(1));
            if let Some(left) = &mut self.left {
                *left = left.checked_sub(1)?;
            }
            Some(vec![self.level; self.chunk])
        }
    }

    impl Drop for Tone {
        fn drop(&mut self) {
            self.open.fetch_sub(1, Ordering::SeqCst);
        }
    }

    struct Desktop {
        worker: Worker,
        open: Arc<AtomicUsize>,
        loads: Arc<AtomicUsize>,
        _models: tempfile::TempDir,
    }

    fn desktop(level: f32, chunk: usize, left: Option<usize>) -> Desktop {
        let models = tempfile::tempdir().unwrap();
        std::fs::write(models.path().join("model"), b"model").unwrap();
        let file = ModelFile {
            name: "model".into(),
            url: "http://127.0.0.1:1/unused".into(),
            bytes: 5,
            sha256: String::new(),
        };
        let open = Arc::new(AtomicUsize::new(0));
        let loads = Arc::new(AtomicUsize::new(0));
        let worker = Worker::start(
            models.path().to_owned(),
            file,
            {
                let loads = loads.clone();
                move |_: &Path| {
                    loads.fetch_add(1, Ordering::SeqCst);
                    Ok(Counter)
                }
            },
            {
                let open = open.clone();
                move |_: &Session| {
                    open.fetch_add(1, Ordering::SeqCst);
                    Ok(Some(Box::new(Tone {
                        level,
                        chunk,
                        left,
                        open: open.clone(),
                    }) as Box<dyn Source>))
                }
            },
        );
        Desktop {
            worker,
            open,
            loads,
            _models: models,
        }
    }

    fn until(recording: &Recording, wanted: impl Fn(&Event) -> bool) -> Event {
        let events = recording.events();
        loop {
            let event = events.recv_blocking().expect("the recording goes on");
            if wanted(&event) {
                return event;
            }
        }
    }

    fn ended(event: &Event) -> bool {
        matches!(event, Event::Finished(_) | Event::Failed(_))
    }

    #[test]
    fn finishing_closes_the_microphone_and_transcribes_all_of_it_with_the_words() {
        let desktop = desktop(0.5, 1_600, None);
        let recording = desktop.worker.record(vec!["GPUI".into(), "serde".into()]);
        until(&recording, |event| *event == Event::Listening);
        let Event::Heard(heard) = until(
            &recording,
            |event| matches!(event, Event::Heard(text) if text == "8000 so far"),
        ) else {
            unreachable!()
        };
        assert_eq!(heard, "8000 so far");
        assert_eq!(desktop.open.load(Ordering::SeqCst), 1);
        recording.finish();
        until(&recording, |event| *event == Event::Finishing);
        assert_eq!(desktop.open.load(Ordering::SeqCst), 0);
        let Event::Finished(text) = until(&recording, ended) else {
            panic!("it finishes")
        };
        assert!(text.ends_with("samples, GPUI+serde"), "{text}");
    }

    #[test]
    fn dropping_a_recording_closes_the_microphone_and_the_model_stays_for_the_next() {
        let desktop = desktop(0.5, 1_600, None);
        let recording = desktop.worker.record(Vec::new());
        until(&recording, |event| *event == Event::Listening);
        let events = recording.events();
        drop(recording);
        while let Ok(event) = events.recv_blocking() {
            assert!(!ended(&event));
        }
        assert_eq!(desktop.open.load(Ordering::SeqCst), 0);

        let next = desktop.worker.record(Vec::new());
        until(&next, |event| *event == Event::Listening);
        next.finish();
        until(&next, ended);
        assert_eq!(desktop.loads.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_recording_ends_by_itself_when_the_microphone_goes_or_after_five_minutes() {
        let unplugged = desktop(0.5, 1_600, Some(5));
        let recording = unplugged.worker.record(Vec::new());
        assert_eq!(
            until(&recording, ended),
            Event::Finished("8000 samples, ".into())
        );

        let minute = 60 * SAMPLE_RATE as usize;
        let endless = desktop(0.5, minute, None);
        let recording = endless.worker.record(Vec::new());
        assert_eq!(
            until(&recording, ended),
            Event::Finished(format!("{} samples, ", 5 * minute))
        );
        assert_eq!(endless.open.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn silence_is_a_problem_and_a_slip_of_the_finger_is_nothing() {
        let silent = desktop(0., 1_600, Some(20));
        let recording = silent.worker.record(Vec::new());
        assert_eq!(until(&recording, ended), Event::Failed(NO_SOUND.into()));

        let short = desktop(0.5, 1_600, Some(1));
        let recording = short.worker.record(Vec::new());
        assert_eq!(until(&recording, ended), Event::Finished(String::new()));
    }
}
