use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::event::PermissionMode;
use crate::follow_up::FollowUp;
use crate::harness::HarnessId;
use crate::paths;
use crate::store::write_atomically;
use crate::thread::ThreadMeta;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompletedWorktrees {
    #[default]
    PutAway,
    Keep,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateChecks {
    #[default]
    On,
    Off,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelScores {
    #[default]
    On,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionChoice {
    LastUsed,
    #[serde(untagged)]
    Mode(PermissionMode),
}

impl Default for PermissionChoice {
    fn default() -> Self {
        PermissionChoice::Mode(PermissionMode::default())
    }
}

impl PermissionChoice {
    pub fn resolve(self, threads: &[ThreadMeta]) -> PermissionMode {
        match self {
            PermissionChoice::Mode(mode) => mode,
            PermissionChoice::LastUsed => threads
                .iter()
                .max_by_key(|meta| meta.updated_at)
                .map(|meta| meta.permission_mode)
                .unwrap_or_default(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "SavedTitleChoice", into = "SavedTitleChoice")]
pub enum TitleChoice {
    #[default]
    HarnessDefault,
    Off,
    Model(String),
    ModelOf(HarnessId, String),
}

const TITLES_OFF: &str = "off";

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum SavedTitleChoice {
    ModelOf { harness: HarnessId, model: String },
    Word(Option<String>),
}

impl From<SavedTitleChoice> for TitleChoice {
    fn from(saved: SavedTitleChoice) -> Self {
        match saved {
            SavedTitleChoice::ModelOf { harness, model } => TitleChoice::ModelOf(harness, model),
            SavedTitleChoice::Word(None) => TitleChoice::HarnessDefault,
            SavedTitleChoice::Word(Some(word)) if word == TITLES_OFF => TitleChoice::Off,
            SavedTitleChoice::Word(Some(model)) => TitleChoice::Model(model),
        }
    }
}

impl From<TitleChoice> for SavedTitleChoice {
    fn from(choice: TitleChoice) -> Self {
        match choice {
            TitleChoice::HarnessDefault => SavedTitleChoice::Word(None),
            TitleChoice::Off => SavedTitleChoice::Word(Some(TITLES_OFF.to_owned())),
            TitleChoice::Model(model) => SavedTitleChoice::Word(Some(model)),
            TitleChoice::ModelOf(harness, model) => SavedTitleChoice::ModelOf { harness, model },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentCommand {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub command: PathBuf,
    #[serde(default)]
    pub args: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub working_dir: Option<PathBuf>,
    pub chat_folders: Option<PathBuf>,
    pub permission_mode: PermissionChoice,
    pub default_harness: Option<HarnessId>,
    pub theme: ThemeChoice,
    pub follow_up: FollowUp,
    pub title_model: TitleChoice,
    pub completed_worktrees: CompletedWorktrees,
    pub update_checks: UpdateChecks,
    pub model_scores: ModelScores,
    pub sidebar_width: Option<f32>,
    pub sidebar_hidden: bool,
    pub panel_width: Option<f32>,
    pub dictation_words: Vec<String>,
    pub quran_verse: Option<String>,
    pub quran_reading: Option<String>,
    pub harness_paths: BTreeMap<HarnessId, PathBuf>,
    pub acp_agents: BTreeMap<HarnessId, AgentCommand>,
    pub machines: Vec<Machine>,
    pub last_machine: Option<String>,
    pub any_machine: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Machine {
    pub name: String,
    pub ssh: String,
    #[serde(default = "home_folder")]
    pub folder: PathBuf,
    #[serde(default)]
    pub browser: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_build: Option<String>,
}

fn home_folder() -> PathBuf {
    "~".into()
}

impl Machine {
    pub fn named_in(ssh: &str, folder: &str, others: &[Self]) -> Self {
        let host = ssh.rsplit('@').next().unwrap_or(ssh);
        let is_address = host.contains(':') || host.parse::<std::net::Ipv4Addr>().is_ok();
        let short = match is_address {
            true => host,
            false => host.split('.').next().unwrap_or(host),
        };
        let is_free = |name: &str| others.iter().all(|other| other.name != name);
        let name = (2..)
            .map(|count| format!("{short} {count}"))
            .find(|name| is_free(name))
            .filter(|_| !is_free(short))
            .unwrap_or_else(|| short.to_owned());
        let folder = match folder.trim() {
            "" => home_folder(),
            folder => folder.into(),
        };
        Self {
            name,
            ssh: ssh.to_owned(),
            folder,
            browser: false,
            host_build: None,
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> Result<Self> {
        match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("parsing {}", path.display())),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error).with_context(|| format!("reading {}", path.display())),
        }
    }

    pub fn resolve_working_dir(&self) -> Option<PathBuf> {
        self.working_dir.as_deref().map(paths::expand_home)
    }

    pub fn resolve_chat_folders(&self, data_dir: &Path) -> PathBuf {
        match &self.chat_folders {
            Some(configured) => paths::expand_home(configured),
            None => paths::default_chat_folders(data_dir),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        write_atomically(path, &serde_json::to_vec_pretty(self)?)
    }

    pub fn write_one(path: &Path, key: &str, value: impl Serialize) -> Result<()> {
        let mut file: serde_json::Map<String, serde_json::Value> = match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("parsing {}", path.display()))?,
            Err(error) if error.kind() == ErrorKind::NotFound => serde_json::Map::new(),
            Err(error) => return Err(error).with_context(|| format!("reading {}", path.display())),
        };
        file.insert(key.to_owned(), serde_json::to_value(value)?);
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        write_atomically(path, &serde_json::to_vec_pretty(&file)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writing_one_setting_keeps_the_rest_of_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(
            &path,
            r#"{"working_dir": "~/git", "from_a_newer_version": [1, 2]}"#,
        )
        .unwrap();

        Settings::write_one(&path, "theme", ThemeChoice::Light).unwrap();
        Settings::write_one(&path, "default_harness", None::<HarnessId>).unwrap();

        let file: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            file,
            serde_json::json!({
                "working_dir": "~/git",
                "from_a_newer_version": [1, 2],
                "theme": "light",
                "default_harness": null,
            })
        );
        let settings = Settings::load(&path).unwrap();
        assert_eq!(settings.theme, ThemeChoice::Light);
        assert_eq!(settings.working_dir, Some(PathBuf::from("~/git")));
    }

    #[test]
    fn writing_a_setting_creates_a_missing_file_but_spares_a_broken_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new").join("settings.json");
        Settings::write_one(&path, "theme", ThemeChoice::Dark).unwrap();
        assert_eq!(Settings::load(&path).unwrap().theme, ThemeChoice::Dark);

        let broken = dir.path().join("broken.json");
        fs::write(&broken, "{ not json").unwrap();
        assert!(Settings::write_one(&broken, "theme", ThemeChoice::Dark).is_err());
        assert_eq!(fs::read_to_string(&broken).unwrap(), "{ not json");
    }

    #[test]
    fn the_title_model_is_a_model_or_off_and_absent_means_the_harnesss_own() {
        let read = |json: &str| serde_json::from_str::<Settings>(json).unwrap().title_model;
        assert_eq!(read("{}"), TitleChoice::HarnessDefault);
        assert_eq!(
            read(r#"{"title_model": null}"#),
            TitleChoice::HarnessDefault
        );
        assert_eq!(read(r#"{"title_model": "off"}"#), TitleChoice::Off);
        assert_eq!(
            read(r#"{"title_model": "haiku"}"#),
            TitleChoice::Model("haiku".into())
        );
        assert_eq!(
            serde_json::to_value(TitleChoice::Off).unwrap(),
            serde_json::json!("off")
        );

        let of_another = r#"{"title_model": {"harness": "codex", "model": "mini"}}"#;
        let choice = TitleChoice::ModelOf(HarnessId::new("codex"), "mini".into());
        assert_eq!(read(of_another), choice);
        assert_eq!(
            serde_json::to_value(choice).unwrap(),
            serde_json::json!({ "harness": "codex", "model": "mini" })
        );
    }

    #[test]
    fn a_machine_needs_only_a_name_and_an_ssh_name() {
        let read = |json: &str| serde_json::from_str::<Settings>(json).unwrap().machines;
        assert_eq!(read("{}"), []);
        let machine = &read(r#"{"machines": [{"name": "pc", "ssh": "me@pc"}]}"#)[0];
        assert_eq!(machine.folder, PathBuf::from("~"));
        assert!(!machine.browser);
    }

    #[test]
    fn a_new_machine_is_named_after_its_host() {
        let named = |ssh: &str, others: &[Machine]| Machine::named_in(ssh, " ", others);
        let pc = named("me@pc.tail1234.ts.net", &[]);
        assert_eq!((pc.name.as_str(), &pc.folder), ("pc", &"~".into()));
        assert_eq!(named("pc", &[pc]).name, "pc 2");
        assert_eq!(named("me@100.64.0.7", &[]).name, "100.64.0.7");
    }

    #[test]
    fn a_follow_up_steers_unless_the_file_says_queue() {
        let read = |json: &str| serde_json::from_str::<Settings>(json).unwrap().follow_up;
        assert_eq!(read("{}"), FollowUp::Steer);
        assert_eq!(read(r#"{"follow_up": "steer"}"#), FollowUp::Steer);
        assert_eq!(read(r#"{"follow_up": "queue"}"#), FollowUp::Queue);
    }

    #[test]
    fn a_completed_chats_worktree_is_put_away_unless_the_file_says_keep() {
        let read = |json: &str| {
            serde_json::from_str::<Settings>(json)
                .unwrap()
                .completed_worktrees
        };
        assert_eq!(read("{}"), CompletedWorktrees::PutAway);
        assert_eq!(
            read(r#"{"completed_worktrees": "put_away"}"#),
            CompletedWorktrees::PutAway
        );
        assert_eq!(
            read(r#"{"completed_worktrees": "keep"}"#),
            CompletedWorktrees::Keep
        );
    }

    #[test]
    fn updates_are_looked_for_unless_the_file_says_off() {
        let read = |json: &str| {
            serde_json::from_str::<Settings>(json)
                .unwrap()
                .update_checks
        };
        assert_eq!(read("{}"), UpdateChecks::On);
        assert_eq!(read(r#"{"update_checks": "on"}"#), UpdateChecks::On);
        assert_eq!(read(r#"{"update_checks": "off"}"#), UpdateChecks::Off);
    }

    #[test]
    fn the_default_permission_mode_is_a_mode_or_last_used_and_absent_means_ask() {
        let read = |json: &str| {
            serde_json::from_str::<Settings>(json)
                .unwrap()
                .permission_mode
        };
        assert_eq!(read("{}"), PermissionChoice::Mode(PermissionMode::Ask));
        assert_eq!(
            read(r#"{"permission_mode": "plan"}"#),
            PermissionChoice::Mode(PermissionMode::Plan)
        );
        assert_eq!(
            read(r#"{"permission_mode": "last_used"}"#),
            PermissionChoice::LastUsed
        );
        assert_eq!(
            serde_json::to_value(PermissionChoice::LastUsed).unwrap(),
            serde_json::json!("last_used")
        );
        assert_eq!(
            serde_json::to_value(PermissionChoice::Mode(PermissionMode::FullAccess)).unwrap(),
            serde_json::json!("full_access")
        );
    }

    #[test]
    fn last_used_is_the_mode_of_the_chat_used_most_recently() {
        use crate::thread::ThreadId;
        let chat = |mode, updated_at| {
            let mut meta = ThreadMeta::new(
                ThreadId::generate(),
                "A chat",
                HarnessId::new("alpha"),
                "/work".into(),
            );
            meta.permission_mode = mode;
            meta.updated_at = updated_at;
            meta
        };
        let threads = [
            chat(PermissionMode::Plan, 100),
            chat(PermissionMode::FullAccess, 300),
            chat(PermissionMode::AcceptEdits, 200),
        ];
        assert_eq!(
            PermissionChoice::LastUsed.resolve(&threads),
            PermissionMode::FullAccess
        );
        assert_eq!(PermissionChoice::LastUsed.resolve(&[]), PermissionMode::Ask);
        assert_eq!(
            PermissionChoice::Mode(PermissionMode::Plan).resolve(&threads),
            PermissionMode::Plan
        );
    }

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
            chat_folders: Some("~/scratch".into()),
            permission_mode: PermissionChoice::Mode(PermissionMode::AcceptEdits),
            default_harness: Some(HarnessId::new("claude")),
            theme: ThemeChoice::Light,
            follow_up: FollowUp::Queue,
            title_model: TitleChoice::Model("haiku".into()),
            completed_worktrees: CompletedWorktrees::Keep,
            update_checks: UpdateChecks::Off,
            model_scores: ModelScores::Off,
            sidebar_width: Some(320.),
            sidebar_hidden: true,
            panel_width: Some(520.),
            dictation_words: vec!["GPUI".into()],
            quran_verse: Some("7:24".into()),
            quran_reading: Some("arabic".into()),
            harness_paths: [(HarnessId::new("claude"), "/opt/tools/claude".into())].into(),
            acp_agents: BTreeMap::from([(
                HarnessId::new("gemini"),
                AgentCommand {
                    name: Some("Gemini CLI".into()),
                    command: "/opt/bin/gemini".into(),
                    args: vec!["--acp".into()],
                },
            )]),
            machines: vec![Machine::named_in("me@pc", "~/git", &[])],
            last_machine: Some("pc".into()),
            any_machine: true,
        };
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), settings);
    }

    #[test]
    fn there_is_a_base_folder_only_if_one_is_configured() {
        assert_eq!(Settings::default().resolve_working_dir(), None);

        let configured: Settings = serde_json::from_str(r#"{"working_dir": "~/git"}"#).unwrap();
        assert_eq!(
            configured.resolve_working_dir(),
            Some(dirs::home_dir().unwrap().join("git"))
        );
    }

    #[test]
    fn the_chats_own_folders_are_in_the_home_folder_unless_configured() {
        let data_dir = Path::new("/data");
        let home = dirs::home_dir().unwrap();
        assert_eq!(
            Settings::default().resolve_chat_folders(data_dir),
            home.join("polar-code")
        );

        let configured: Settings =
            serde_json::from_str(r#"{"chat_folders": "~/scratch"}"#).unwrap();
        assert_eq!(
            configured.resolve_chat_folders(data_dir),
            home.join("scratch")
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
