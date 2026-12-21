use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use async_channel::{Receiver, Sender};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Downloading { received: u64, total: u64 },
    Downloaded,
    Listening,
    Heard(String),
    Finishing,
    Finished(String),
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    Finish,
    Cancel,
}

const RUNNING: u8 = 0;
const FINISH: u8 = 1;
const CANCEL: u8 = 2;

pub struct Recording {
    stop: Arc<AtomicU8>,
    events: Receiver<Event>,
}

impl Recording {
    pub fn events(&self) -> Receiver<Event> {
        self.events.clone()
    }

    pub fn finish(&self) {
        self.stop.fetch_max(FINISH, Ordering::Relaxed);
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.stop.store(CANCEL, Ordering::Relaxed);
    }
}

#[derive(Clone)]
pub struct Session {
    stop: Arc<AtomicU8>,
    events: Sender<Event>,
}

impl Session {
    pub fn stop(&self) -> Option<Stop> {
        match self.stop.load(Ordering::Relaxed) {
            RUNNING => None,
            FINISH => Some(Stop::Finish),
            _ => Some(Stop::Cancel),
        }
    }

    pub fn cancelled(&self) -> bool {
        self.stop() == Some(Stop::Cancel)
    }

    pub fn send(&self, event: Event) {
        self.events.try_send(event).ok();
    }
}

pub fn recording() -> (Recording, Session) {
    let stop = Arc::new(AtomicU8::new(RUNNING));
    let (sender, events) = async_channel::unbounded();
    let recording = Recording {
        stop: stop.clone(),
        events,
    };
    let session = Session {
        stop,
        events: sender,
    };
    (recording, session)
}
