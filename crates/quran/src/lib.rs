mod content;
mod font;
mod key;
mod keychain;
mod library;
#[cfg(any(test, feature = "test-support"))]
pub mod made_up;
mod search;
mod service;

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

pub use font::{Drawing, Font, FontId, Glyph, Palette, Shaped};
pub use key::VerseKey;
pub use keychain::{KeyStore, Keychain, Keys};
pub use library::{Library, QuranSource, Saved};
pub use search::Found;
pub use service::Problem;

pub const PAGES: u16 = 604;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontName {
    SurahNames,
    Page(u16),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Quran {
    surahs: Vec<Surah>,
    centered_lines: HashSet<(u16, u16)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Surah {
    pub number: u8,
    pub name: String,
    pub arabic_name: String,
    pub revealed_in: String,
    pub opens_with_basmala: bool,
    pub verses: Vec<Verse>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Verse {
    pub number: u16,
    pub page: u16,
    pub words: Vec<Word>,
    pub translation: String,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Word {
    pub text: String,
    pub line: u16,
}

impl Quran {
    pub fn surahs(&self) -> &[Surah] {
        &self.surahs
    }

    pub fn surah(&self, number: u8) -> Option<&Surah> {
        self.surahs.get(usize::from(number).checked_sub(1)?)
    }

    pub fn verse(&self, key: VerseKey) -> Option<&Verse> {
        self.surah(key.surah)?.verse(key.verse)
    }

    pub fn basmala(&self) -> &[Word] {
        let words = &self.surahs[0].verses[0].words;
        &words[..words.len() - 1]
    }

    pub fn translated_basmala(&self) -> String {
        content::without_note_marks(&self.surahs[0].verses[0].translation)
    }

    pub fn is_centered(&self, page: u16, line: u16) -> bool {
        self.centered_lines.contains(&(page, line))
    }

    pub fn is_drawn_by(&self, page: u16, font: &Font) -> bool {
        self.surahs
            .iter()
            .flat_map(|surah| &surah.verses)
            .skip_while(|verse| verse.page < page)
            .take_while(|verse| verse.page == page)
            .flat_map(|verse| &verse.words)
            .all(|word| font.draws(&word.text))
    }
}

impl Surah {
    pub fn verse(&self, number: u16) -> Option<&Verse> {
        self.verses.get(usize::from(number).checked_sub(1)?)
    }

    pub fn pages(&self) -> impl Iterator<Item = &[Verse]> {
        self.verses.chunk_by(|a, b| a.page == b.page)
    }
}
