//! User preferences, stored as a hand-editable `settings.json`.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::event::PermissionMode;
use crate::harness::HarnessId;
use crate::paths;
use crate::store::write_atomically;

/// Every field has a default, so an older or partial file still loads.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The one folder every new chat works in, e.g. `"~/git"`. There are no
    /// projects to pick: agents are told where to go in the conversation.
    /// When unset, chats share an empty folder of the app's own.
    pub working_dir: Option<PathBuf>,
    /// The permission mode a new chat starts in: `"ask"`, `"accept_edits"`,
    /// `"plan"` or `"full_access"`. A chat's mode can be changed afterwards,
    /// but this is the only way into full access.
    pub permission_mode: PermissionMode,
    /// The harness a new chat starts with.
    pub default_harness: Option<HarnessId>,
    /// Where to find a harness's CLI, for harnesses that are not found
    /// automatically, e.g. `{"claude": "/opt/tools/claude"}`.
    pub harness_paths: BTreeMap<HarnessId, PathBuf>,
}

impl Settings {
    /// Loads settings from `path`. A missing file means default settings.
    pub fn load(path: &Path) -> Result<Self> {
        match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("parsing {}", path.display())),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error).with_context(|| format!("reading {}", path.display())),
        }
    }

    /// The folder new chats work in: the configured one, or the app's own.
    pub fn resolve_working_dir(&self, data_dir: &Path) -> PathBuf {
        match &self.working_dir {
            Some(configured) => paths::expand_home(configured),
            None => paths::default_working_dir(data_dir),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        write_atomically(path, &serde_json::to_vec_pretty(self)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_file_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings::load(&dir.path().join("settings.json")).unwrap();
        assert_eq!(settings, Settings::default());
    }

    #[test]
    fn settings_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("settings.json");
        let settings = Settings {
            working_dir: Some("~/git".into()),
            permission_mode: PermissionMode::AcceptEdits,
            default_harness: Some(HarnessId::new("claude")),
            harness_paths: [(HarnessId::new("claude"), "/opt/tools/claude".into())].into(),
        };
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), settings);
    }

    #[test]
    fn the_working_folder_is_the_configured_one_or_the_apps_own() {
        let data_dir = Path::new("/data");
        assert_eq!(
            Settings::default().resolve_working_dir(data_dir),
            Path::new("/data/workspace")
        );

        let configured: Settings = serde_json::from_str(r#"{"working_dir": "~/git"}"#).unwrap();
        assert_eq!(
            configured.resolve_working_dir(data_dir),
            dirs::home_dir().unwrap().join("git")
        );
    }

    #[test]
    fn unknown_and_missing_fields_are_tolerated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(&path, r#"{"some_future_setting": true}"#).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), Settings::default());
    }

    #[test]
    fn a_malformed_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(&path, "{not json").unwrap();
        assert!(Settings::load(&path).is_err());
    }
}
