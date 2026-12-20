//! The Claude Code harness adapter.
//!
//! It drives the real `claude` CLI over its streaming JSON protocol, the
//! same one Anthropic's Agent SDK uses. [`translate`] holds the protocol;
//! `process` runs the CLI and feeds it.

mod process;
pub mod translate;

use std::env;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use polar_core::{Capabilities, Harness, HarnessId, SessionHandle, SessionOptions};

const BINARY_NAME: &str = "claude";

pub struct ClaudeHarness {
    binary: Option<PathBuf>,
}

impl ClaudeHarness {
    pub const ID: &str = "claude";

    /// A harness that runs the CLI at `binary`. With `None`, the harness
    /// exists but cannot start a session, and says why when asked to.
    pub fn new(binary: Option<PathBuf>) -> Self {
        Self { binary }
    }

    /// Uses `configured` if given, and otherwise looks for the CLI.
    pub fn discover(configured: Option<PathBuf>) -> Self {
        Self::new(configured.or_else(find_binary))
    }

    pub fn binary(&self) -> Option<&Path> {
        self.binary.as_deref()
    }
}

impl Harness for ClaudeHarness {
    fn id(&self) -> HarnessId {
        HarnessId::new(Self::ID)
    }

    fn name(&self) -> &str {
        "Claude Code"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            resume: true,
            interrupt: true,
            permission_modes: &translate::PERMISSION_MODES,
        }
    }

    fn start(&self, options: SessionOptions) -> Result<SessionHandle> {
        let Some(binary) = &self.binary else {
            bail!(
                "Claude Code was not found. Install it, or set its location in \
                 settings.json under \"harness_paths\": {{\"claude\": \"/path/to/claude\"}}."
            );
        };
        process::spawn(binary, options)
    }
}

/// Looks on the `PATH`, then in the places the CLI's installers use. An app
/// started from the Finder gets a minimal `PATH`, so the second part matters.
fn find_binary() -> Option<PathBuf> {
    let on_path = env::var_os("PATH")
        .map(|path| env::split_paths(&path).collect::<Vec<_>>())
        .unwrap_or_default();
    let home = env::var_os("HOME").map(PathBuf::from);
    let usual = [
        home.as_ref().map(|home| home.join(".local/bin")),
        home.as_ref().map(|home| home.join(".claude/local")),
        Some(PathBuf::from("/opt/homebrew/bin")),
        Some(PathBuf::from("/usr/local/bin")),
    ];
    on_path
        .into_iter()
        .chain(usual.into_iter().flatten())
        .map(|dir| dir.join(BINARY_NAME))
        .find(|candidate| candidate.is_file())
}
