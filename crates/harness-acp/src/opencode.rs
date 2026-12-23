use std::path::Path;
use std::process::Command;
use std::{env, fs};

use anyhow::Result;
use polar_core::update::{homebrew_name, npm_owns, read_version};
use polar_core::{Channel, Feed, How, Installed, InstalledBy, Way};

const NPM_PACKAGES: [&str; 2] = ["opencode-ai", "@opencode/cli"];

pub(crate) fn installed(binary: &Path) -> Result<Option<Installed>> {
    let Some(by) = origin(&fs::canonicalize(binary)?) else {
        return Ok(None);
    };
    let mut command = Command::new(binary);
    command.arg("--version").current_dir(env::temp_dir());
    Ok(read_version(command)?.map(|version| Installed {
        version,
        by,
        channel: Channel::Latest,
    }))
}

pub(crate) fn way(installed: &Installed) -> Option<Way> {
    let first = Feed::json("https://registry.npmjs.org/opencode-ai/latest", "/version");
    let second = Feed::json(
        "https://registry.npmjs.org/@opencode/cli/latest",
        "/version",
    );
    let formula = Feed::json(
        "https://formulae.brew.sh/api/formula/opencode.json",
        "/versions/stable",
    );
    let (feed, command) = match (installed.version.major(), installed.by) {
        (1, InstalledBy::Itself) => (first, "opencode upgrade"),
        (1, InstalledBy::Npm) => (first, "npm install -g opencode-ai@latest"),
        (2, InstalledBy::Itself) => (second, "opencode upgrade"),
        (2, InstalledBy::Npm) => (second, "npm install -g @opencode/cli@latest"),
        (2, InstalledBy::Homebrew) => (formula, "brew upgrade opencode"),
        _ => return None,
    };
    Some(Way {
        feed,
        how: How::ByHand(command),
    })
}

fn origin(real_path: &Path) -> Option<InstalledBy> {
    if NPM_PACKAGES
        .iter()
        .any(|package| npm_owns(real_path, package))
    {
        return Some(InstalledBy::Npm);
    }
    if let Some(name) = homebrew_name(real_path) {
        return (name == "opencode").then_some(InstalledBy::Homebrew);
    }
    real_path
        .ends_with(".opencode/bin/opencode")
        .then_some(InstalledBy::Itself)
}

#[cfg(test)]
mod tests {
    use polar_core::Version;

    use super::*;

    #[test]
    fn the_real_path_says_how_it_was_installed() {
        let origin = |path| origin(Path::new(path));
        assert_eq!(
            origin("/u/.opencode/bin/opencode"),
            Some(InstalledBy::Itself)
        );
        assert_eq!(
            origin("/opt/homebrew/lib/node_modules/opencode-ai/bin/opencode"),
            Some(InstalledBy::Npm)
        );
        assert_eq!(
            origin("/opt/homebrew/Cellar/opencode/2.5.1/bin/opencode"),
            Some(InstalledBy::Homebrew)
        );
        assert_eq!(origin("/u/bin/opencode"), None);
    }

    #[test]
    fn it_stays_on_its_major_version() {
        let feed = |major| {
            let installed = Installed {
                version: Version::new(major, 0, 0),
                by: InstalledBy::Npm,
                channel: Channel::Latest,
            };
            way(&installed).map(|way| way.feed.url)
        };
        assert!(feed(1).unwrap().contains("opencode-ai"));
        assert!(feed(2).unwrap().contains("@opencode/cli"));
        assert_eq!(feed(3), None);
    }
}
