use std::collections::HashMap;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

use crate::{PAGES, Quran, Surah, Verse, Word};

const SURAHS: usize = 114;
const VERSES: usize = 6236;
const NOTE_MARK: &str = "<sup foot_note=";
const SUPERSCRIPTS: [char; 10] = ['⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹'];

#[derive(Deserialize)]
pub struct Snapshot<Record> {
    pub sync_sequence: u64,
    pub records: Vec<Record>,
}

#[derive(Deserialize)]
#[serde(tag = "record_type", rename_all = "snake_case")]
pub enum CoreRecord {
    Chapter {
        id: u8,
        name_simple: String,
        name_arabic: String,
        revelation_place: String,
        bismillah_pre: bool,
        verses_count: usize,
    },
    Verse {
        id: u16,
        chapter_id: u8,
        verse_number: u16,
    },
    Word {
        id: u32,
        verse_id: u16,
        position: u16,
        char_type_name: String,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
#[serde(tag = "record_type", rename_all = "snake_case")]
pub enum MushafRecord {
    MushafWord {
        word_id: u32,
        verse_id: u16,
        text: String,
        char_type_name: String,
        page_number: u16,
        line_number: u16,
        position_in_verse: u16,
        position_in_page: u16,
    },
    MushafLine {
        page_number: u16,
        line_number: u16,
        line_type: String,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
pub struct TranslatedVerse {
    verse_id: u16,
    text: String,
    #[serde(default)]
    foot_notes: Vec<FootNote>,
}

#[derive(Deserialize)]
struct FootNote {
    id: u64,
    text: String,
}

struct Placed {
    text: String,
    is_end: bool,
    position: u16,
    page: u16,
    place: (u16, u16, u16),
}

pub fn build(
    core: Vec<CoreRecord>,
    mushaf: Vec<MushafRecord>,
    translation: Vec<TranslatedVerse>,
) -> Result<Quran> {
    let mut surahs = Vec::with_capacity(SURAHS);
    let mut counts = Vec::with_capacity(SURAHS);
    let mut verses = Vec::with_capacity(VERSES);
    let mut known_words = HashMap::new();
    for record in core {
        match record {
            CoreRecord::Chapter {
                id,
                name_simple,
                name_arabic,
                revelation_place,
                bismillah_pre,
                verses_count,
            } => {
                counts.push((id, verses_count));
                surahs.push(Surah {
                    number: id,
                    name: name_simple,
                    arabic_name: name_arabic,
                    revealed_in: capitalized(&revelation_place),
                    opens_with_basmala: bismillah_pre,
                    verses: Vec::with_capacity(verses_count),
                });
            }
            CoreRecord::Verse {
                id,
                chapter_id,
                verse_number,
            } => verses.push((chapter_id, verse_number, id)),
            CoreRecord::Word {
                id,
                verse_id,
                position,
                char_type_name,
            } => {
                known_words.insert(id, (verse_id, position, char_type_name));
            }
            CoreRecord::Other => {}
        }
    }
    surahs.sort_by_key(|surah| surah.number);
    counts.sort_unstable();
    verses.sort_unstable();
    ensure!(
        surahs.len() == SURAHS && verses.len() == VERSES,
        "the Quran arrived with {} surahs and {} verses",
        surahs.len(),
        verses.len()
    );

    let centered_lines = mushaf.iter().filter_map(centered_line).collect();
    let mut words = words_by_verse(mushaf, &mut known_words)?;
    ensure!(
        known_words.is_empty(),
        "{} words have no place in the mushaf",
        known_words.len()
    );
    let mut translated = HashMap::with_capacity(VERSES);
    for verse in translation {
        ensure!(
            translated.insert(verse.verse_id, verse).is_none(),
            "a verse is translated twice"
        );
    }

    let mut last_place = (0, 0, 0);
    for (chapter, number, id) in verses {
        let key = format!("{chapter}:{number}");
        let surah = surahs
            .get_mut(usize::from(chapter).wrapping_sub(1))
            .filter(|surah| surah.number == chapter)
            .with_context(|| format!("{key} is in no surah"))?;
        ensure!(
            usize::from(number) == surah.verses.len() + 1,
            "{key} is out of order"
        );
        let words = words
            .remove(&id)
            .with_context(|| format!("{key} has no words"))?;
        let page = check_words(&words, &mut last_place).with_context(|| key.clone())?;
        let verse = translated
            .remove(&id)
            .with_context(|| format!("{key} has no translation"))?;
        let (translation, notes) = with_notes(&verse).with_context(|| key.clone())?;
        surah.verses.push(Verse {
            number,
            page,
            words: words
                .into_iter()
                .map(|word| Word {
                    text: word.text,
                    line: word.place.1,
                })
                .collect(),
            translation,
            notes,
        });
    }
    for (surah, (number, count)) in surahs.iter().zip(counts) {
        ensure!(
            surah.number == number && surah.verses.len() == count,
            "surah {number} has {} of its {count} verses",
            surah.verses.len()
        );
    }
    Ok(Quran {
        surahs,
        centered_lines,
    })
}

fn centered_line(record: &MushafRecord) -> Option<(u16, u16)> {
    match record {
        MushafRecord::MushafLine {
            page_number,
            line_number,
            line_type,
        } if line_type == "center" => Some((*page_number, *line_number)),
        _ => None,
    }
}

fn words_by_verse(
    mushaf: Vec<MushafRecord>,
    known_words: &mut HashMap<u32, (u16, u16, String)>,
) -> Result<HashMap<u16, Vec<Placed>>> {
    let mut verses: HashMap<u16, Vec<Placed>> = HashMap::with_capacity(VERSES);
    for record in mushaf {
        let MushafRecord::MushafWord {
            word_id,
            verse_id,
            text,
            char_type_name,
            page_number,
            line_number,
            position_in_verse,
            position_in_page,
        } = record
        else {
            continue;
        };
        let is_end = char_type_name == "end";
        ensure!(
            known_words.remove(&word_id) == Some((verse_id, position_in_verse, char_type_name)),
            "word {word_id} of the mushaf is not that word of the Quran"
        );
        verses.entry(verse_id).or_default().push(Placed {
            text,
            is_end,
            position: position_in_verse,
            page: page_number,
            place: (page_number, line_number, position_in_page),
        });
    }
    for words in verses.values_mut() {
        words.sort_by_key(|word| word.position);
    }
    Ok(verses)
}

fn check_words(words: &[Placed], last_place: &mut (u16, u16, u16)) -> Result<u16> {
    let page = words[0].page;
    ensure!(words.len() > 1, "it has no words");
    ensure!((1..=PAGES).contains(&page), "it is on page {page}");
    for (index, word) in words.iter().enumerate() {
        ensure!(
            usize::from(word.position) == index + 1 && !word.text.trim().is_empty(),
            "word {} is missing",
            index + 1
        );
        ensure!(
            word.is_end == (index + 1 == words.len()),
            "its end is not its last word"
        );
        ensure!(word.page == page, "it runs over two pages");
        ensure!(word.place > *last_place, "it is out of order on its page");
        *last_place = word.place;
    }
    Ok(page)
}

fn with_notes(verse: &TranslatedVerse) -> Result<(String, Vec<String>)> {
    let mut text = String::with_capacity(verse.text.len());
    let mut notes = Vec::new();
    let mut rest = verse.text.as_str();
    while let Some((before, mark)) = rest.split_once(NOTE_MARK) {
        text.push_str(before);
        let (id, mark) = mark.split_once('>').context("a note's mark is cut off")?;
        let (number, after) = mark
            .split_once("</sup>")
            .context("a note's mark is cut off")?;
        let id: u64 = id.trim_matches('"').parse()?;
        let note = verse
            .foot_notes
            .iter()
            .find(|note| note.id == id)
            .context("a note is missing")?;
        let mark = superscript(number)?;
        text.push_str(&mark);
        notes.push(format!("{mark} {}", without_tags(&note.text)));
        rest = after;
    }
    text.push_str(rest);
    let text = without_tags(&text);
    ensure!(!text.is_empty(), "its translation is empty");
    Ok((text, notes))
}

fn superscript(number: &str) -> Result<String> {
    ensure!(!number.is_empty(), "a note has no number");
    number
        .chars()
        .map(|digit| {
            let digit = digit.to_digit(10).context("a note's mark is no number")?;
            Ok(SUPERSCRIPTS[digit as usize])
        })
        .collect()
}

pub fn without_note_marks(text: &str) -> String {
    text.replace(SUPERSCRIPTS, "")
}

fn without_tags(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, tag)) = rest.split_once('<') {
        plain.push_str(before);
        let Some((tag, after)) = tag.split_once('>') else {
            plain.push('<');
            plain.push_str(tag);
            return plain.trim().to_owned();
        };
        if tag == "/p" || tag.starts_with("br") {
            plain.push('\n');
        }
        rest = after;
    }
    plain.push_str(rest);
    plain.trim().to_owned()
}

fn capitalized(word: &str) -> String {
    let mut letters = word.chars();
    letters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::made_up::{self, Snapshots};

    fn built(change: impl FnOnce(&mut Snapshots)) -> Result<Quran> {
        let mut snapshots = made_up::snapshots();
        change(&mut snapshots);
        made_up::build(snapshots)
    }

    fn record<'a>(snapshot: &'a mut Value, kind: &str, index: usize) -> &'a mut Value {
        snapshot["records"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .filter(|record| record["record_type"] == kind)
            .nth(index)
            .unwrap()
    }

    fn refusal(change: impl FnOnce(&mut Snapshots)) -> String {
        format!("{:#}", built(change).expect_err("it is refused"))
    }

    #[test]
    fn every_verse_is_there_with_its_words_in_order() {
        let quran = built(|_| {}).unwrap();
        assert_eq!(quran.surahs().len(), SURAHS);
        let verses: Vec<_> = quran.surahs().iter().flat_map(|s| &s.verses).collect();
        assert_eq!(verses.len(), VERSES);
        assert_eq!((verses[0].page, verses[VERSES - 1].page), (1, PAGES));
        let shuffled = built(|snapshots| {
            for snapshot in [
                &mut snapshots.core,
                &mut snapshots.mushaf,
                &mut snapshots.translation,
            ] {
                snapshot["records"].as_array_mut().unwrap().reverse();
            }
        });
        assert!(shuffled.unwrap() == quran, "records come in any order");
    }

    #[test]
    fn a_mushaf_that_does_not_match_the_quran_is_refused() {
        let missing = refusal(|snapshots| {
            let records = snapshots.mushaf["records"].as_array_mut().unwrap();
            let word = records
                .iter()
                .position(|record| record["record_type"] == "mushaf_word");
            records.remove(word.unwrap());
        });
        assert!(missing.contains("no place in the mushaf"), "{missing}");

        let swapped = refusal(|snapshots| {
            record(&mut snapshots.mushaf, "mushaf_word", 0)["word_id"] = json!(2);
        });
        assert!(swapped.contains("not that word"), "{swapped}");

        let moved = refusal(|snapshots| {
            record(&mut snapshots.mushaf, "mushaf_word", 1)["page_number"] = json!(2);
        });
        assert!(moved.contains("two pages"), "{moved}");

        let empty = refusal(|snapshots| {
            record(&mut snapshots.mushaf, "mushaf_word", 1)["text"] = json!(" ");
        });
        assert!(empty.contains("word 2 is missing"), "{empty}");

        let backwards = refusal(|snapshots| {
            record(&mut snapshots.mushaf, "mushaf_word", 1)["position_in_page"] = json!(1);
        });
        assert!(backwards.contains("out of order"), "{backwards}");
    }

    #[test]
    fn a_missing_verse_is_refused() {
        let count = refusal(|snapshots| {
            record(&mut snapshots.core, "chapter", 0)["verses_count"] = json!(8);
        });
        assert!(count.contains("of its 8 verses"), "{count}");
        let untranslated = refusal(|snapshots| {
            snapshots.translation["records"]
                .as_array_mut()
                .unwrap()
                .pop();
        });
        assert!(untranslated.contains("no translation"), "{untranslated}");
    }

    #[test]
    fn a_note_is_found_by_its_id_and_not_by_its_place() {
        let verse: TranslatedVerse = serde_json::from_value(json!({
            "verse_id": 1,
            "text": "One,<sup foot_note=8>1</sup> two.<sup foot_note=\"7\">12</sup>",
            "foot_notes": [
                {"id": 7, "text": "<p>Second</p><p>note</p>"},
                {"id": 8, "text": "First note"},
            ],
        }))
        .unwrap();
        let (text, notes) = with_notes(&verse).unwrap();
        assert_eq!(text, "One,¹ two.¹²");
        assert_eq!(notes, ["¹ First note", "¹² Second\nnote"]);
        assert_eq!(without_note_marks(&text), "One, two.");

        let lost = TranslatedVerse {
            foot_notes: Vec::new(),
            ..verse
        };
        assert!(with_notes(&lost).is_err());
    }
}
