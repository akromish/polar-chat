//! The interface every harness adapter implements.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use async_channel::Receiver;
use serde::{Deserialize, Serialize};

use crate::event::HarnessEvent;

/// Names a harness, e.g. `"claude"` or `"codex"`. A string, so that adding a
/// harness never requires changing this crate.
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

#[derive(Debug, Clone)]
pub struct SessionOptions {
    /// The folder the agent works in.
    pub working_dir: PathBuf,
    pub model: Option<String>,
    /// A session id from an earlier `SessionStarted`, to continue that session.
    pub resume_session_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Deny,
}

/// A kind of agent the app can talk to. Starts sessions.
pub trait Harness: Send + Sync {
    fn id(&self) -> HarnessId;

    /// The name shown in the UI.
    fn name(&self) -> &str;

    fn start(&self, options: SessionOptions) -> Result<SessionHandle>;
}

/// The command side of one running session.
pub trait Session: Send {
    /// Starts a turn with the user's message.
    fn send(&mut self, text: &str) -> Result<()>;

    /// Answers a `PermissionRequested` event.
    fn respond(&mut self, request_id: &str, decision: Decision) -> Result<()>;

    /// Stops the turn in progress, if any.
    fn interrupt(&mut self) -> Result<()>;
}

/// A running session: commands go in through `session`, events come out of
/// `events`. The channel closes when the session ends.
pub struct SessionHandle {
    pub session: Box<dyn Session>,
    pub events: Receiver<HarnessEvent>,
}

/// The harnesses this build of the app knows about.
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
}
