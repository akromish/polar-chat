use std::sync::LazyLock;

use serde_json::{Value, json};

use crate::Quran;
use crate::content::{self, Snapshot};

const LONG_SURAH: u16 = 113;

static SNAPSHOTS: LazyLock<Snapshots> = LazyLock::new(make);

static QURAN: LazyLock<Quran> =
    LazyLock::new(|| build(snapshots()).expect("the made-up Quran is whole"));

#[derive(Clone)]
pub struct Snapshots {
    pub core: Value,
    pub mushaf: Value,
    pub translation: Value,
    pub meanings: Value,
}

fn verses_in(surah: u16) -> u16 {
    match surah {
        1 => 7,
        LONG_SURAH => 225,
        112 => 4,
        114 => 60,
        _ => 54,
    }
}

fn names(surah: u16) -> (String, String) {
    let (name, arabic) = match surah {
        1 => ("Al-Fatihah", "الفاتحة"),
        7 => ("Al-A'raf", "الأعراف"),
        18 => ("Al-Kahf", "الكهف"),
        112 => ("Al-Ikhlas", "الإخلاص"),
        _ => return (format!("Surah No. {surah}"), "سورة".into()),
    };
    (name.into(), arabic.into())
}

pub fn snapshots() -> Snapshots {
    SNAPSHOTS.clone()
}

fn make() -> Snapshots {
    let mut core = Vec::new();
    let mut mushaf = Vec::new();
    let mut translation = Vec::new();
    let mut meanings = Vec::new();
    let (mut verse_id, mut word_id, mut page, mut place) = (0_u32, 0_u32, 0, 0);
    for surah in 1..=114 {
        let (name, arabic) = names(surah);
        core.push(json!({
            "record_type": "chapter", "id": surah, "name_simple": name, "name_arabic": arabic,
            "revelation_place": "makkah", "bismillah_pre": surah != 1 && surah != 9,
            "verses_count": verses_in(surah),
        }));
        for verse in 1..=verses_in(surah) {
            let on_page = 1 + verse_id * 604 / 6236;
            verse_id += 1;
            if on_page != page {
                (page, place) = (on_page, 0);
            }
            core.push(json!({
                "record_type": "verse", "id": verse_id, "chapter_id": surah,
                "verse_number": verse,
            }));
            let words = 4 + verse_id % 9;
            for position in 1..=words {
                word_id += 1;
                place += 1;
                let kind = if position == words { "end" } else { "word" };
                let text = match kind {
                    "end" => format!("({verse})"),
                    _ => ["abjad", "hawwaz", "hutti", "kalaman"][word_id as usize % 4].into(),
                };
                core.push(json!({
                    "record_type": "word", "id": word_id, "verse_id": verse_id,
                    "position": position, "char_type_name": kind,
                }));
                meanings.push(json!({
                    "word_id": word_id,
                    "text": if kind == "end" { format!("({verse})") } else { format!("meaning {word_id}") },
                }));
                mushaf.push(json!({
                    "record_type": "mushaf_word", "word_id": word_id, "verse_id": verse_id,
                    "text": text, "char_type_name": kind, "page_number": page,
                    "line_number": 1 + (place - 1) / 7, "position_in_verse": position, "position_in_page": place,
                }));
            }
            let noted = verse <= 2;
            translation.push(json!({
                "verse_id": verse_id,
                "text": format!(
                    "This made-up sentence stands where verse {surah}:{verse} is read{}, \
                     and it is long enough to need a second line in the panel.",
                    if noted { format!("<sup foot_note={verse_id}>1</sup>") } else { String::new() },
                ),
                "foot_notes": match noted {
                    true => json!([{"id": verse_id, "text": "A made-up note about the verse."}]),
                    false => json!([]),
                },
            }));
        }
    }
    meanings.push(json!({"word_id": word_id + 1, "text": null}));
    mushaf.push(json!({
        "record_type": "mushaf_line", "page_number": 1, "line_number": 2, "line_type": "center",
    }));
    let snapshot = |records| json!({"sync_sequence": 10, "records": records});
    Snapshots {
        core: snapshot(core),
        mushaf: snapshot(mushaf),
        translation: snapshot(translation),
        meanings: snapshot(meanings),
    }
}

pub fn build(snapshots: Snapshots) -> anyhow::Result<Quran> {
    fn records<T: serde::de::DeserializeOwned>(snapshot: Value) -> serde_json::Result<Vec<T>> {
        Ok(serde_json::from_value::<Snapshot<T>>(snapshot)?.records)
    }
    content::build(
        records(snapshots.core)?,
        records(snapshots.mushaf)?,
        records(snapshots.translation)?,
        records(snapshots.meanings)?,
    )
}

pub fn quran() -> Quran {
    QURAN.clone()
}
