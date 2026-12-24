use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::event::Item;
use crate::own_folder;
use crate::thread::{META_VERSION, ThreadId, ThreadMeta};

const META_FILE: &str = "meta.json";
const LOG_FILE: &str = "log.jsonl";
const IMAGES_DIR: &str = "images";
const FILES_DIR: &str = "files";

#[derive(Serialize, Deserialize)]
struct Rewind {
    rewound_to: String,
}

#[derive(Debug, Clone)]
pub struct ThreadStore {
    threads_dir: PathBuf,
}

impl ThreadStore {
    pub fn open(data_dir: &Path) -> Result<Self> {
        Self::in_folder(data_dir.join("threads"))
    }

    pub(crate) fn in_folder(threads_dir: PathBuf) -> Result<Self> {
        fs::create_dir_all(&threads_dir)
            .with_context(|| format!("creating {}", threads_dir.display()))?;
        Ok(Self { threads_dir })
    }

    pub fn list(&self) -> Result<Vec<ThreadMeta>> {
        let mut threads = Vec::new();
        for entry in fs::read_dir(&self.threads_dir)
            .with_context(|| format!("reading {}", self.threads_dir.display()))?
        {
            let meta_path = entry?.path().join(META_FILE);
            let Ok(bytes) = fs::read(&meta_path) else {
                continue;
            };
            if let Ok(meta) = serde_json::from_slice::<ThreadMeta>(&bytes)
                && meta.version <= META_VERSION
            {
                threads.push(meta);
            }
        }
        threads.sort_by_key(|meta| std::cmp::Reverse(meta.updated_at));
        Ok(threads)
    }

    pub fn load_meta(&self, id: &ThreadId) -> Option<ThreadMeta> {
        let bytes = fs::read(self.thread_dir(id).join(META_FILE)).ok()?;
        serde_json::from_slice::<ThreadMeta>(&bytes)
            .ok()
            .filter(|meta| meta.version <= META_VERSION)
    }

    pub fn save_meta(&self, meta: &ThreadMeta) -> Result<()> {
        let path = self.thread_dir(&meta.id).join(META_FILE);
        write_atomically(&path, &serde_json::to_vec_pretty(meta)?)
    }

    pub fn append_item(&self, id: &ThreadId, item: &Item) -> Result<()> {
        self.append_line(id, item)
    }

    pub fn append_rewind(&self, id: &ThreadId, item_id: &str) -> Result<()> {
        self.append_line(
            id,
            &Rewind {
                rewound_to: item_id.to_owned(),
            },
        )
    }

    fn append_line(&self, id: &ThreadId, line: &impl Serialize) -> Result<()> {
        let path = self.thread_dir(id).join(LOG_FILE);
        let mut file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(&path)
            .with_context(|| format!("opening {}", path.display()))?;
        let mut bytes = Vec::new();
        if ends_mid_line(&mut file).with_context(|| format!("reading {}", path.display()))? {
            bytes.push(b'\n');
        }
        serde_json::to_writer(&mut bytes, line)?;
        bytes.push(b'\n');
        file.write_all(&bytes)
            .with_context(|| format!("appending to {}", path.display()))?;
        Ok(())
    }

