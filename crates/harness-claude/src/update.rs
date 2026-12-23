use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

use anyhow::Result;
use polar_core::update::{homebrew_name, npm_owns, read_version, run_update};
use polar_core::{Channel, Feed, How, Installed, InstalledBy, Version, Way};
use serde_json::Value;

const NPM_PACKAGE: &str = "@anthropic-ai/claude-code";
const VERSIONS_FOLDER: &str = "/claude/versions/";
const UPDATES_ARE_OFF: &str = "DISABLE_UPDATES";

#[cfg(target_os = "macos")]
const MANAGED_FOLDER: &str = "/Library/Application Support/ClaudeCode";
#[cfg(not(target_os = "macos"))]
const MANAGED_FOLDER: &str = "/etc/claude-code";

#[derive(Debug, PartialEq, Eq)]
struct Preferences {
    channel: Channel,
    updates_are_off: bool,
}

pub(crate) fn installed(binary: &Path) -> Result<Option<Installed>> {
    let Some((by, cask_channel)) = origin(binary, &fs::canonicalize(binary)?) else {
        return Ok(None);
    };
    let preferences = Preferences::of(&settings_files());
    if preferences.updates_are_off || env::var(UPDATES_ARE_OFF).is_ok_and(|value| is_on(&value)) {
        return Ok(None);
    }
    let version = read_version(claude(binary, "--version"))?;
    Ok(version.map(|version| Installed {
        version,
        by,
        channel: cask_channel.unwrap_or(preferences.channel),
    }))
}

pub(crate) fn way(installed: &Installed) -> Option<Way> {
    let (feed, how) = match (installed.by, installed.channel) {
        (InstalledBy::Itself, Channel::Latest) => (
            Feed::text("https://downloads.claude.ai/claude-code-releases/latest"),
            How::ByTheApp,
        ),
        (InstalledBy::Itself, Channel::Stable) => (
            Feed::text("https://downloads.claude.ai/claude-code-releases/stable"),
            How::ByTheApp,
        ),
        (InstalledBy::Npm, Channel::Latest) => (
            Feed::json(
                "https://registry.npmjs.org/@anthropic-ai/claude-code/latest",
                "/version",
            ),
            How::ByHand("npm install -g @anthropic-ai/claude-code@latest"),
        ),
        (InstalledBy::Npm, Channel::Stable) => (
            Feed::json(
                "https://registry.npmjs.org/@anthropic-ai/claude-code/stable",
                "/version",
            ),
            How::ByHand("npm install -g @anthropic-ai/claude-code@stable"),
        ),
        (InstalledBy::Homebrew, Channel::Latest) => (
            Feed::json(
                "https://formulae.brew.sh/api/cask/claude-code@latest.json",
                "/version",
            ),
            How::ByHand("brew upgrade --cask claude-code@latest"),
        ),
        (InstalledBy::Homebrew, Channel::Stable) => (
            Feed::json(
                "https://formulae.brew.sh/api/cask/claude-code.json",
                "/version",
            ),
            How::ByHand("brew upgrade --cask claude-code"),
        ),
    };
    Some(Way { feed, how })
}

pub(crate) fn run(binary: &Path, wanted: Version) -> Result<Version> {
    run_update(claude(binary, "update"), wanted, || {
        read_version(claude(binary, "--version"))
    })
}

fn claude(binary: &Path, argument: &str) -> Command {
    let mut command = Command::new(binary);
    command
        .arg(argument)
        .current_dir(env::temp_dir())
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_ENTRYPOINT");
    command
}

fn origin(binary: &Path, real_path: &Path) -> Option<(InstalledBy, Option<Channel>)> {
    if npm_owns(real_path, NPM_PACKAGE) {
        return Some((InstalledBy::Npm, None));
    }
    match homebrew_name(real_path) {
        Some("claude-code") => return Some((InstalledBy::Homebrew, Some(Channel::Stable))),
        Some("claude-code@latest") => return Some((InstalledBy::Homebrew, Some(Channel::Latest))),
        Some(_) => return None,
        None => {}
    }
    let keeps_versions = real_path.to_string_lossy().contains(VERSIONS_FOLDER);
    let is_one_version = binary.to_string_lossy().contains(VERSIONS_FOLDER);
    (keeps_versions && !is_one_version).then_some((InstalledBy::Itself, None))
}

fn is_on(value: &str) -> bool {
    !matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "" | "0" | "false" | "no" | "off"
    )
}

