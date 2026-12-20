//! A thread is one conversation with one harness.

use std::fmt;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::harness::HarnessId;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ThreadId(String);

impl ThreadId {
    /// A new id that sorts by creation time.
    pub fn generate() -> Self {
        Self(uuid::Uuid::now_v7().to_string())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ThreadId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Everything about a thread except its transcript. Stored as `meta.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThreadMeta {
    pub id: ThreadId,
    pub title: String,
    /// Fixed for the life of the thread: a session cannot move between harnesses.
    pub harness: HarnessId,
    pub model: Option<String>,
    pub working_dir: PathBuf,
    /// The harness's own session id, once it has reported one.
    pub harness_session_id: Option<String>,
    /// Milliseconds since the Unix epoch.
    pub created_at: u64,
    pub updated_at: u64,
}

impl ThreadMeta {
    pub fn new(
        id: ThreadId,
        title: impl Into<String>,
        harness: HarnessId,
        working_dir: PathBuf,
    ) -> Self {
        let now = now_millis();
        Self {
            id,
            title: title.into(),
            harness,
            model: None,
            working_dir,
            harness_session_id: None,
            created_at: now,
            updated_at: now,
        }
    }

    pub fn touch(&mut self) {
        self.updated_at = now_millis();
    }
}

pub fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}