    pub fn load_items(&self, id: &ThreadId) -> Result<Vec<Item>> {
        let path = self.thread_dir(id).join(LOG_FILE);
        if !path.exists() {
            return Ok(Vec::new());
        }
        let log = fs::read(&path).with_context(|| format!("reading {}", path.display()))?;

        let lines: Vec<&[u8]> = log
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.trim_ascii().is_empty())
            .collect();
        let mut items: Vec<Item> = Vec::with_capacity(lines.len());
        for (index, line) in lines.iter().enumerate() {
            if let Some(Rewind { rewound_to }) = parsed(line) {
                if let Some(cut) = items.iter().rposition(|item| item.id == rewound_to) {
                    items.truncate(cut);
                }
                continue;
            }
            match serde_json::from_slice::<Item>(line) {
                Ok(item) => items.push(item),
                Err(error) if error.is_eof() || index == lines.len() - 1 => {}
                Err(error) => {
                    return Err(error)
                        .with_context(|| format!("{} line {}", path.display(), index + 1));
                }
            }
        }
        Ok(items)
    }

    pub fn log_path(&self, id: &ThreadId) -> PathBuf {
        self.thread_dir(id).join(LOG_FILE)
    }

    pub fn log_len(&self, id: &ThreadId) -> u64 {
        fs::metadata(self.log_path(id)).map_or(0, |log| log.len())
    }

    pub fn delete(&self, id: &ThreadId) -> Result<()> {
        let mut parts = Path::new(id.as_str()).components();
        if !matches!(
            (parts.next(), parts.next()),
            (Some(Component::Normal(_)), None)
        ) {
            bail!("{id} is not the name of a chat");
        }
        let own_folder = self.load_meta(id).filter(|meta| meta.own_folder);
        let dir = self.thread_dir(id);
        match fs::remove_dir_all(&dir) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| format!("removing {}", dir.display()));
            }
        }
        if let Some(meta) = own_folder {
            own_folder::give_up(&meta.working_dir);
        }
        Ok(())
    }

    pub fn save_image(&self, id: &ThreadId, media_type: &str, bytes: &[u8]) -> Result<String> {
        let extension = match media_type {
            "image/png" => "png",
            "image/jpeg" => "jpg",
            "image/gif" => "gif",
            "image/webp" => "webp",
            other => bail!("cannot keep an image of type {other}"),
        };
        let dir = self.thread_dir(id).join(IMAGES_DIR);
        fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        let file = format!("{}.{extension}", ThreadId::generate().as_str());
        write_atomically(&dir.join(&file), bytes)?;
        Ok(file)
    }

    pub fn keep_files(&self, id: &ThreadId, files: &[(PathBuf, Vec<u8>)]) -> Result<PathBuf> {
        let is_plain = |path: &Path| {
            path.components()
                .all(|part| matches!(part, Component::Normal(_)))
        };
        let Some(Component::Normal(name)) =
            files.first().and_then(|(path, _)| path.components().next())
        else {
            bail!("there is no file to keep");
        };
        if !is_plain(Path::new(id.as_str())) || !files.iter().all(|(path, _)| is_plain(path)) {
            bail!("a file to keep has a path that leaves its folder");
        }
        let dir = self
            .thread_dir(id)
            .join(FILES_DIR)
            .join(ThreadId::generate().as_str());
        for (path, bytes) in files {
            write_atomically(&dir.join(path), bytes)?;
        }
        Ok(dir.join(name))
    }

    pub fn images_dir(&self, id: &ThreadId) -> PathBuf {
        self.thread_dir(id).join(IMAGES_DIR)
    }

    pub fn image_path(&self, id: &ThreadId, file: &str) -> Option<PathBuf> {
        image_in(&self.images_dir(id), file)
    }

    pub fn discard_images<'a>(&self, id: &ThreadId, files: impl IntoIterator<Item = &'a str>) {
        for path in files
            .into_iter()
            .filter_map(|file| self.image_path(id, file))
        {
            let _ = fs::remove_file(path);
        }
        let dir = self.thread_dir(id);
        let _ = fs::remove_dir(dir.join(IMAGES_DIR));
        let _ = fs::remove_dir(dir);
    }

    pub(crate) fn thread_dir(&self, id: &ThreadId) -> PathBuf {
        self.threads_dir.join(id.as_str())
    }
}

pub fn image_in(folder: &Path, file: &str) -> Option<PathBuf> {
    let mut parts = Path::new(file).components();
    match (parts.next(), parts.next()) {
        (Some(Component::Normal(_)), None) => Some(folder.join(file)),
        _ => None,
    }
}

fn parsed<T: DeserializeOwned>(line: &[u8]) -> Option<T> {
    serde_json::from_slice(line).ok()
}

fn ends_mid_line(file: &mut File) -> std::io::Result<bool> {
    if file.metadata()?.len() == 0 {
        return Ok(false);
    }
    let mut last = [0];
    file.seek(SeekFrom::End(-1))?;
    file.read_exact(&mut last)?;
    Ok(last != *b"\n")
}

