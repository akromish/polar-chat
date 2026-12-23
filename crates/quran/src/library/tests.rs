use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::{Value, json};

use super::*;
use crate::made_up;

#[derive(Default)]
struct Remembered(Mutex<Option<Keys>>);

impl KeyStore for Arc<Remembered> {
    fn read(&self) -> Result<Option<Keys>> {
        Ok(self.0.lock().unwrap().clone())
    }

    fn write(&self, keys: &Keys) -> Result<()> {
        *self.0.lock().unwrap() = Some(keys.clone());
        Ok(())
    }
}

type Answers = Arc<Mutex<Vec<(&'static str, u16, String)>>>;

struct Fake {
    library: Library,
    keys: Arc<Remembered>,
    answers: Answers,
    asked: Arc<Mutex<Vec<String>>>,
    _folder: tempfile::TempDir,
}

impl Fake {
    fn new() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let answers = Answers::default();
        let asked = Arc::new(Mutex::new(Vec::new()));
        thread::spawn({
            let (answers, asked) = (answers.clone(), asked.clone());
            move || {
                for stream in listener.incoming() {
                    let (answers, asked) = (answers.clone(), asked.clone());
                    thread::spawn(move || answer(stream.unwrap(), &answers, &asked));
                }
            }
        });
        let folder = tempfile::tempdir().unwrap();
        let keys = Arc::new(Remembered::default());
        keys.write(&Keys::new("reader", "s3cret").unwrap()).unwrap();
        let snapshots = made_up::snapshots();
        let fake = Self {
            library: Library::with(
                folder.path().join("quran"),
                Service::at(&format!("{address}/token"), &address, &address),
                Box::new(keys.clone()),
            ),
            keys,
            answers,
            asked,
            _folder: folder,
        };
        fake.will_answer("/token", 200, json!({"access_token": "t0ken"}));
        fake.will_answer("snapshots/quran_core/1", 200, snapshots.core);
        fake.will_answer("snapshots/mushafs/19", 200, snapshots.mushaf);
        fake.will_answer("snapshots/translations/20", 200, snapshots.translation);
        fake.will_answer(
            "snapshots/word_by_word_translations/59",
            200,
            snapshots.meanings,
        );
        fake.will_answer("bootstrap=true", 200, all_created("first"));
        fake
    }

    fn will_answer(&self, address: &'static str, status: u16, body: Value) {
        let mut answers = self.answers.lock().unwrap();
        answers.insert(0, (address, status, body.to_string()));
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.asked.lock().unwrap())
    }

    fn snapshots_asked(&self) -> usize {
        let asked = self.asked();
        asked
            .iter()
            .filter(|path| path.contains("snapshots"))
            .count()
    }
}

