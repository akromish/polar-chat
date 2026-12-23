use std::collections::HashMap;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

use crate::{Note, PAGES, Quran, Surah, Verse, Word};

const SURAHS: usize = 114;
const VERSES: usize = 6236;
const NOTE_MARK: &str = "sup foot_note=";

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

#[derive(Deserialize)]
pub struct WordMeaning {
    word_id: u32,
    text: Option<String>,
}

struct Placed {
    id: u32,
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
    meanings: Vec<WordMeaning>,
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

    let mut meaning_of = HashMap::with_capacity(meanings.len());
    for WordMeaning { word_id, text } in meanings {
        ensure!(
            meaning_of.insert(word_id, text).is_none(),
            "a word is translated twice"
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
        let words = words
            .into_iter()
            .map(|word| with_meaning(word, &mut meaning_of))
            .collect::<Result<_>>()
            .with_context(|| key.clone())?;
        surah.verses.push(Verse {
            number,
            page,
            words,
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

fn with_meaning(word: Placed, meanings: &mut HashMap<u32, Option<String>>) -> Result<Word> {
    let meaning = meanings.remove(&word.id).flatten();
    let meaning = match word.is_end {
        true => None,
        false => Some(
            meaning
                .filter(|meaning| !meaning.trim().is_empty())
                .with_context(|| format!("word {} has no translation", word.position))?,
        ),
    };
    Ok(Word {
        text: word.text,
        line: word.place.1,
        meaning,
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
            id: word_id,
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

fn with_notes(verse: &TranslatedVerse) -> Result<(String, Vec<Note>)> {
    let mut text = String::with_capacity(verse.text.len());
    let mut notes = Vec::new();
    let mut rest = verse.text.as_str();
    while let Some((before, mark)) = rest.split_once('<') {
        text.push_str(before);
        let Some(mark) = mark.strip_prefix(NOTE_MARK) else {
            rest = after_tag(mark, &mut text);
            continue;
        };
        let (id, mark) = mark.split_once('>').context("a note's mark is cut off")?;
        let (number, after) = mark
            .split_once("</sup>")
            .context("a note's mark is cut off")?;
        number
            .parse::<u16>()
            .context("a note's mark is no number")?;
        let id: u64 = id.trim_matches('"').parse()?;
        let note = verse
            .foot_notes
            .iter()
            .find(|note| note.id == id)
            .context("a note is missing")?;
        notes.push(Note {
            at: text.len(),
            text: without_tags(&note.text),
        });
        rest = after;
    }
    text.push_str(rest);
    let lead = text.len() - text.trim_start().len();
    let text = text.trim().to_owned();
    ensure!(!text.is_empty(), "its translation is empty");
    for note in &mut notes {
        note.at = note.at.saturating_sub(lead).min(text.len());
    }
    Ok((text, notes))
}

fn without_tags(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, tag)) = rest.split_once('<') {
        plain.push_str(before);
        rest = after_tag(tag, &mut plain);
    }
    plain.push_str(rest);
    plain.trim().to_owned()
}

fn after_tag<'a>(rest: &'a str, plain: &mut String) -> &'a str {
    let Some((tag, after)) = rest.split_once('>') else {
        plain.push('<');
        plain.push_str(rest);
        return "";
    };
    if tag == "/p" || tag.starts_with("br") {
        plain.push('\n');
    }
    after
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
    fn every_word_has_a_meaning_but_the_end_of_a_verse() {
        let quran = built(|_| {}).unwrap();
        for verse in quran.surahs().iter().flat_map(|surah| &surah.verses) {
            let (end, words) = verse.words.split_last().unwrap();
            assert!(end.meaning.is_none());
            assert!(words.iter().all(|word| word.meaning.is_some()));
        }
        assert_eq!(
            quran.surahs()[0].verses[0].words[1].meaning.as_deref(),
            Some("meaning 2")
        );

        let missing = refusal(|snapshots| {
            snapshots.meanings["records"]
                .as_array_mut()
                .unwrap()
                .remove(1);
        });
        assert!(missing.contains("word 2 has no translation"), "{missing}");
        let twice = refusal(|snapshots| {
            snapshots.meanings["records"][1]["word_id"] = json!(1);
        });
        assert!(twice.contains("translated twice"), "{twice}");
    }

    fn noted() -> TranslatedVerse {
        serde_json::from_value(json!({
            "verse_id": 1,
            "text": " One,<sup foot_note=8>1</sup> <i>two</i>.<sup foot_note=\"7\">2</sup>",
            "foot_notes": [
                {"id": 7, "text": "<p>Second</p><p>note</p>"},
                {"id": 8, "text": "First note"},
            ],
        }))
        .unwrap()
    }

    #[test]
    fn a_note_is_found_by_its_id_and_not_by_its_place() {
        let (translation, notes) = with_notes(&noted()).unwrap();
        assert_eq!(translation, "One, two.");
        let texts: Vec<_> = notes.iter().map(|note| note.text.as_str()).collect();
        assert_eq!(texts, ["First note", "Second\nnote"]);

        let lost = TranslatedVerse {
            foot_notes: Vec::new(),
            ..noted()
        };
        assert!(with_notes(&lost).is_err());
        let mut unnumbered = noted();
        unnumbered.text = unnumbered.text.replace(">2<", "><");
        assert!(with_notes(&unnumbered).is_err());
    }

    #[test]
    fn notes_are_numbered_from_where_the_page_has_got_to() {
        let (translation, notes) = with_notes(&noted()).unwrap();
        let verse = Verse {
            number: 1,
            page: 1,
            words: Vec::new(),
            translation,
            notes,
        };
        assert_eq!(verse.marked_translation(1), "One,¹ two.²");
        assert_eq!(verse.marked_translation(9), "One,⁹ two.¹⁰");
        assert_eq!(verse.numbered_notes(9), "⁹ First note\n¹⁰ Second\nnote");
    }
}
