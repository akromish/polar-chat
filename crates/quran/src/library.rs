use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, ensure};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;

use crate::content::{self, Snapshot};
use crate::service::{Changes, Problem, Service, Session};
use crate::speaker::Speaker;
use crate::{Font, FontName, KeyStore, Keychain, Keys, PAGES, Quran, WordKey};

const VERSION: u32 = 1;
const RESOURCES: &str = "quran_core:1;mushafs:19;translations:20;word_by_word_translations:59";
const CORE: (&str, &str) = ("quran_core", "quran_core/1");
const MUSHAF: (&str, &str) = ("mushafs", "mushafs/19");
const TRANSLATION: (&str, &str) = ("translations", "translations/20");
const MEANINGS: (&str, &str) = ("word_by_word_translations", "word_by_word_translations/59");
const MOST_RECORDINGS: usize = 256;
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const REFRESH_AFTER: Duration = DAY;
const KEEP_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);

pub trait QuranSource: Send + Sync {
    fn saved(&self) -> Option<Saved>;
    fn refresh(&self) -> Result<Saved, Problem>;
    fn save_keys(&self, keys: &Keys) -> Result<(), Problem>;
    fn missing_fonts(&self) -> HashSet<FontName>;
    fn font(&self, name: FontName) -> Option<Font>;
    fn download_font(&self, name: FontName) -> Result<(), Problem>;
    fn recording(&self, word: WordKey) -> Result<Arc<[u8]>, Problem>;
    fn play(&self, recording: Arc<[u8]>);
}

#[derive(Serialize, Deserialize)]
pub struct Saved {
    version: u32,
    resources: String,
    sync_token: String,
    synced_at: u64,
    pub quran: Quran,
}

impl Saved {
    pub fn new(quran: Quran, sync_token: String, synced_at: SystemTime) -> Self {
        let since_epoch = synced_at.duration_since(UNIX_EPOCH).unwrap_or_default();
        Self {
            version: VERSION,
            resources: RESOURCES.into(),
            sync_token,
            synced_at: since_epoch.as_secs(),
            quran,
        }
    }

    fn age(&self) -> Duration {
        SystemTime::now()
            .duration_since(UNIX_EPOCH + Duration::from_secs(self.synced_at))
            .unwrap_or_default()
    }

    pub fn days_left(&self) -> u64 {
        let left = KEEP_FOR.saturating_sub(self.age());
        left.as_secs().div_ceil(DAY.as_secs())
    }

    pub fn is_due(&self) -> bool {
        self.age() >= REFRESH_AFTER
    }

    pub fn is_expired(&self) -> bool {
        self.age() >= KEEP_FOR
    }
}

pub struct Library {
    folder: PathBuf,
    service: Service,
    keys: Box<dyn KeyStore>,
    recordings: Mutex<HashMap<WordKey, Arc<[u8]>>>,
    speaker: Speaker,
}

impl Library {
    pub fn new(folder: PathBuf) -> Self {
        Self::with(folder, Service::default(), Box::new(Keychain::default()))
    }

    fn with(folder: PathBuf, service: Service, keys: Box<dyn KeyStore>) -> Self {
        Self {
            folder,
            service,
            keys,
            recordings: Mutex::default(),
            speaker: Speaker::default(),
        }
    }

    fn text_file(&self) -> PathBuf {
        self.folder.join("quran.json")
    }

    fn font_file(&self, name: FontName) -> PathBuf {
        self.folder.join("fonts").join(match name {
            FontName::SurahNames => "surah-names.ttf".into(),
            FontName::Page(page) => format!("p{page}.ttf"),
        })
    }

    fn sign_in(&self) -> Result<Session, Problem> {
        let keys = self.keys.read()?.ok_or(Problem::NoKeys)?;
        self.service.sign_in(&keys)
    }

    fn fetch(&self, session: &Session, changes: &Changes) -> Result<Quran, Problem> {
        std::thread::scope(|scope| {
            let core = scope.spawn(|| self.snapshot(session, changes, CORE));
            let mushaf = scope.spawn(|| self.snapshot(session, changes, MUSHAF));
            let meanings = scope.spawn(|| self.snapshot(session, changes, MEANINGS));
            let translation = self.snapshot(session, changes, TRANSLATION);
            let stopped = || Problem::Failed("The download from quran.com stopped.".into());
            Ok(content::build(
                core.join().map_err(|_| stopped())??,
                mushaf.join().map_err(|_| stopped())??,
                translation?,
                meanings.join().map_err(|_| stopped())??,
            )
            .context("What quran.com sent is not whole, so it was not used")?)
        })
    }

