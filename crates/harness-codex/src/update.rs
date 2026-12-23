use std::path::Path;
use std::process::Command;
use std::{env, fs};

use anyhow::Result;
use polar_core::update::{homebrew_name, npm_owns, read_version, run_update};
use polar_core::{Channel, Feed, How, Installed, InstalledBy, Version, Way};

const NPM_PACKAGE: &str = "@openai/codex";
const RELEASES_FOLDER: &str = "/packages/standalone/releases/";
const HAS_AN_UPDATE_COMMAND: Version = Version::new(0, 126, 0);

pub(crate) fn installed(binary: &Path) -> Result<Option<Installed>> {
    let Some(by) = origin(binary, &fs::canonicalize(binary)?) else {
        return Ok(None);
    };
    let version = read_version(codex(binary, "--version"))?;
    Ok(version.map(|version| Installed {
        version,
        by,
        channel: Channel::Latest,
    }))
}

pub(crate) fn way(installed: &Installed) -> Option<Way> {
    let (feed, how) = match installed.by {
        InstalledBy::Itself => (
            Feed::json(
                "https://releases.openai.com/codex/channels/latest",
                "/tag_name",
            )
            .after("rust-v"),
            match installed.version >= HAS_AN_UPDATE_COMMAND {
                true => How::ByTheApp,
                false => How::ByHand("curl -fsSL https://chatgpt.com/codex/install.sh | sh"),
            },
        ),
        InstalledBy::Npm => (
            Feed::json(
                "https://registry.npmjs.org/@openai/codex/latest",
                "/version",
            ),
            How::ByHand("npm install -g @openai/codex@latest"),
        ),
        InstalledBy::Homebrew => (
            Feed::json("https://formulae.brew.sh/api/cask/codex.json", "/version"),
            How::ByHand("brew upgrade --cask codex"),
        ),
    };
    Some(Way { feed, how })
}

pub(crate) fn run(binary: &Path, wanted: Version) -> Result<Version> {
    run_update(codex(binary, "update"), wanted, || {
        read_version(codex(binary, "--version"))
    })
}

fn codex(binary: &Path, argument: &str) -> Command {
    let mut command = Command::new(binary);
    command.arg(argument).current_dir(env::temp_dir());
    command
}

fn origin(binary: &Path, real_path: &Path) -> Option<InstalledBy> {
    if npm_owns(real_path, NPM_PACKAGE) {
        return Some(InstalledBy::Npm);
    }
    if let Some(name) = homebrew_name(real_path) {
        let is_the_cask = name == "codex" && real_path.iter().any(|part| part == "Caskroom");
        return is_the_cask.then_some(InstalledBy::Homebrew);
    }
    let keeps_versions = real_path.to_string_lossy().contains(RELEASES_FOLDER);
    let is_one_version = binary.to_string_lossy().contains(RELEASES_FOLDER);
    (keeps_versions && !is_one_version).then_some(InstalledBy::Itself)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin_of(real_path: &str) -> Option<InstalledBy> {
        origin(Path::new("/u/.local/bin/codex"), Path::new(real_path))
    }

    #[test]
    fn the_real_path_says_how_it_was_installed() {
        let standalone =
            "/u/.codex/packages/standalone/releases/0.178.0-aarch64-apple-darwin/bin/codex";
        assert_eq!(origin_of(standalone), Some(InstalledBy::Itself));
        assert_eq!(
            origin_of("/opt/homebrew/lib/node_modules/@openai/codex/bin/codex.js"),
            Some(InstalledBy::Npm)
        );
        assert_eq!(
            origin_of("/opt/homebrew/Caskroom/codex/0.180.0/codex-aarch64-apple-darwin"),
            Some(InstalledBy::Homebrew)
        );
        assert_eq!(
            origin_of("/opt/homebrew/Cellar/codex/0.30.0/bin/codex"),
            None
        );
        assert_eq!(
            origin_of("/Applications/Codex.app/Contents/Resources/codex"),
            None
        );
        assert_eq!(origin(Path::new(standalone), Path::new(standalone)), None);
    }

    #[test]
    fn a_codex_without_an_update_command_is_updated_by_hand() {
        let how = |version| {
            let installed = Installed {
                version,
                by: InstalledBy::Itself,
                channel: Channel::Latest,
            };
            way(&installed).unwrap().how
        };
        assert_eq!(how(Version::new(0, 178, 0)), How::ByTheApp);
        assert!(matches!(how(Version::new(0, 125, 0)), How::ByHand(_)));
    }
}
