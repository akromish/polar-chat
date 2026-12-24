use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Result, bail};
use async_channel::Receiver;
use serde::{Deserialize, Serialize};

use crate::event::{HarnessEvent, PermissionMode, Response, SessionRef, ToolKind};
use crate::message::Message;
use crate::model::{Effort, Model, ModelChoice, Prompt, RunSettings};
use crate::update::{Installed, Version, Way};
use crate::usage::UsageLimit;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct HarnessId(String);

impl HarnessId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for HarnessId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub resume: bool,
    pub interrupt: bool,
    pub switch_model: bool,
    pub permission_modes: &'static [PermissionMode],
    pub app_tools: bool,
    pub rewind: bool,
    pub usage: bool,
    pub steer: bool,
    pub background: bool,
    pub plan: bool,
}

pub const APP_TOOL_SERVER: &str = "polar";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolServer {
    pub name: String,
    pub command: PathBuf,
    pub args: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct SessionOptions {
    pub working_dir: PathBuf,
    pub model: Option<String>,
    pub effort: Option<Effort>,
    pub toggles: Vec<String>,
    pub resume: Option<SessionRef>,
    pub rewind: bool,
    pub permission_mode: PermissionMode,
    pub tools: Option<ToolServer>,
}

pub trait Harness: Send + Sync {
    fn id(&self) -> HarnessId;

    fn name(&self) -> &str;

    fn capabilities(&self) -> Capabilities;

    fn models(&self) -> Result<Vec<Model>> {
        Ok(Vec::new())
    }

    fn tool_kind(&self, _tool_name: &str) -> ToolKind {
        ToolKind::Other
    }

    fn title_model(&self) -> Option<ModelChoice> {
        None
    }

    fn full_access_still_asks(&self) -> Option<&str> {
        None
    }

    fn complete(&self, _prompt: &Prompt) -> Result<String> {
        bail!("{} cannot answer a one-off prompt.", self.name())
    }

    fn usage(&self) -> Result<Vec<UsageLimit>> {
        bail!("{} does not report usage.", self.name())
    }

    fn installed(&self) -> Result<Option<Installed>> {
        Ok(None)
    }

    fn way_to_update(&self, _installed: &Installed) -> Option<Way> {
        None
    }

    fn update(&self, _wanted: Version) -> Result<Version> {
        bail!("{} cannot be updated from here.", self.name())
    }

    fn start(&self, options: SessionOptions) -> Result<SessionHandle>;
}

pub trait Session: Send {
    fn send(&mut self, message: &Message) -> Result<()>;

    fn steer(&mut self, _id: &str, _message: &Message) -> Result<()> {
        bail!("This harness cannot take a message during a turn.")
    }

    fn stop_background(&mut self, _id: &str) -> Result<()> {
        bail!("This harness cannot stop background work.")
    }

    fn respond(&mut self, request_id: &str, response: Response) -> Result<()>;

    fn interrupt(&mut self) -> Result<()>;

    fn set_permission_mode(&mut self, mode: PermissionMode) -> Result<()>;

    fn switch_model(&mut self, _settings: &RunSettings) -> Result<()> {
        bail!("This harness cannot change model during a chat.")
    }
}

pub struct SessionHandle {
    pub session: Box<dyn Session>,
    pub events: Receiver<HarnessEvent>,
}

#[derive(Default, Clone)]
pub struct HarnessRegistry {
    harnesses: BTreeMap<HarnessId, Arc<dyn Harness>>,
}

impl HarnessRegistry {
    pub fn register(&mut self, harness: Arc<dyn Harness>) {
        self.harnesses.insert(harness.id(), harness);
    }

    pub fn get(&self, id: &HarnessId) -> Option<Arc<dyn Harness>> {
        self.harnesses.get(id).cloned()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Arc<dyn Harness>> {
        self.harnesses.values()
    }

    pub fn len(&self) -> usize {
        self.harnesses.len()
    }

    pub fn is_empty(&self) -> bool {
        self.harnesses.is_empty()
    }
}
