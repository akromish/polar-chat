mod process;
pub mod translate;
mod update;

use std::env;
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use polar_core::{
    Capabilities, Harness, HarnessId, Installed, Model, ModelChoice, Prompt, SessionHandle,
    SessionOptions, ToolKind, UsageLimit, Version, Way,
};

const BINARY_NAME: &str = "claude";

pub struct ClaudeHarness {
    binary: Option<PathBuf>,
}

impl ClaudeHarness {
    pub const ID: &str = "claude";

    pub fn new(binary: Option<PathBuf>) -> Self {
        Self { binary }
    }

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
            switch_model: true,
            permission_modes: &translate::PERMISSION_MODES,
            app_tools: true,
            rewind: true,
            usage: true,
            steer: true,
            background: true,
            plan: true,
        }
    }

    fn tool_kind(&self, tool_name: &str) -> ToolKind {
        translate::tool_kind(tool_name)
    }

    fn full_access_still_asks(&self) -> Option<&str> {
        Some(translate::FULL_ACCESS_STILL_ASKS)
    }

    fn title_model(&self) -> Option<ModelChoice> {
        Some(translate::title_model())
    }

    fn complete(&self, prompt: &Prompt) -> Result<String> {
        match &self.binary {
            Some(binary) => process::complete(binary, prompt),
            None => bail!("Claude Code was not found."),
        }
    }

    fn models(&self) -> Result<Vec<Model>> {
        match &self.binary {
            Some(binary) => process::list_models(binary),
            None => Ok(Vec::new()),
        }
    }

    fn usage(&self) -> Result<Vec<UsageLimit>> {
        match &self.binary {
            Some(binary) => process::read_usage(binary),
            None => bail!("Claude Code was not found."),
        }
    }

    fn installed(&self) -> Result<Option<Installed>> {
        self.binary.as_deref().map_or(Ok(None), update::installed)
    }

    fn way_to_update(&self, installed: &Installed) -> Option<Way> {
        update::way(installed)
    }

    fn update(&self, wanted: Version) -> Result<Version> {
        match &self.binary {
            Some(binary) => update::run(binary, wanted),
            None => bail!("Claude Code was not found."),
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
