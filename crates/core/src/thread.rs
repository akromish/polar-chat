//! A thread is one conversation with one harness.

use std::fmt;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::event::{PermissionMode, SessionRef};
use crate::harness::HarnessId;

/// The title a thread has until its first message names it.
pub const DEFAULT_TITLE: &str = "New chat";

/// The newest `meta.json` layout this build reads and the one it writes.
pub const META_VERSION: u32 = 1;

const MAX_TITLE_CHARS: usize = 60;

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
    /// Files written before versions existed have none and are version 1.
    #[serde(default = "first_meta_version")]
    pub version: u32,
    pub id: ThreadId,
    pub title: String,
    /// Fixed for the life of the thread: a session cannot move between harnesses.
    pub harness: HarnessId,
    pub model: Option<String>,
    pub working_dir: PathBuf,
    /// The harness's reference for its session, once it has reported one.
    #[serde(default)]
    pub session: Option<SessionRef>,
    /// How much the agent may do without asking in this thread.
    #[serde(default)]
    pub permission_mode: PermissionMode,
    /// Milliseconds since the Unix epoch.
    pub created_at: u64,
    pub updated_at: u64,
}

fn first_meta_version() -> u32 {
    1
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
            version: META_VERSION,
            id,
            title: title.into(),
            harness,
            model: None,
            working_dir,
            session: None,
            permission_mode: PermissionMode::default(),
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

/// A title from a thread's first message: its first line, cut to a
/// reasonable length.
pub fn title_from(text: &str) -> String {
    let first_line = text.lines().next().unwrap_or_default().trim();
    if first_line.is_empty() {
        return DEFAULT_TITLE.to_owned();
    }
    let mut title: String = first_line.chars().take(MAX_TITLE_CHARS).collect();
    if first_line.chars().count() > MAX_TITLE_CHARS {
        title.push('…');
    }
    title
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_is_the_first_line() {
        assert_eq!(title_from("  Fix the build\nand more"), "Fix the build");
    }

    #[test]
    fn long_titles_are_cut_with_an_ellipsis() {
        let title = title_from(&"é".repeat(MAX_TITLE_CHARS + 5));
        assert_eq!(title.chars().count(), MAX_TITLE_CHARS + 1);
        assert!(title.ends_with('…'));
    }

    #[test]
    fn exactly_max_length_is_not_cut() {
        let text = "a".repeat(MAX_TITLE_CHARS);
        assert_eq!(title_from(&text), text);
    }

    #[test]
    fn blank_message_keeps_the_default_title() {
        assert_eq!(title_from("  \n"), DEFAULT_TITLE);
    }

    #[test]
    fn meta_written_before_versions_and_session_refs_still_loads() {
        let old = r#"{
            "id": "0193-old",
            "title": "Show me the demo",
            "harness": "replay",
            "model": null,
            "working_dir": "/tmp/x",
            "harness_session_id": "replay-session",
            "created_at": 1,
            "updated_at": 2
        }"#;
        let meta: ThreadMeta = serde_json::from_str(old).unwrap();
        assert_eq!(meta.version, 1);
        assert_eq!(meta.session, None);
        assert_eq!(meta.permission_mode, PermissionMode::Ask);
        assert_eq!(meta.title, "Show me the demo");
    }
}
