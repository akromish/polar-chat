use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Result, bail};
use polar_core::{
    AgentCommand, Capabilities, Harness, HarnessId, HarnessRegistry, Installed, Model,
    PermissionMode, SessionHandle, SessionOptions, Settings, ToolKind, UsageLimit, Version, Way,
};
use polar_harness_acp::AcpHarness;
use polar_harness_claude::ClaudeHarness;
use polar_harness_codex::CodexHarness;
use polar_harness_replay::ReplayHarness;
use serde::{Deserialize, Serialize};

use crate::link::Link;
use crate::wire::Ask;

const REPLAY_DELAY: Duration = Duration::from_millis(45);

pub fn installed_harnesses(settings: &Settings) -> HarnessRegistry {
    let mut harnesses = HarnessRegistry::default();
    let path_of = |id: &str| settings.harness_paths.get(&HarnessId::new(id)).cloned();
    harnesses.register(Arc::new(ClaudeHarness::discover(path_of(
        ClaudeHarness::ID,
    ))));
    let codex = CodexHarness::discover(path_of(CodexHarness::ID));
    if codex.is_installed() {
        harnesses.register(Arc::new(codex));
    }
    if let Some(opencode) = AcpHarness::opencode(path_of(AcpHarness::OPENCODE)) {
        harnesses.register(Arc::new(opencode));
    }
    for (id, agent) in &settings.acp_agents {
        if harnesses.get(id).is_none() {
            harnesses.register(Arc::new(AcpHarness::new(id.clone(), agent.clone())));
        }
    }
    if cfg!(debug_assertions) {
        harnesses.register(Arc::new(ReplayHarness::demo(REPLAY_DELAY)));
    }
    harnesses
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessInfo {
    pub id: HarnessId,
    pub name: String,
    pub permission_modes: Vec<PermissionMode>,
    #[serde(default)]
    pub resume: bool,
    #[serde(default)]
    pub interrupt: bool,
    #[serde(default)]
    pub switch_model: bool,
    #[serde(default)]
    pub app_tools: bool,
    #[serde(default)]
    pub rewind: bool,
    #[serde(default)]
    pub usage: bool,
    #[serde(default)]
    pub steer: bool,
    #[serde(default)]
    pub background: bool,
    #[serde(default)]
    pub plan: bool,
}

impl HarnessInfo {
    pub fn of(harness: &dyn Harness) -> Self {
        let Capabilities {
            resume,
            interrupt,
            switch_model,
            permission_modes,
            app_tools,
            rewind,
            usage,
            steer,
            background,
            plan,
        } = harness.capabilities();
        Self {
            id: harness.id(),
            name: harness.name().to_owned(),
            permission_modes: permission_modes.to_vec(),
            resume,
            interrupt,
            switch_model,
            app_tools,
            rewind,
            usage,
            steer,
            background,
            plan,
        }
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            resume: self.resume,
            interrupt: self.interrupt,
            switch_model: self.switch_model,
            permission_modes: lasting(&self.permission_modes),
            app_tools: self.app_tools,
            rewind: self.rewind,
            usage: self.usage,
            steer: self.steer,
            background: self.background,
            plan: self.plan,
        }
    }
}

fn lasting(modes: &[PermissionMode]) -> &'static [PermissionMode] {
    static SEEN: Mutex<Vec<&'static [PermissionMode]>> = Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    match seen.iter().find(|known| **known == modes) {
        Some(known) => known,
        None => {
            let kept: &'static [PermissionMode] = Box::leak(modes.into());
            seen.push(kept);
            kept
        }
    }
}

fn adapter(id: &HarnessId) -> Box<dyn Harness> {
    match id.as_str() {
        ClaudeHarness::ID => Box::new(ClaudeHarness::new(None)),
        CodexHarness::ID => Box::new(CodexHarness::new(None)),
        ReplayHarness::ID => Box::new(ReplayHarness::demo(REPLAY_DELAY)),
        _ => Box::new(AcpHarness::new(
            id.clone(),
            AgentCommand {
                name: None,
                command: id.as_str().into(),
                args: Vec::new(),
            },
        )),
    }
}

pub fn remote_harnesses(infos: &[HarnessInfo], machine: &str, link: &Link) -> HarnessRegistry {
    let mut harnesses = HarnessRegistry::default();
    for info in infos {
        harnesses.register(Arc::new(RemoteHarness {
            capabilities: info.capabilities(),
            info: info.clone(),
            adapter: adapter(&info.id),
            machine: machine.to_owned(),
            link: link.clone(),
        }));
    }
    harnesses
}

struct RemoteHarness {
    info: HarnessInfo,
    capabilities: Capabilities,
    adapter: Box<dyn Harness>,
    machine: String,
    link: Link,
}

impl Harness for RemoteHarness {
    fn id(&self) -> HarnessId {
        self.info.id.clone()
    }

    fn name(&self) -> &str {
        &self.info.name
    }

    fn capabilities(&self) -> Capabilities {
        self.capabilities
    }

    fn models(&self) -> Result<Vec<Model>> {
        self.link.ask(Ask::Models(self.id())).wait()
    }

    fn usage(&self) -> Result<Vec<UsageLimit>> {
        self.link.ask(Ask::Usage(self.id())).wait()
    }

    fn installed(&self) -> Result<Option<Installed>> {
        self.link.ask(Ask::Installed(self.id())).wait()
    }

    fn way_to_update(&self, installed: &Installed) -> Option<Way> {
        self.adapter.way_to_update(installed)
    }

    fn update(&self, wanted: Version) -> Result<Version> {
        let harness = self.id();
        self.link.ask(Ask::Update { harness, wanted }).wait()
    }

    fn tool_kind(&self, tool_name: &str) -> ToolKind {
        self.adapter.tool_kind(tool_name)
    }

    fn full_access_still_asks(&self) -> Option<&str> {
        self.adapter.full_access_still_asks()
    }

    fn start(&self, _options: SessionOptions) -> Result<SessionHandle> {
        bail!(
            "{} runs on {}, not on this machine.",
            self.info.name,
            self.machine
        )
    }
}