pub(crate) fn write_atomically(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    }
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    let temp = PathBuf::from(temp);
    File::create(&temp)
        .and_then(|mut file| file.write_all(bytes))
        .with_context(|| format!("writing {}", temp.display()))?;
    fs::rename(&temp, path).with_context(|| format!("replacing {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{ItemKind, SessionRef};
    use crate::harness::HarnessId;

    fn store() -> (tempfile::TempDir, ThreadStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = ThreadStore::open(dir.path()).unwrap();
        (dir, store)
    }

    fn meta(title: &str, updated_at: u64) -> ThreadMeta {
        let mut meta = ThreadMeta::new(
            ThreadId::generate(),
            title,
            HarnessId::new("replay"),
            "/tmp".into(),
        );
        meta.updated_at = updated_at;
        meta
    }

    fn message(id: &str, text: &str) -> Item {
        Item {
            id: id.into(),
            kind: ItemKind::AssistantMessage { text: text.into() },
        }
    }

    #[test]
    fn lists_threads_newest_first() {
        let (_dir, store) = store();
        store.save_meta(&meta("old", 100)).unwrap();
        store.save_meta(&meta("new", 300)).unwrap();
        store.save_meta(&meta("middle", 200)).unwrap();

        let titles: Vec<String> = store.list().unwrap().into_iter().map(|m| m.title).collect();
        assert_eq!(titles, ["new", "middle", "old"]);
    }

    #[test]
    fn saving_meta_again_replaces_it() {
        let (_dir, store) = store();
        let mut thread = meta("first title", 100);
        store.save_meta(&thread).unwrap();

        thread.title = "second title".into();
        thread.session = Some(SessionRef {
            native_id: "abc".into(),
            resume_cursor: None,
        });
        store.save_meta(&thread).unwrap();

        assert_eq!(store.list().unwrap(), [thread]);
    }

    #[test]
    fn items_round_trip_in_order() {
        let (_dir, store) = store();
        let thread = meta("t", 1);
        store.save_meta(&thread).unwrap();
        assert_eq!(store.load_items(&thread.id).unwrap(), []);

        let items = [message("a", "one"), message("b", "two\nlines")];
        for item in &items {
            store.append_item(&thread.id, item).unwrap();
        }
        assert_eq!(store.load_items(&thread.id).unwrap(), items);
    }

    #[test]
    fn an_image_is_saved_under_a_name_that_finds_it_again() {
        let (_dir, store) = store();
        let id = ThreadId::generate();
        let file = store
            .save_image(&id, "image/png", b"not really a png")
            .unwrap();
        assert!(file.ends_with(".png"));
        let path = store.image_path(&id, &file).unwrap();
        assert_eq!(fs::read(path).unwrap(), b"not really a png");

        let other = store.save_image(&id, "image/png", b"another").unwrap();
        assert_ne!(file, other, "each image gets its own file");
        assert!(store.save_image(&id, "image/tiff", b"x").is_err());
    }

    #[test]
    fn discarding_images_removes_a_folder_only_if_nothing_else_is_in_it() {
        let (dir, store) = store();
        let folder = |id: &ThreadId| dir.path().join("threads").join(id.as_str());

        let unsent = ThreadId::generate();
        let file = store.save_image(&unsent, "image/png", b"x").unwrap();
        store.discard_images(&unsent, [file.as_str()]);
        assert!(!folder(&unsent).exists());

        let saved = meta("saved", 1);
        store.save_meta(&saved).unwrap();
        let kept = store.save_image(&saved.id, "image/png", b"kept").unwrap();
        let gone = store.save_image(&saved.id, "image/png", b"gone").unwrap();
        store.discard_images(&saved.id, [gone.as_str(), "../meta.json"]);
        assert!(store.image_path(&saved.id, &kept).unwrap().exists());
        assert!(!store.image_path(&saved.id, &gone).unwrap().exists());
        assert_eq!(store.list().unwrap(), [saved]);
    }

    #[test]
    fn an_image_name_cannot_leave_the_thread_folder() {
        let (_dir, store) = store();
        let id = ThreadId::generate();
        assert!(store.image_path(&id, "a.png").is_some());
        for name in ["../a.png", "/etc/passwd", "sub/a.png", "..", ""] {
            assert!(store.image_path(&id, name).is_none(), "{name:?}");
        }
    }

    #[test]
    fn a_cut_off_last_line_is_dropped() {
        let (dir, store) = store();
        let thread = meta("t", 1);
        store.save_meta(&thread).unwrap();
        store
            .append_item(&thread.id, &message("a", "kept"))
            .unwrap();

        let log = dir
            .path()
            .join("threads")
            .join(thread.id.as_str())
            .join(LOG_FILE);
        let mut file = OpenOptions::new().append(true).open(log).unwrap();
        file.write_all(br#"{"id":"b","kind":"assistant_mess"#)
            .unwrap();

        assert_eq!(
            store.load_items(&thread.id).unwrap(),
            [message("a", "kept")]
        );
    }

    #[test]
    fn a_line_cut_off_anywhere_leaves_the_chat_readable_and_writable() {
        let (dir, store) = store();
        let rewind = Rewind {
            rewound_to: "a".into(),
        };
        let lines = [
            (
                serde_json::to_vec(&message("b", "é 🧊")).unwrap(),
                vec!["a", "b"],
            ),
            (serde_json::to_vec(&rewind).unwrap(), vec![]),
        ];
        for (line, when_whole) in lines {
            for cut in 1..=line.len() {
                let thread = meta("t", 1);
                store.save_meta(&thread).unwrap();
                store.append_item(&thread.id, &message("a", "a")).unwrap();
                let log = dir
                    .path()
                    .join("threads")
                    .join(thread.id.as_str())
                    .join(LOG_FILE);
                let mut file = OpenOptions::new().append(true).open(log).unwrap();
                file.write_all(&line[..cut]).unwrap();

                let ids = || -> Vec<String> {
                    let items = store.load_items(&thread.id);
                    let items = items.unwrap_or_else(|error| panic!("cut at {cut}: {error:#}"));
                    items.into_iter().map(|item| item.id).collect()
                };
                let mut expected = match cut == line.len() {
                    true => when_whole.clone(),
                    false => vec!["a"],
                };
                assert_eq!(ids(), expected, "cut at {cut}");
                for id in ["c", "d"] {
                    store.append_item(&thread.id, &message(id, id)).unwrap();
                    expected.push(id);
                    assert_eq!(ids(), expected, "cut at {cut}, then saved {id}");
                }
            }
        }
    }

    #[test]
    fn a_damaged_line_in_the_middle_is_an_error() {
        let (dir, store) = store();
        let thread = meta("t", 1);
        store.save_meta(&thread).unwrap();

        let log = dir
            .path()
            .join("threads")
            .join(thread.id.as_str())
            .join(LOG_FILE);
        fs::write(&log, "not json\n").unwrap();
        store
            .append_item(&thread.id, &message("a", "after"))
            .unwrap();

        assert!(store.load_items(&thread.id).is_err());
    }

    #[test]
    fn a_rewind_hides_what_came_after_without_rewriting_the_log() {
        let (_dir, store) = store();
        let thread = meta("t", 1);
        store.save_meta(&thread).unwrap();
        for id in ["a", "b", "c"] {
            store.append_item(&thread.id, &message(id, id)).unwrap();
        }
        let before = store.log_len(&thread.id);

        store.append_rewind(&thread.id, "b").unwrap();
        assert!(store.log_len(&thread.id) > before);
        assert_eq!(store.load_items(&thread.id).unwrap(), [message("a", "a")]);

        store.append_item(&thread.id, &message("d", "d")).unwrap();
        assert_eq!(
            store.load_items(&thread.id).unwrap(),
            [message("a", "a"), message("d", "d")]
        );

        store.append_rewind(&thread.id, "a").unwrap();
        assert_eq!(store.load_items(&thread.id).unwrap(), []);
    }

    #[test]
    fn a_deleted_thread_is_gone_with_its_folder() {
        let (dir, store) = store();
        let kept = meta("kept", 1);
        let gone = meta("gone", 2);
        store.save_meta(&kept).unwrap();
        store.save_meta(&gone).unwrap();
        store.append_item(&gone.id, &message("1", "hi")).unwrap();

        store.delete(&gone.id).unwrap();
        assert_eq!(store.list().unwrap(), [kept]);
        assert!(!dir.path().join("threads").join(gone.id.as_str()).exists());
        store.delete(&gone.id).unwrap();
    }

    #[test]
    fn a_deleted_chat_takes_its_own_folder_along_only_if_it_holds_nothing() {
        let (dir, store) = store();
        let chat_in = |name: &str, is_own: bool| {
            let mut chat = meta(name, 1);
            chat.working_dir = dir.path().join(name);
            chat.own_folder = is_own;
            fs::create_dir(&chat.working_dir).unwrap();
            store.save_meta(&chat).unwrap();
            chat
        };
        let unused = chat_in("unused", true);
        let used = chat_in("used", true);
        fs::write(used.working_dir.join("report.md"), "work").unwrap();
        let picked = chat_in("picked", false);

        for chat in [&unused, &used, &picked] {
            store.delete(&chat.id).unwrap();
        }
        assert!(store.list().unwrap().is_empty());
        assert!(!unused.working_dir.exists());
        assert!(used.working_dir.join("report.md").is_file());
        assert!(picked.working_dir.is_dir(), "it was never the chat's own");
    }

    #[test]
    fn deleting_cannot_leave_the_threads_folder() {
        let (dir, store) = store();
        let outside = dir.path().join("keep");
        fs::create_dir_all(&outside).unwrap();
        for name in ["../keep", "..", "", "/tmp"] {
            let id: ThreadId = serde_json::from_value(serde_json::json!(name)).unwrap();
            assert!(store.delete(&id).is_err(), "{name:?} was accepted");
        }
        assert!(outside.is_dir());
        assert!(dir.path().join("threads").is_dir());
    }

    #[test]
    fn a_thread_from_a_newer_version_is_left_out_of_the_list() {
        let (_dir, store) = store();
        store.save_meta(&meta("readable", 1)).unwrap();
        let mut newer = meta("from the future", 2);
        newer.version = META_VERSION + 1;
        store.save_meta(&newer).unwrap();

        let titles: Vec<String> = store.list().unwrap().into_iter().map(|m| m.title).collect();
        assert_eq!(titles, ["readable"]);
    }

    #[test]
    fn a_folder_without_meta_is_left_out_of_the_list() {
        let (dir, store) = store();
        store.save_meta(&meta("good", 1)).unwrap();
        fs::create_dir_all(dir.path().join("threads").join("stray")).unwrap();

        assert_eq!(store.list().unwrap().len(), 1);
    }
}
