use std::fmt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::files;
use crate::git;

const PATIENCE_FOR_A_VERSION: Duration = Duration::from_secs(20);
const PATIENCE_FOR_AN_UPDATE: Duration = Duration::from_secs(30 * 60);
const POLL: Duration = Duration::from_millis(20);
const MOST_OUTPUT_BYTES: u64 = 16 * 1024;
const MOST_OUTPUT_LINES: usize = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Version {
    major: u32,
    minor: u32,
    patch: u32,
}

impl Version {
    pub const fn new(major: u32, minor: u32, patch: u32) -> Self {
        Self {
            major,
            minor,
            patch,
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.').map(|part| {
            let is_number = !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
            part.parse().ok().filter(|_| is_number)
        });
        let version = Self::new(parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some(version)
    }

    pub fn printed_in(output: &str) -> Option<Self> {
        output.split_whitespace().find_map(Self::parse)
    }

    pub fn major(self) -> u32 {
        self.major
    }
}

impl TryFrom<String> for Version {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        Self::parse(&text).ok_or_else(|| format!("{text:?} is not a version"))
    }
}

impl From<Version> for String {
    fn from(version: Version) -> Self {
        version.to_string()
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstalledBy {
    Itself,
    Npm,
    Homebrew,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    #[default]
    Latest,
    Stable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Installed {
    pub version: Version,
    pub by: InstalledBy,
    pub channel: Channel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Feed {
    pub url: &'static str,
    pub pointer: Option<&'static str>,
    pub prefix: &'static str,
}

impl Feed {
    pub const fn text(url: &'static str) -> Self {
        Self {
            url,
            pointer: None,
            prefix: "",
        }
    }

    pub const fn json(url: &'static str, pointer: &'static str) -> Self {
        Self {
            url,
            pointer: Some(pointer),
            prefix: "",
        }
    }

    pub const fn after(self, prefix: &'static str) -> Self {
        Self { prefix, ..self }
    }

    pub fn version_in(&self, body: &str) -> Option<Version> {
        let read = |text: &str| Version::parse(text.trim().strip_prefix(self.prefix)?);
        match self.pointer {
            None => read(body),
            Some(pointer) => {
                let body: Value = serde_json::from_str(body).ok()?;
                read(body.pointer(pointer)?.as_str()?)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    ByTheApp,
    ByHand(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Way {
    pub feed: Feed,
    pub how: How,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Offer {
    pub installed: Version,
    pub latest: Version,
    pub how: How,
}

impl Offer {
    pub fn of(installed: &Installed, way: &Way, latest: Version) -> Option<Self> {
        (installed.version < latest).then_some(Self {
            installed: installed.version,
            latest,
            how: way.how,
        })
    }
}

pub fn npm_owns(real_path: &Path, package: &str) -> bool {
    let path = real_path.to_string_lossy();
    let Some((prefix, _)) = path.split_once(&format!("/lib/node_modules/{package}/")) else {
        return false;
    };
    let is_of_another_manager = [
        "/node_modules/",
        "/.volta/",
        "/pnpm/",
        "/nix/store/",
        "/Cellar/",
    ]
    .iter()
    .any(|sign| format!("{prefix}/").contains(sign));
    let is_a_tool_of_mise = prefix
        .split_once("/mise/installs/")
        .is_some_and(|(_, tool)| !tool.starts_with("node/"));
    !is_of_another_manager && !is_a_tool_of_mise
}

pub fn homebrew_name(real_path: &Path) -> Option<&str> {
    let mut parts = real_path.iter().map(|part| part.to_str());
    parts.find(|part| matches!(part, Some("Caskroom" | "Cellar")))?;
    parts.next()?
}

struct Finished {
    succeeded: bool,
    said: String,
}

fn finish(mut command: Command, patience: Duration) -> Result<Finished> {
    let program = command.get_program().to_string_lossy().into_owned();
    let output = tempfile::NamedTempFile::new().context("making room for the output")?;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(output.as_file().try_clone()?)
        .stderr(output.as_file().try_clone()?)
        .process_group(0)
        .spawn()
        .with_context(|| format!("starting {program}"))?;
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if started.elapsed() > patience {
            git::stop(&mut child);
            break None;
        }
        thread::sleep(POLL);
    };
    let said = files::tail(output.path(), MOST_OUTPUT_BYTES, MOST_OUTPUT_LINES)
        .map(|tail| tail.text)
        .unwrap_or_default();
    match status {
        Some(status) => Ok(Finished {
            succeeded: status.success(),
            said,
        }),
        None => bail!(
            "{program} did not finish within {} seconds.\n{said}",
            patience.as_secs()
        ),
    }
}

pub fn read_version(command: Command) -> Result<Option<Version>> {
    let finished = finish(command, PATIENCE_FOR_A_VERSION)?;
    if !finished.succeeded {
        bail!("The version could not be read.\n{}", finished.said);
    }
    Ok(Version::printed_in(&finished.said))
}

pub fn run_update(
    command: Command,
    wanted: Version,
    installed: impl Fn() -> Result<Option<Version>>,
) -> Result<Version> {
    let ran = finish(command, PATIENCE_FOR_AN_UPDATE);
    let now = installed();
    if let Ok(Some(now)) = now
        && now >= wanted
    {
        return Ok(now);
    }
    let said = ran?.said;
    match now? {
        Some(now) => bail!("The update ran, but the version is still {now}.\n{said}"),
        None => bail!("The update ran, but the version could not be read.\n{said}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    }

    #[test]
    fn a_version_is_read_from_what_each_cli_prints() {
        let read = |output| Version::printed_in(output).map(|version| version.to_string());
        assert_eq!(read("2.1.357 (Claude Code)\n").unwrap(), "2.1.357");
        assert_eq!(read("codex-cli 0.178.0\n").unwrap(), "0.178.0");
        assert_eq!(read("1.19.0\n").unwrap(), "1.19.0");
        for unknown in ["", "codex-cli 0.181.0-alpha.1", "1.2", "1.2.3.4", "+1.2.3"] {
            assert_eq!(read(unknown), None, "{unknown}");
        }
    }

    #[test]
    fn a_version_is_saved_as_people_write_it() {
        let version = Version::new(2, 1, 357);
        let saved = serde_json::to_string(&version).unwrap();
        assert_eq!(saved, r#""2.1.357""#);
        assert_eq!(serde_json::from_str::<Version>(&saved).unwrap(), version);
        assert!(serde_json::from_str::<Version>(r#""; rm -rf ~""#).is_err());
    }

    #[test]
    fn versions_are_compared_as_numbers() {
        assert!(Version::new(2, 1, 99) < Version::new(2, 1, 357));
        assert!(Version::new(0, 180, 0) < Version::new(1, 0, 0));
    }

    #[test]
    fn an_update_is_only_offered_to_an_older_version() {
        let way = Way {
            feed: Feed::text("https://example.com"),
            how: How::ByTheApp,
        };
        let offer = |version| {
            let installed = Installed {
                version,
                by: InstalledBy::Itself,
                channel: Channel::Stable,
            };
            Offer::of(&installed, &way, Version::new(2, 1, 352))
        };
        assert!(offer(Version::new(2, 1, 351)).is_some());
        assert!(offer(Version::new(2, 1, 352)).is_none());
        assert!(offer(Version::new(2, 1, 357)).is_none());
    }

    #[test]
    fn a_feed_answers_in_text_or_json() {
        let version = Some(Version::new(0, 180, 0));
        assert_eq!(Feed::text("").version_in("0.180.0\n"), version);
        let tagged = Feed::json("", "/tag_name").after("rust-v");
        assert_eq!(
            tagged.version_in(r#"{"tag_name":"rust-v0.180.0"}"#),
            version
        );
        assert_eq!(tagged.version_in(r#"{"tag_name":"0.180.0"}"#), None);
        assert_eq!(
            tagged.version_in("<html>Sign in to this network</html>"),
            None
        );
        assert_eq!(Feed::text("").version_in("<html></html>"), None);
    }

    #[test]
    fn npm_owns_only_its_own_global_packages() {
        let owns = |path: &str| npm_owns(Path::new(path), "@openai/codex");
        assert!(owns(
            "/opt/homebrew/lib/node_modules/@openai/codex/bin/codex.js"
        ));
        assert!(owns(
            "/u/.nvm/versions/node/v24/lib/node_modules/@openai/codex/bin/codex.js"
        ));
        assert!(owns(
            "/u/mise/installs/node/24/lib/node_modules/@openai/codex/bin/codex.js"
        ));
        for other in [
            "/u/mise/installs/npm-codex/1/lib/node_modules/@openai/codex/bin/codex.js",
            "/u/.volta/tools/image/packages/x/lib/node_modules/@openai/codex/bin/codex.js",
            "/u/.bun/install/global/node_modules/@openai/codex/bin/codex.js",
            "/u/project/node_modules/x/lib/node_modules/@openai/codex/bin/codex.js",
            "/opt/homebrew/lib/node_modules/@openai/codex-other/bin/codex.js",
        ] {
            assert!(!owns(other), "{other}");
        }
    }

    #[test]
    fn homebrew_is_told_by_its_folders() {
        let name = |path| homebrew_name(Path::new(path));
        let cask = "/opt/homebrew/Caskroom/claude-code@latest/2.1.357/claude";
        assert_eq!(name(cask), Some("claude-code@latest"));
        assert_eq!(
            name("/usr/local/Cellar/opencode/2.5.1/bin/opencode"),
            Some("opencode")
        );
        assert_eq!(name("/u/.local/share/claude/versions/2.1.357"), None);
    }

    #[test]
    fn an_update_counts_only_if_the_version_moved() {
        let (old, new) = (Version::new(1, 0, 0), Version::new(1, 1, 0));
        let updated = run_update(shell("exit 0"), new, || Ok(Some(new)));
        assert_eq!(updated.unwrap(), new);
        let anyway = run_update(shell("exit 1"), new, || Ok(Some(new)));
        assert_eq!(anyway.unwrap(), new);

        let script = "echo Checking; printf '\\033[31mno network\\033[0m\\n' >&2; echo Done";
        let unmoved = run_update(shell(script), new, || Ok(Some(old)));
        let problem = unmoved.unwrap_err().to_string();
        assert!(problem.contains("still 1.0.0"), "{problem}");
        assert!(problem.ends_with("Checking\nno network\nDone"), "{problem}");
    }

    #[test]
    fn a_program_that_never_ends_is_stopped() {
        let started = Instant::now();
        let problem = finish(shell("echo waiting; sleep 20"), Duration::from_millis(200));
        let problem = problem.err().unwrap().to_string();
        assert!(problem.contains("waiting"), "{problem}");
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
