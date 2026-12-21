mod microphone;
mod model;
mod parakeet;
mod recording;
mod resample;
mod worker;

pub use parakeet::Parakeet;
pub use recording::{Event, Recording, Session, Stop, recording};

pub const SAMPLE_RATE: u32 = 16_000;

pub trait Dictate: Send + Sync {
    fn prepare(&self);

    fn start(&self, words: Vec<String>) -> Recording;
}
