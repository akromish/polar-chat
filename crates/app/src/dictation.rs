use std::path::Path;
use std::sync::Arc;

use gpui::{Entity, WeakEntity};
use polar_core::paths;
use polar_speech::{Dictate, Recording};

use crate::message_input::MessageInput;

const MOST_FOLDERS: usize = 100;

pub struct Dictation {
    engine: Option<Arc<dyn Dictate>>,
    words: Vec<String>,
    folders: Vec<String>,
    composer: Option<WeakEntity<MessageInput>>,
}

impl Dictation {
    pub fn new(
        engine: Option<Arc<dyn Dictate>>,
        words: Vec<String>,
        working_dir: Option<&Path>,
    ) -> Self {
        let mut folders = working_dir.map(paths::visible_folders).unwrap_or_default();
        folders.truncate(MOST_FOLDERS);
        Self {
            engine,
            words,
            folders,
            composer: None,
        }
    }

    pub fn set_words(&mut self, words: Vec<String>) {
        self.words = words;
    }

    pub fn is_offered(&self) -> bool {
        self.engine.is_some()
    }

    pub fn prepare(&self) {
        if let Some(engine) = &self.engine {
            engine.prepare();
        }
    }

    pub fn start(&self) -> Option<Recording> {
        let mut words = self.words.clone();
        words.extend(self.folders.iter().cloned());
        Some(self.engine.as_ref()?.start(words))
    }

    pub fn hand_to(&mut self, composer: &Entity<MessageInput>) -> Option<Entity<MessageInput>> {
        let earlier = self.composer.replace(composer.downgrade())?;
        earlier.upgrade().filter(|earlier| earlier != composer)
    }
}

pub fn parse_words(text: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for word in text.split([',', '\n']).map(str::trim) {
        if !word.is_empty() && !words.iter().any(|known| known == word) {
            words.push(word.to_owned());
        }
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_separated_by_commas_or_lines_and_kept_once() {
        assert_eq!(
            parse_words(" GPUI, serde,,\nBetter Auth\nserde "),
            ["GPUI", "serde", "Better Auth"]
        );
        assert!(parse_words(" \n,").is_empty());
    }
}