fn answer(stream: std::net::TcpStream, answers: &Answers, asked: &Mutex<Vec<String>>) {
    let mut request = BufReader::new(stream.try_clone().unwrap());
    let mut head = String::new();
    while request.read_line(&mut head).unwrap() > 2 {}
    let length = head
        .lines()
        .filter_map(|line| line.split_once(": "))
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .map_or(0, |(_, length)| length.parse().unwrap());
    let mut form = vec![0; length];
    request.read_exact(&mut form).unwrap();
    let path = head.split(' ').nth(1).unwrap();
    let path = format!("{path} {}", String::from_utf8(form).unwrap());
    let (status, body) = answers
        .lock()
        .unwrap()
        .iter()
        .find(|(address, ..)| path.contains(address))
        .map_or((404, String::new()), |(_, status, body)| {
            (*status, body.clone())
        });
    if path.starts_with("/api") {
        assert!(head.contains("x-auth-token: t0ken") && head.contains("x-client-id: reader"));
    }
    asked.lock().unwrap().push(path);
    let mut stream = stream;
    write!(
        stream,
        "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .ok();
}

fn change(kind: &str, group: &str, sequence: u64) -> Value {
    json!({"sequence": sequence, "type": kind, "resource_group": group})
}

fn page(mutations: Value, sync_token: &str) -> Value {
    json!({"sync": {
        "has_more": false, "next_page_url": null, "next_sync_token": sync_token,
        "mutations": mutations,
    }})
}

fn all_created(sync_token: &str) -> Value {
    let groups = [
        "mushafs",
        "quran_core",
        "translations",
        "word_by_word_translations",
    ];
    let created = groups.map(|group| change("RESOURCE_CREATE", group, 5));
    page(json!(created), sync_token)
}

#[test]
fn the_whole_text_is_fetched_once_and_then_only_when_it_changed() {
    let fake = Fake::new();
    assert!(fake.library.saved().is_none());
    let saved = fake.library.refresh().unwrap();
    assert!(saved.quran == made_up::quran());
    assert!(!saved.is_due() && !saved.is_expired());
    assert_eq!(fake.snapshots_asked(), 4);
    assert!(fake.library.saved().unwrap().quran == saved.quran);

    fake.will_answer("sync_token=first", 200, page(json!([]), "second"));
    fake.library.refresh().unwrap();
    assert_eq!(fake.snapshots_asked(), 0, "nothing changed");

    let corrected = json!([change("ROW_UPDATE", "translations", 9)]);
    fake.will_answer("sync_token=second", 200, page(corrected, "third"));
    let mut newer = made_up::snapshots().translation;
    newer["records"][1]["text"] = json!("A corrected verse.");
    fake.will_answer("snapshots/translations/20", 200, newer);
    fake.library.refresh().unwrap();
    let saved = fake.library.saved().unwrap();
    assert_eq!(saved.sync_token, "third");
    assert_eq!(
        saved.quran.surahs()[0].verses[1].translation,
        "A corrected verse."
    );
}

#[test]
fn a_long_list_of_changes_is_followed_to_its_end_and_nowhere_else() {
    let fake = Fake::new();
    let first = |next: &str| {
        json!({"sync": {
            "has_more": true, "next_page_url": next, "next_sync_token": null, "mutations": [],
        }})
    };
    fake.will_answer(
        "bootstrap=true",
        200,
        first("/api/v4/resources/sync?cursor=2"),
    );
    fake.will_answer("cursor=2", 200, all_created("last"));
    assert_eq!(fake.library.refresh().unwrap().sync_token, "last");

    let fake = Fake::new();
    fake.will_answer("bootstrap=true", 200, first("https://example.com/api/v4/"));
    assert!(matches!(fake.library.refresh(), Err(Problem::Failed(_))));
}

#[test]
fn a_rejected_sync_token_starts_over() {
    let fake = Fake::new();
    fake.library.refresh().unwrap();
    fake.will_answer("sync_token=first", 410, json!({}));
    fake.will_answer("bootstrap=true", 200, all_created("again"));
    fake.asked();
    assert_eq!(fake.library.refresh().unwrap().sync_token, "again");
    assert_eq!(fake.snapshots_asked(), 4);
}

#[test]
fn a_text_that_is_not_whole_never_replaces_the_last_good_one() {
    let fake = Fake::new();
    let good = fake.library.refresh().unwrap();
    let changed = json!([change("RESOURCE_INVALIDATE", "mushafs", 9)]);
    fake.will_answer("sync_token=first", 200, page(changed, "second"));
    let mut broken = made_up::snapshots().mushaf;
    broken["records"].as_array_mut().unwrap().remove(0);
    fake.will_answer("snapshots/mushafs/19", 200, broken);
    let Err(Problem::Failed(reason)) = fake.library.refresh() else {
        panic!("a mushaf without its first word is refused");
    };
    assert!(reason.contains("not whole"), "{reason}");
    let saved = fake.library.saved().unwrap();
    assert!(saved.quran == good.quran && saved.sync_token == "first");

    let mut outdated = made_up::snapshots().mushaf;
    outdated["sync_sequence"] = json!(8);
    fake.will_answer("snapshots/mushafs/19", 200, outdated);
    assert!(matches!(fake.library.refresh(), Err(Problem::Failed(_))));
    assert_eq!(fake.library.saved().unwrap().sync_token, "first");
}

#[test]
fn a_text_quran_com_withdraws_is_removed() {
    let fake = Fake::new();
    fake.library.refresh().unwrap();
    let withdrawn = json!([change("RESOURCE_DELETE", "translations", 9)]);
    fake.will_answer("sync_token=first", 200, page(withdrawn, "second"));
    assert_eq!(fake.library.refresh().err(), Some(Problem::Withdrawn));
    assert!(fake.library.saved().is_none());
}

#[test]
fn a_problem_with_the_keys_is_told_from_a_lost_connection() {
    let fake = Fake::new();
    fake.will_answer("/token", 401, json!({}));
    assert_eq!(fake.library.refresh().err(), Some(Problem::KeysRefused));
    let wrong = Keys::new("reader", "wrong").unwrap();
    assert_eq!(fake.library.save_keys(&wrong), Err(Problem::KeysRefused));
    assert_eq!(fake.keys.read().unwrap().unwrap().secret(), "s3cret");

    fake.will_answer(
        "scope=content.sync.read",
        200,
        json!({"access_token": "t0ken"}),
    );
    fake.will_answer("scope=content ", 400, json!({}));
    fake.answers
        .lock()
        .unwrap()
        .retain(|answer| answer.1 != 401);
    let right = Keys::new("reader", "right").unwrap();
    assert_eq!(fake.library.save_keys(&right), Ok(()));
    assert_eq!(fake.keys.read().unwrap(), Some(right));

    *fake.keys.0.lock().unwrap() = None;
    assert_eq!(fake.library.refresh().err(), Some(Problem::NoKeys));

    let unreachable = Library::with(
        fake.library.folder.clone(),
        Service::at("http://127.0.0.1:1", "http://127.0.0.1:1", ""),
        Box::new(fake.keys.clone()),
    );
    fake.keys.write(&wrong).unwrap();
    assert_eq!(unreachable.refresh().err(), Some(Problem::Offline));
}

#[test]
fn a_font_that_is_not_the_page_asked_for_is_not_kept() {
    let fake = Fake::new();
    assert_eq!(fake.library.missing_fonts().len(), usize::from(PAGES) + 1);
    let page = FontName::Page(7);
    let file = fake.library.font_file(page);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "not a font").unwrap();
    assert!(!fake.library.missing_fonts().contains(&page));
    assert!(fake.library.font(page).is_none());
}

