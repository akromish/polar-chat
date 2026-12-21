use std::path::Path;
use std::sync::Arc;

use polar_speech::{Dictate, Recording};

const MOST_FOLDERS: usize = 100;

pub struct Dictation {
    engine: Option<Arc<dyn Dictate>>,
    words: Vec<String>,
    folders: Vec<String>,
}

impl Dictation {
    pub fn new(engine: Option<Arc<dyn Dictate>>, words: Vec<String>, working_dir: &Path) -> Self {
        Self {
            engine,
            words,
            folders: folder_names(working_dir),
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

fn folder_names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.'))
        .collect();
    names.sort();
    names.truncate(MOST_FOLDERS);
    names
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

    #[test]
    fn projects_are_the_visible_folders() {
        let folder = tempfile::tempdir().unwrap();
        for name in ["polar-chat", "arc2zen", ".git"] {
            std::fs::create_dir(folder.path().join(name)).unwrap();
        }
        std::fs::write(folder.path().join("AGENTS.md"), "").unwrap();
        assert_eq!(folder_names(folder.path()), ["arc2zen", "polar-chat"]);
        assert!(folder_names(&folder.path().join("missing")).is_empty());
    }
}
