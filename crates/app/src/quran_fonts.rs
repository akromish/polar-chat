use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use polar_quran::{Font, FontName, PAGES, Problem, Quran, QuranSource};

pub struct QuranFonts {
    source: Arc<dyn QuranSource>,
    loaded: HashMap<FontName, Arc<Font>>,
    missing: HashSet<FontName>,
    pub problem: Option<Problem>,
}

impl QuranFonts {
    pub fn new(source: Arc<dyn QuranSource>, missing: HashSet<FontName>) -> Self {
        Self {
            source,
            loaded: HashMap::new(),
            missing,
            problem: None,
        }
    }

    pub fn get(&mut self, name: FontName, quran: &Quran) -> Option<Arc<Font>> {
        if let Some(font) = self.loaded.get(&name) {
            return Some(font.clone());
        }
        if self.missing.contains(&name) {
            return None;
        }
        let fits = |font: &Font| match name {
            FontName::Page(page) => quran.is_drawn_by(page, font),
            FontName::SurahNames => true,
        };
        match self.source.font(name).filter(fits) {
            Some(font) => {
                let font = Arc::new(font);
                self.loaded.insert(name, font.clone());
                Some(font)
            }
            None => {
                self.missing.insert(name);
                None
            }
        }
    }

    pub fn close_pages(&mut self) {
        self.loaded
            .retain(|name, _| matches!(name, FontName::SurahNames | FontName::Page(1)));
    }

    pub fn next(&self, here: u16, count: usize) -> Vec<FontName> {
        if self.problem.is_some() {
            return Vec::new();
        }
        let mut missing: Vec<_> = self.missing.iter().copied().collect();
        missing.sort_by_key(|name| match *name {
            FontName::SurahNames => 0,
            FontName::Page(1) => 1,
            FontName::Page(page) => 2 + (page + PAGES - here) % PAGES,
        });
        missing.truncate(count);
        missing
    }

    pub fn arrived(&mut self, name: FontName, result: Result<(), Problem>, quran: &Quran) {
        if let Err(problem) = result {
            self.problem = Some(problem);
            return;
        }
        self.missing.remove(&name);
        if self.get(name, quran).is_none() {
            self.problem = Some(Problem::Failed(
                "The letters quran.com sent do not match this page, so they are not shown.".into(),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use polar_quran::{Keys, Saved, WordKey, made_up};

    use super::*;

    struct Shelf(Option<Vec<u8>>);

    impl QuranSource for Shelf {
        fn saved(&self) -> Option<Saved> {
            None
        }

        fn refresh(&self) -> Result<Saved, Problem> {
            Err(Problem::Offline)
        }

        fn save_keys(&self, _: &Keys) -> Result<(), Problem> {
            Ok(())
        }

        fn missing_fonts(&self) -> HashSet<FontName> {
            HashSet::new()
        }

        fn font(&self, _: FontName) -> Option<Font> {
            Font::read(self.0.clone()?)
        }

        fn download_font(&self, _: FontName) -> Result<(), Problem> {
            Ok(())
        }

        fn recording(&self, _: WordKey) -> Result<Arc<[u8]>, Problem> {
            Err(Problem::Offline)
        }

        fn play(&self, _: Arc<[u8]>) {}
    }

    #[test]
    fn the_page_being_read_comes_first() {
        let missing = [1, 2, 603, 604, 153, 154, 152].map(FontName::Page);
        let missing = missing.into_iter().chain([FontName::SurahNames]).collect();
        let fonts = QuranFonts::new(Arc::new(Shelf(None)), missing);
        let pages = [1, 153, 154, 603, 604, 2, 152].map(FontName::Page);
        assert_eq!(fonts.next(153, 9)[0], FontName::SurahNames);
        assert_eq!(fonts.next(153, 9)[1..], pages);
        assert_eq!(fonts.next(153, 3).len(), 3);
    }

    #[test]
    fn a_page_is_never_drawn_with_letters_that_do_not_match_it() {
        let quran = made_up::quran();
        let icons = std::fs::read("/System/Library/Fonts/Apple Braille.ttf").unwrap();
        for unusable in [None, Some(b"not a font".to_vec()), Some(icons)] {
            let mut fonts = QuranFonts::new(Arc::new(Shelf(unusable)), HashSet::new());
            let page = FontName::Page(7);
            assert!(fonts.get(page, &quran).is_none());
            assert_eq!(fonts.next(7, 9), [page], "it is fetched again");
            fonts.arrived(page, Ok(()), &quran);
            assert!(matches!(fonts.problem, Some(Problem::Failed(_))));
            assert!(fonts.next(7, 9).is_empty(), "but only once");
        }
    }
}