    fn snapshot<Record: DeserializeOwned>(
        &self,
        session: &Session,
        changes: &Changes,
        (group, path): (&str, &str),
    ) -> Result<Vec<Record>, Problem> {
        let Snapshot {
            sync_sequence,
            records,
        } = self.service.snapshot(session, path)?;
        let is_older = changes
            .mutations
            .iter()
            .any(|change| change.resource_group == group && change.sequence > sync_sequence);
        match is_older {
            true => Err(Problem::Failed(
                "quran.com is still preparing its newest version.".into(),
            )),
            false => Ok(records),
        }
    }
}

impl QuranSource for Library {
    fn saved(&self) -> Option<Saved> {
        let saved: Saved = serde_json::from_slice(&fs::read(self.text_file()).ok()?).ok()?;
        (saved.version == VERSION && saved.resources == RESOURCES).then_some(saved)
    }

    fn refresh(&self) -> Result<Saved, Problem> {
        let saved = self.saved();
        let session = match self.sign_in() {
            Err(problem @ (Problem::NoKeys | Problem::KeysRefused)) => {
                if saved.is_none_or(|saved| saved.is_expired()) {
                    remove(&self.text_file())?;
                }
                return Err(problem);
            }
            session => session?,
        };
        let since = saved.as_ref().map(|saved| saved.sync_token.as_str());
        let changes = self.service.changes(&session, RESOURCES, since)?;
        let is_withdrawn = |(group, _): (&str, &str)| {
            let mut of_group = changes.mutations.iter().rev();
            of_group
                .find(|change| change.resource_group == group)
                .is_some_and(|change| change.kind == "RESOURCE_DELETE")
        };
        if [CORE, MUSHAF, TRANSLATION, MEANINGS]
            .into_iter()
            .any(is_withdrawn)
        {
            remove(&self.text_file())?;
            return Err(Problem::Withdrawn);
        }
        let is_same = changes
            .mutations
            .iter()
            .all(|change| change.kind == "RESOURCE_UPDATE");
        let quran = match saved {
            Some(saved) if is_same => saved.quran,
            _ => self.fetch(&session, &changes)?,
        };
        let saved = Saved::new(quran, changes.sync_token, SystemTime::now());
        let bytes = serde_json::to_vec(&saved).map_err(anyhow::Error::from)?;
        write(&self.text_file(), &bytes)?;
        Ok(saved)
    }

    fn save_keys(&self, keys: &Keys) -> Result<(), Problem> {
        self.service.sign_in(keys)?;
        Ok(self.keys.write(keys)?)
    }

    fn missing_fonts(&self) -> HashSet<FontName> {
        (1..=PAGES)
            .map(FontName::Page)
            .chain([FontName::SurahNames])
            .filter(|&name| !self.font_file(name).exists())
            .collect()
    }

    fn font(&self, name: FontName) -> Option<Font> {
        let font = Font::read(fs::read(self.font_file(name)).ok()?)?;
        (font.family() == name.family()).then_some(font)
    }

    fn download_font(&self, name: FontName) -> Result<(), Problem> {
        let bytes = self.service.font(name)?;
        let family = Font::read(bytes.clone()).map(|font| font.family());
        if family != Some(name.family()) {
            return Err(Problem::Failed(
                "quran.com sent a different font than the one asked for.".into(),
            ));
        }
        Ok(write(&self.font_file(name), &bytes)?)
    }

    fn recording(&self, word: WordKey) -> Result<Arc<[u8]>, Problem> {
        let recordings = || {
            self.recordings
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
        };
        if let Some(recording) = recordings().get(&word) {
            return Ok(recording.clone());
        }
        let recording: Arc<[u8]> = self.service.recording(word)?.into();
        let mut recordings = recordings();
        if recordings.len() >= MOST_RECORDINGS {
            recordings.clear();
        }
        recordings.insert(word, recording.clone());
        Ok(recording)
    }

    fn play(&self, recording: Arc<[u8]>) {
        self.speaker.play(recording);
    }
}

fn write(path: &Path, bytes: &[u8]) -> Result<()> {
    let folder = path.parent().context("the file is in no folder")?;
    fs::create_dir_all(folder).with_context(|| format!("creating {}", folder.display()))?;
    let mut file = NamedTempFile::new_in(folder)?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    let written = file.persist(path)?.metadata()?.len();
    ensure!(
        written == bytes.len() as u64,
        "{} was cut off",
        path.display()
    );
    Ok(())
}

fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
            Err(error).with_context(|| format!("removing {}", path.display()))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;