#[test]
fn a_word_is_fetched_by_its_place_and_only_once() {
    let word = |word| WordKey {
        verse: "2:255".parse().unwrap(),
        word,
    };
    let fake = Fake::new();
    fake.will_answer("/wbw/002_255_003.mp3", 200, json!("a page and no sound"));
    assert!(matches!(
        fake.library.recording(word(3)),
        Err(Problem::Failed(_))
    ));
    let mut answers = fake.answers.lock().unwrap();
    answers.insert(
        0,
        ("/wbw/002_255_003.mp3", 200, "ID3 a made-up sound".into()),
    );
    drop(answers);
    fake.asked();
    for _ in 0..2 {
        let recording = fake.library.recording(word(3)).unwrap();
        assert_eq!(&*recording, b"ID3 a made-up sound");
    }
    assert_eq!(fake.asked().len(), 1);
    assert!(fake.library.recording(word(4)).is_err());
}

#[test]
fn a_copy_from_before_words_had_meanings_is_fetched_again() {
    let fake = Fake::new();
    let file = fake.library.text_file();
    let older = json!({
        "version": 1, "resources": "quran_core:1;mushafs:19;translations:20",
        "sync_token": "old", "synced_at": 1, "quran": {"surahs": [], "centered_lines": []},
    });
    write(&file, older.to_string().as_bytes()).unwrap();
    assert!(fake.library.saved().is_none());
    *fake.keys.0.lock().unwrap() = None;
    assert_eq!(fake.library.refresh().err(), Some(Problem::NoKeys));
    assert!(!file.exists(), "a copy that cannot be kept current goes");

    fake.keys
        .write(&Keys::new("reader", "s3cret").unwrap())
        .unwrap();
    assert!(fake.library.refresh().unwrap().quran == made_up::quran());
}

