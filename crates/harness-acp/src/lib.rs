mod ask;
mod opencode;
pub mod translate;

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, PoisonError};

use anyhow::{Result, bail};
use polar_core::{
    AgentCommand, Capabilities, Harness, HarnessId, Installed, Message, Model, ModelChoice,
    PermissionMode, Prompt, Response, RunSettings, Session, SessionHandle, SessionOptions,
    ToolKind, Way,
};
use polar_json_rpc::Connection;

use crate::translate::Acp;

pub struct AcpHarness {
    id: HarnessId,
    name: String,
    command: PathBuf,
    args: Vec<String>,
    takes_steers: bool,
    model_in_use: Mutex<Option<String>>,
}

impl AcpHarness {
    pub const OPENCODE: &str = "opencode";

    pub fn new(id: HarnessId, agent: AgentCommand) -> Self {
        Self {
            name: agent.name.unwrap_or_else(|| id.as_str().to_owned()),
            id,
            command: agent.command,
            args: agent.args,
            takes_steers: false,
            model_in_use: Mutex::new(None),
        }
    }

    pub fn opencode(configured: Option<PathBuf>) -> Option<Self> {
        let command = configured.or_else(find_opencode)?;
        let agent = AgentCommand {
            name: Some("OpenCode".into()),
            command,
            args: vec!["acp".into()],
        };
        Some(Self {
            takes_steers: true,
            ..Self::new(HarnessId::new(Self::OPENCODE), agent)
        })
    }

    fn is_opencode(&self) -> bool {
        self.id.as_str() == Self::OPENCODE
    }

    fn command(&self, folder: &Path) -> Command {
        let mut command = Command::new(&self.command);
        command.args(&self.args).current_dir(folder);
        command
    }
}

impl Harness for AcpHarness {
    fn id(&self) -> HarnessId {
        self.id.clone()
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            resume: true,
            interrupt: true,
            switch_model: true,
            permission_modes: &[],
            app_tools: true,
            rewind: false,
            usage: false,
            steer: self.takes_steers,
            background: false,
            plan: false,
        }
    }

    fn models(&self) -> Result<Vec<Model>> {
        let folder = ask::scratch_folder(ask::FOR_MODELS, &self.id)?;
        let models = ask::models(&self.name, self.command(&folder), &folder)?;
        let in_use = models.iter().find(|model| model.is_default);
        *self
            .model_in_use
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = in_use.map(|model| model.id.clone());
        Ok(models)
    }

    fn title_model(&self) -> Option<ModelChoice> {
        let in_use = self
            .model_in_use
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let model = in_use.clone().filter(|_| self.is_opencode())?;
        Some(ModelChoice {
            model,
            effort: None,
        })
    }

    fn complete(&self, prompt: &Prompt) -> Result<String> {
        if !self.is_opencode() {
            bail!("{} cannot answer a one-off prompt.", self.name);
        }
        let folder = ask::scratch_folder(ask::FOR_TITLES, &self.id)?;
        opencode::complete(&self.command, &folder, prompt)
    }

    fn tool_kind(&self, tool_name: &str) -> ToolKind {
        translate::tool_kind(tool_name)
    }

    fn installed(&self) -> Result<Option<Installed>> {
        match self.is_opencode() {
            true => opencode::installed(&self.command),
            false => Ok(None),
        }
    }

    fn way_to_update(&self, installed: &Installed) -> Option<Way> {
        self.is_opencode().then(|| opencode::way(installed))?
    }

    fn start(&self, options: SessionOptions) -> Result<SessionHandle> {
        let command = self.command(&options.working_dir);
        let acp = Acp::new(&self.name, options);
        let (connection, events) = Connection::start(&self.name, command, acp)?;
        Ok(SessionHandle {
            session: Box::new(AcpSession { connection }),
            events,
        })
    }
}

struct AcpSession {
    connection: Connection<Acp>,
}

impl Session for AcpSession {
    fn send(&mut self, message: &Message) -> Result<()> {
        self.connection.act(|acp| Ok(acp.send(message)))
    }

    fn steer(&mut self, id: &str, message: &Message) -> Result<()> {
        self.connection.act(|acp| acp.steer(id, message))
    }

    fn respond(&mut self, request_id: &str, response: Response) -> Result<()> {
        self.connection
            .act(|acp| acp.respond(request_id, &response))
    }

    fn interrupt(&mut self) -> Result<()> {
        self.connection.act(|acp| Ok(acp.interrupt()))
    }

    fn set_permission_mode(&mut self, _mode: PermissionMode) -> Result<()> {
        bail!("This agent decides for itself what needs permission.")
    }

    fn switch_model(&mut self, settings: &RunSettings) -> Result<()> {
        self.connection.act(|acp| Ok(acp.switch_model(settings)))
    }
}

fn find_opencode() -> Option<PathBuf> {
    let on_path = env::var_os("PATH")
        .map(|path| env::split_paths(&path).collect::<Vec<_>>())
        .unwrap_or_default();
    let home = env::var_os("HOME").map(PathBuf::from);
    let usual = [
        home.as_ref().map(|home| home.join(".opencode/bin")),
        Some(PathBuf::from("/opt/homebrew/bin")),
        Some(PathBuf::from("/usr/local/bin")),
    ];
    on_path
        .into_iter()
        .chain(usual.into_iter().flatten())
        .map(|dir| dir.join("opencode"))
        .find(|candidate| candidate.is_file())
}
