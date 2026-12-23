use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, OnceLock};
use std::thread;

type Recording = Arc<[u8]>;

#[derive(Default)]
pub struct Speaker(OnceLock<Sender<Recording>>);

impl Speaker {
    pub fn play(&self, recording: Recording) {
        let queue = self.0.get_or_init(|| {
            let (queue, recordings) = channel();
            thread::spawn(move || play_each(recordings));
            queue
        });
        queue.send(recording).ok();
    }
}

#[cfg(target_os = "macos")]
fn play_each(recordings: Receiver<Recording>) {
    use objc2::AnyThread;
    use objc2::rc::{Retained, autoreleasepool};
    use objc2_avf_audio::AVAudioPlayer;
    use objc2_foundation::NSData;

    let mut playing: Option<Retained<AVAudioPlayer>> = None;
    for recording in recordings {
        autoreleasepool(|_| {
            if let Some(before) = playing.take() {
                unsafe { before.stop() };
            }
            let sound = NSData::with_bytes(&recording);
            let player =
                unsafe { AVAudioPlayer::initWithData_error(AVAudioPlayer::alloc(), &sound) };
            playing = player.ok().filter(|player| unsafe { player.play() });
        });
    }
}

#[cfg(not(target_os = "macos"))]
fn play_each(recordings: Receiver<Recording>) {
    recordings.into_iter().for_each(drop);
}
