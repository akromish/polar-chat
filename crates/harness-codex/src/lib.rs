mod ask;
pub mod translate;
mod update;

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Result, bail};
use polar_core::{
    Capabilities, Harness, HarnessId, Installed, Message, Model, ModelChoice, PermissionMode,
    Prompt, Response, RunSettings, Session, SessionHandle, SessionOptions, ToolKind, Version, Way,
};
use polar_json_rpc::Connection;

use crate::translate::Codex;

const NAME: &str = "Codex";
const BINARY_NAME: &str = "codex";

pub struct CodexHarness {
    binary: Option<PathBuf>,
}

impl CodexHarness {
    pub const ID: &str = "codex";

    pub fn new(binary: Option<PathBuf>) -> Self {
        Self { binary }
    }

    pub fn discover(configured: Option<PathBuf>) -> Self {
        Self::new(configured.or_else(find_binary))
    }

    pub fn is_installed(&self) -> bool {
        self.binary.is_some()
    }

    fn binary(&self) -> Result<&Path> {
        match &self.binary {
            Some(binary) => Ok(binary),
            None => bail!(
                "Codex was not found. Install it, or set its location in \
                 settings.json under \"harness_paths\": {{\"codex\": \"/path/to/codex\"}}."
            ),
        }
    }
}

impl Harness for CodexHarness {
    fn id(&self) -> HarnessId {
        HarnessId::new(Self::ID)
    }

    fn name(&self) -> &str {
        NAME
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            resume: true,
            interrupt: true,
            switch_model: true,
            permission_modes: &translate::PERMISSION_MODES,
            app_tools: true,
            rewind: false,
            usage: false,
            steer: true,
            background: false,
            plan: false,
        }
    }

    fn models(&self) -> Result<Vec<Model>> {
        match &self.binary {
            Some(binary) => ask::models(app_server(binary)),
            None => Ok(Vec::new()),
        }
    }

    fn tool_kind(&self, tool_name: &str) -> ToolKind {
        translate::tool_kind(tool_name)
    }

    fn title_model(&self) -> Option<ModelChoice> {
        Some(translate::title_model())
    }

    fn complete(&self, prompt: &Prompt) -> Result<String> {
        let mut command = app_server(self.binary()?);
        command.args(ask::COMPLETE_ARGS);
        ask::complete(command, prompt)
    }

    fn installed(&self) -> Result<Option<Installed>> {
        self.binary.as_deref().map_or(Ok(None), update::installed)
    }

    fn way_to_update(&self, installed: &Installed) -> Option<Way> {
        update::way(installed)
    }

    fn update(&self, wanted: Version) -> Result<Version> {
        update::run(self.binary()?, wanted)
    }

    fn start(&self, options: SessionOptions) -> Result<SessionHandle> {
        let mut command = app_server(self.binary()?);
        command.current_dir(&options.working_dir);
        let (connection, events) = Connection::start(NAME, command, Codex::new(options))?;
        Ok(SessionHandle {
            session: Box::new(CodexSession { connection }),
            events,
        })
    }
}

struct CodexSession {
    connection: Connection<Codex>,
}

impl Session for CodexSession {
    fn send(&mut self, message: &Message) -> Result<()> {
        self.connection.act(|codex| Ok(codex.send(message)))
    }

    fn steer(&mut self, id: &str, message: &Message) -> Result<()> {
        self.connection.act(|codex| codex.steer(id, message))
    }

    fn respond(&mut self, request_id: &str, response: Response) -> Result<()> {
        self.connection
            .act(|codex| codex.respond(request_id, &response))
    }

    fn interrupt(&mut self) -> Result<()> {
        self.connection.act(|codex| Ok(codex.interrupt()))
    }

    fn set_permission_mode(&mut self, mode: PermissionMode) -> Result<()> {
        self.connection.act(|codex| codex.set_permission_mode(mode))
    }

    fn switch_model(&mut self, settings: &RunSettings) -> Result<()> {
        self.connection
            .act(|codex| Ok(codex.switch_model(settings)))
    }
}

fn app_server(binary: &Path) -> Command {
    let mut command = Command::new(binary);
    command.arg("app-server").current_dir(env::temp_dir());
    command
}

fn find_binary() -> Option<PathBuf> {
    let on_path = env::var_os("PATH")
        .map(|path| env::split_paths(&path).collect::<Vec<_>>())
        .unwrap_or_default();
    let home = env::var_os("HOME").map(PathBuf::from);
    let usual = [
        home.as_ref().map(|home| home.join(".local/bin")),
        Some(PathBuf::from("/opt/homebrew/bin")),
        Some(PathBuf::from("/usr/local/bin")),
        Some(PathBuf::from(
            "/Applications/ChatGPT.app/Contents/Resources",
        )),
        Some(PathBuf::from("/Applications/Codex.app/Contents/Resources")),
    ];
    on_path
        .into_iter()
        .chain(usual.into_iter().flatten())
        .map(|dir| dir.join(BINARY_NAME))
        .find(|candidate| candidate.is_file())
}