impl Preferences {
    fn of(files: &[PathBuf]) -> Self {
        let settings: Vec<Value> = files
            .iter()
            .filter_map(|file| serde_json::from_slice(&fs::read(file).ok()?).ok())
            .collect();
        let last = |pointer: &str| {
            let mut found = settings
                .iter()
                .rev()
                .map(|settings| settings.pointer(pointer));
            found.find_map(|value| value?.as_str())
        };
        Self {
            channel: match last("/autoUpdatesChannel") {
                Some("stable") => Channel::Stable,
                _ => Channel::Latest,
            },
            updates_are_off: last("/env/DISABLE_UPDATES").is_some_and(is_on),
        }
    }
}

fn settings_files() -> Vec<PathBuf> {
    let own = env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(env::var_os("HOME")?).join(".claude")));
    let managed = Path::new(MANAGED_FOLDER);
    let mut dropped_in: Vec<PathBuf> = fs::read_dir(managed.join("managed-settings.d"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    dropped_in.sort();
    own.map(|folder| folder.join("settings.json"))
        .into_iter()
        .chain([managed.join("managed-settings.json")])
        .chain(dropped_in)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin_of(real_path: &str) -> Option<(InstalledBy, Option<Channel>)> {
        origin(Path::new("/u/.local/bin/claude"), Path::new(real_path))
    }

    #[test]
    fn the_real_path_says_how_it_was_installed() {
        let itself = Some((InstalledBy::Itself, None));
        assert_eq!(origin_of("/u/.local/share/claude/versions/2.1.355"), itself);
        let bundle =
            "/u/.local/share/claude/versions/bundles/2.1.355/claude.app/Contents/MacOS/claude";
        assert_eq!(origin_of(bundle), itself);
        assert_eq!(
            origin_of("/opt/homebrew/lib/node_modules/@anthropic-ai/claude-code/cli.js"),
            Some((InstalledBy::Npm, None))
        );
        assert_eq!(
            origin_of("/opt/homebrew/Caskroom/claude-code/2.1.352/claude"),
            Some((InstalledBy::Homebrew, Some(Channel::Stable)))
        );
        assert_eq!(
            origin_of("/opt/homebrew/Caskroom/claude-code@latest/2.1.357/claude"),
            Some((InstalledBy::Homebrew, Some(Channel::Latest)))
        );
        assert_eq!(origin_of("/u/bin/my-wrapper"), None);
    }

    #[test]
    fn one_version_chosen_in_the_settings_is_left_alone() {
        let one = Path::new("/u/.local/share/claude/versions/2.1.355");
        assert_eq!(origin(one, one), None);
    }

    #[test]
    fn only_its_own_install_is_updated_by_the_app() {
        for by in [InstalledBy::Itself, InstalledBy::Npm, InstalledBy::Homebrew] {
            for channel in [Channel::Latest, Channel::Stable] {
                let version = Version::new(2, 1, 355);
                let way = way(&Installed {
                    version,
                    by,
                    channel,
                })
                .unwrap();
                let by_the_app = way.how == How::ByTheApp;
                assert_eq!(by_the_app, by == InstalledBy::Itself);
            }
        }
    }

    #[test]
    fn the_last_settings_file_decides() {
        let folder = tempfile::tempdir().unwrap();
        let file = |name: &str, text: &str| {
            let path = folder.path().join(name);
            fs::write(&path, text).unwrap();
            path
        };
        let own = file("own.json", r#"{"autoUpdatesChannel":"stable"}"#);
        let managed = file(
            "managed.json",
            r#"{"autoUpdatesChannel":"latest","env":{"DISABLE_UPDATES":"1"}}"#,
        );
        let damaged = file("damaged.json", "{");
        let missing = folder.path().join("missing.json");
        let read = |files: &[&PathBuf]| {
            Preferences::of(&files.iter().copied().cloned().collect::<Vec<_>>())
        };
        let preferences = |channel, updates_are_off| Preferences {
            channel,
            updates_are_off,
        };
        assert_eq!(
            read(&[&missing, &damaged]),
            preferences(Channel::Latest, false)
        );
        assert_eq!(read(&[&own, &missing]), preferences(Channel::Stable, false));
        assert_eq!(read(&[&own, &managed]), preferences(Channel::Latest, true));
    }

    #[test]
    fn a_switch_can_say_no() {
        assert!(is_on("1") && is_on("true"));
        assert!(!is_on("0") && !is_on("false") && !is_on(""));
    }
}
