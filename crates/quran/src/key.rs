use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VerseKey {
    pub surah: u8,
    pub verse: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WordKey {
    pub verse: VerseKey,
    pub word: u16,
}

impl VerseKey {
    pub const START: VerseKey = VerseKey { surah: 1, verse: 1 };
}

impl fmt::Display for VerseKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}:{}", self.surah, self.verse)
    }
}

impl FromStr for VerseKey {
    type Err = ();

    fn from_str(text: &str) -> Result<Self, ()> {
        let (surah, verse) = text.trim().split_once([':', ' ']).ok_or(())?;
        Ok(VerseKey {
            surah: surah.trim().parse().map_err(|_| ())?,
            verse: verse.trim().parse().map_err(|_| ())?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_verse_is_named_by_its_surah_and_number() {
        let key: VerseKey = "7:24".parse().unwrap();
        assert_eq!((key.surah, key.verse), (7, 24));
        assert_eq!(key.to_string(), "7:24");
        assert_eq!("7 24".parse(), Ok(key));
        for text in ["", "7", "7:", "300:1", "https://quran.com"] {
            assert_eq!(text.parse::<VerseKey>(), Err(()), "{text}");
        }
    }
}
