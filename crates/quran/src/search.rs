use crate::{Quran, VerseKey};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Found(pub VerseKey);

impl Quran {
    pub fn find(&self, text: &str) -> Vec<Found> {
        let text = text.trim();
        let holds = |key: &VerseKey| self.verse(*key).is_some();
        if let Ok(key) = text.parse::<VerseKey>() {
            return Some(key).filter(holds).map(Found).into_iter().collect();
        }
        let start_of = |surah| VerseKey { surah, verse: 1 };
        if let Ok(number) = text.parse() {
            let key = Some(start_of(number)).filter(holds);
            return key.map(Found).into_iter().collect();
        }
        let wanted = sound(text);
        self.surahs()
            .iter()
            .filter(|surah| {
                sound(&surah.name).contains(&wanted) || surah.arabic_name.contains(text)
            })
            .map(|surah| Found(start_of(surah.number)))
            .collect()
    }
}

fn sound(name: &str) -> String {
    let letters: String = name
        .chars()
        .filter(|letter| letter.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    let mut sound = String::with_capacity(letters.len());
    for letter in letters.replace("ee", "i").replace("oo", "u").chars() {
        if !sound.ends_with(letter) {
            sound.push(letter);
        }
    }
    sound
}

#[cfg(test)]
mod tests {
    use crate::made_up;

    #[test]
    fn a_surah_is_found_however_its_name_is_spelled() {
        let quran = made_up::quran();
        let found = |text: &str| -> Vec<(u8, u16)> {
            let found = quran.find(text);
            found.iter().map(|at| (at.0.surah, at.0.verse)).collect()
        };
        for text in ["al-araf", "Al A'raaf", "الأعراف", "7", " 7 "] {
            assert_eq!(found(text), [(7, 1)], "{text}");
        }
        assert_eq!(found("kahf"), [(18, 1)]);
        assert_eq!(found("7:24"), [(7, 24)]);
        for text in ["7:999", "7:0", "0:1", "115", "115:1", "no such surah"] {
            assert_eq!(found(text), [], "{text}");
        }
        assert_eq!(found("").len(), 114);
    }
}
