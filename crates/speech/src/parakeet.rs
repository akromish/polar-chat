use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use transcribe_cpp::{
    Model, ParakeetBufferedStreamOptions, RunOptions, Session, StreamExtension, StreamOptions,
};

use crate::model::ModelFile;
use crate::recording::Recording;
use crate::worker::{Next, Recognizer, Worker};
use crate::{Dictate, SAMPLE_RATE, microphone};

const LIVE_LEFT_MS: i32 = 5_600;

const LIVE_CHUNK_MS: i32 = 560;

const LIVE_RIGHT_MS: i32 = 560;

const WARM_UP_SECONDS: usize = 8;

pub struct Parakeet {
    worker: Worker,
}

impl Parakeet {
    pub fn new(models: PathBuf) -> Self {
        transcribe_cpp::disable_logging();
        Self {
            worker: Worker::start(
                models,
                ModelFile::parakeet(),
                Engine::load,
                microphone::open,
            ),
        }
    }
}

impl Dictate for Parakeet {
    fn prepare(&self) {
        self.worker.prepare();
    }

    fn start(&self, words: Vec<String>) -> Recording {
        self.worker.record(words)
    }
}

pub(crate) struct Engine {
    session: Session,
}

impl Engine {
    pub(crate) fn load(path: &Path) -> Result<Self> {
        let model = Model::load(path).context("loading the speech model")?;
        let mut session = model.session()?;
        session.run(
            &vec![0.; SAMPLE_RATE as usize * WARM_UP_SECONDS],
            &RunOptions::default(),
        )?;
        Ok(Self { session })
    }
}

impl Recognizer for Engine {
    fn listen(
        &mut self,
        next: &mut dyn FnMut() -> Next,
        heard: &mut dyn FnMut(String),
    ) -> Result<Option<Vec<f32>>> {
        let options = StreamOptions {
            family: Some(StreamExtension::ParakeetBuffered(
                ParakeetBufferedStreamOptions {
                    left_ms: Some(LIVE_LEFT_MS),
                    chunk_ms: Some(LIVE_CHUNK_MS),
                    right_ms: Some(LIVE_RIGHT_MS),
                },
            )),
            ..Default::default()
        };
        let mut stream = self.session.stream(&RunOptions::default(), &options)?;
        let mut speech = Vec::new();
        loop {
            match next() {
                Next::Audio(samples) => {
                    let update = stream.feed(&samples)?;
                    speech.extend(samples);
                    if update.committed_changed || update.tentative_changed {
                        heard(stream.text().full.trim().to_owned());
                    }
                }
                Next::End => return Ok(Some(speech)),
                Next::Cancelled => return Ok(None),
            }
        }
    }

    fn transcribe(&mut self, speech: &[f32], words: &[String]) -> Result<String> {
        let options = RunOptions {
            vocabulary: words.to_vec(),
            ..Default::default()
        };
        Ok(self.session.run(speech, &options)?.text.trim().to_owned())
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use std::process::Command;
    use std::time::Instant;

    use super::*;
    use crate::recording::recording;

    const CHUNK: usize = SAMPLE_RATE as usize / 10;

    fn spoken(text: &str) -> Vec<f32> {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("spoken.wav");
        let said = Command::new("/usr/bin/say")
            .args(["-v", "Samantha", "--data-format=LEI16@16000", "-o"])
            .arg(&file)
            .arg(text)
            .status()
            .unwrap();
        assert!(said.success());
        let bytes = std::fs::read(&file).unwrap();
        let data = bytes.windows(4).position(|name| name == b"data").unwrap() + 8;
        bytes[data..]
            .as_chunks()
            .0
            .iter()
            .map(|pair| f32::from(i16::from_le_bytes(*pair)) / 32_768.)
            .collect()
    }

    #[test]
    #[ignore = "downloads and runs the real speech model"]
    fn live_speech_is_heard_while_it_is_spoken_and_written_down_after() {
        let models = std::env::var_os("POLAR_CODE_SPEECH_MODELS").map_or_else(
            || std::env::temp_dir().join("polar-code-speech"),
            PathBuf::from,
        );
        let file = ModelFile::parakeet();
        if !file.is_in(&models) {
            let (_recording, session) = recording();
            file.download(&models, &session).unwrap();
        }
        transcribe_cpp::disable_logging();
        let started = Instant::now();
        let mut engine = Engine::load(&file.path(&models)).unwrap();
        println!("loaded in {:?}", started.elapsed());

        let speech = spoken(
            "Rebase the worktree onto main, then run cargo clippy and fix the warnings in the harness crate.",
        );
        let mut chunks = speech.chunks(CHUNK);
        let mut live = Vec::new();
        let started = Instant::now();
        let kept = engine
            .listen(
                &mut || match chunks.next() {
                    Some(chunk) => Next::Audio(chunk.to_vec()),
                    None => Next::End,
                },
                &mut |text| live.push(text),
            )
            .unwrap()
            .unwrap();
        println!(
            "heard {:.1}s live in {:?}: {live:#?}",
            speech.len() as f32 / SAMPLE_RATE as f32,
            started.elapsed()
        );
        assert_eq!(kept, speech);
        assert!(live.len() > 3);
        assert!(live[0].to_lowercase().contains("re"));

        let started = Instant::now();
        let text = engine
            .transcribe(&kept, &["worktree".into(), "clippy".into()])
            .unwrap();
        println!("wrote it down in {:?}: {text}", started.elapsed());
        let text = text.to_lowercase();
        for word in ["worktree", "cargo clippy", "harness crate"] {
            assert!(text.contains(word), "{word} is missing from {text}");
        }

        let minutes: Vec<f32> = speech
            .iter()
            .copied()
            .cycle()
            .take(5 * 60 * SAMPLE_RATE as usize)
            .collect();
        let started = Instant::now();
        let text = engine.transcribe(&minutes, &[]).unwrap();
        println!(
            "wrote five minutes down in {:?}: {} words",
            started.elapsed(),
            text.split_whitespace().count()
        );
        assert!(text.matches("main").count() > 30);
    }
}