#[test]
fn a_copy_is_renewed_daily_and_kept_a_week_without_keys() {
    let aged = |days: u32| {
        let synced_at = SystemTime::now() - DAY * days - Duration::from_secs(60);
        Saved::new(made_up::quran(), String::new(), synced_at)
    };
    assert_eq!([0, 6, 7].map(|days| aged(days).days_left()), [7, 1, 0]);
    let states = [0, 1, 6, 7].map(|days| (aged(days).is_due(), aged(days).is_expired()));
    assert_eq!(
        states,
        [(false, false), (true, false), (true, false), (true, true)]
    );
}

#[test]
fn a_copy_older_than_a_week_is_removed_without_keys_but_not_without_a_connection() {
    let fake = Fake::new();
    let save_aged = |days: u32| {
        let synced_at = SystemTime::now() - DAY * days;
        let saved = Saved::new(made_up::quran(), String::new(), synced_at);
        let bytes = serde_json::to_vec(&saved).unwrap();
        write(&fake.library.text_file(), &bytes).unwrap();
    };
    let unreachable = Library::with(
        fake.library.folder.clone(),
        Service::at("http://127.0.0.1:1", "http://127.0.0.1:1", ""),
        Box::new(fake.keys.clone()),
    );
    save_aged(8);
    assert_eq!(unreachable.refresh().err(), Some(Problem::Offline));
    assert!(unreachable.saved().is_some());

    fake.will_answer("/token", 401, json!({}));
    assert_eq!(fake.library.refresh().err(), Some(Problem::KeysRefused));
    assert!(fake.library.saved().is_none());

    *fake.keys.0.lock().unwrap() = None;
    for (days, is_kept) in [(6, true), (8, false)] {
        save_aged(days);
        assert_eq!(fake.library.refresh().err(), Some(Problem::NoKeys));
        assert_eq!(fake.library.saved().is_some(), is_kept, "{days} days");
    }
}

#[test]
#[ignore = "downloads the Quran and its fonts with the keys in this Mac's Keychain"]
fn live_every_word_of_quran_com_is_drawn_by_its_own_page() {
    let folder = tempfile::tempdir().unwrap();
    let library = Library::new(
        std::env::var_os("POLAR_CODE_QURAN")
            .map_or_else(|| folder.path().to_owned(), PathBuf::from),
    );
    let saved = library.refresh().unwrap();
    let again = library.refresh().unwrap();
    assert!(saved.quran == again.quran && library.saved().unwrap().quran == saved.quran);

    let missing = Mutex::new(library.missing_fonts());
    let next = || missing.lock().unwrap().extract_if(|_| true).next();
    thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                while let Some(name) = next() {
                    library.download_font(name).unwrap();
                }
            });
        }
    });
    let names = library.font(FontName::SurahNames).unwrap();
    for surah in saved.quran.surahs() {
        let name = names.shape(&format!("{:03}", surah.number), 28.);
        assert_eq!(name.glyphs.len(), 1, "surah {}", surah.number);
    }
    let verses: Vec<_> = saved
        .quran
        .surahs()
        .iter()
        .flat_map(|s| &s.verses)
        .collect();
    let mut tails = Vec::new();
    for page in verses.chunk_by(|a, b| a.page == b.page) {
        let number = page[0].page;
        let font = library.font(FontName::Page(number)).unwrap();
        assert!(saved.quran.is_drawn_by(number, &font), "page {number}");
        let words: Vec<_> = page.iter().flat_map(|verse| &verse.words).collect();
        for line in words.chunk_by(|a, b| a.line == b.line) {
            let shaped = line.iter().map(|word| font.shape(&word.text, 1.));
            let width: f32 = shaped.map(|word| word.width).sum();
            let centered = saved.quran.is_centered(number, line[0].line);
            assert!(width <= 17.01, "page {number} has a line of {width} em");
            assert!(centered || width > 15., "page {number}: {width} em");
        }
        let joined = |word: &&&crate::Word| font.shape(&word.text, 1.).tail > 0.8;
        tails.extend(words.iter().filter(joined).map(|word| (number, word.line)));
    }
    assert_eq!(tails, [(1, 2), (379, 10), (548, 11)]);
}
