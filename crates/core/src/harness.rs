//! The interface every harness adapter implements.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use async_channel::Receiver;
use serde::{Deserialize, Serialize};

use crate::event::{HarnessEvent, PermissionMode, Response, SessionRef};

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

/// What a harness can do. The app decides what to offer from these, never
/// from the harness's name. Declare only what the harness really supports.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Capabilities {
    /// A session can be continued later from a [`SessionRef`].
    pub resume: bool,
    /// A turn in progress can be stopped.
    pub interrupt: bool,
    /// The permission modes the harness really enforces. Empty means it has
    /// no notion of them, and the app offers no choice.
    pub permission_modes: &'static [PermissionMode],
}

#[derive(Debug, Clone)]
pub struct SessionOptions {
    /// The folder the agent works in.
    pub working_dir: PathBuf,
    pub model: Option<String>,
    /// A reference from an earlier `SessionUpdated`, to continue that session.
    /// Only set for harnesses that declare `resume`.
    pub resume: Option<SessionRef>,
    /// One of the modes the harness declares, or the default if it declares
    /// none.
    pub permission_mode: PermissionMode,
}

/// A kind of agent the app can talk to. Starts sessions.
pub trait Harness: Send + Sync {
    fn id(&self) -> HarnessId;

    /// The name shown in the UI.
    fn name(&self) -> &str;

    fn capabilities(&self) -> Capabilities;

    fn start(&self, options: SessionOptions) -> Result<SessionHandle>;
}

/// The command side of one running session.
pub trait Session: Send {
    /// Starts a turn with the user's message.
    fn send(&mut self, text: &str) -> Result<()>;

    /// Answers a `RequestOpened` event.
    fn respond(&mut self, request_id: &str, response: Response) -> Result<()>;

    /// Stops the turn in progress, if any. The turn still ends with a
    /// `TurnEnded` event.
    fn interrupt(&mut self) -> Result<()>;

    /// Changes the permission mode of the running session. Fails if the
    /// harness cannot make this change without restarting.
    fn set_permission_mode(&mut self, mode: PermissionMode) -> Result<()>;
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

    pub fn len(&self) -> usize {
        self.harnesses.len()
    }

    pub fn is_empty(&self) -> bool {
        self.harnesses.is_empty()
    }
}
