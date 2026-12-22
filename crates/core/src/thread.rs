use std::fmt;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::event::{PermissionMode, SessionRef, TurnOutcome};
use crate::follow_up::Queued;
use crate::harness::HarnessId;
use crate::model::Effort;
use crate::worktree::Worktree;

pub const DEFAULT_TITLE: &str = "New chat";

pub const META_VERSION: u32 = 1;

const MAX_TITLE_CHARS: usize = 60;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ThreadId(String);

impl ThreadId {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unseen {
    Reply,
    Failure,
}

impl Unseen {
    pub fn after(outcome: &TurnOutcome) -> Option<Self> {
        match outcome {
            TurnOutcome::Completed => Some(Self::Reply),
            TurnOutcome::Failed { .. } => Some(Self::Failure),
            TurnOutcome::Interrupted => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThreadMeta {
    #[serde(default = "first_meta_version")]
    pub version: u32,
    pub id: ThreadId,
    pub title: String,
    pub harness: HarnessId,
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<Effort>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub toggles: Vec<String>,
    pub working_dir: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<Worktree>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wants_worktree: bool,
    #[serde(default)]
    pub session: Option<SessionRef>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rewound: bool,
    #[serde(default)]
    pub permission_mode: PermissionMode,
    pub created_at: u64,
    pub updated_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_changed_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unseen: Option<Unseen>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queue: Vec<Queued>,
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
            effort: None,
            toggles: Vec::new(),
            working_dir,
            repo: None,
            worktree: None,
            wants_worktree: false,
            session: None,
            rewound: false,
            permission_mode: PermissionMode::default(),
            created_at: now,
            updated_at: now,
            status_changed_at: None,
            completed_at: None,
            unseen: None,
            queue: Vec::new(),
        }
    }

    pub fn work_in(&mut self, worktree: Worktree, working_dir: PathBuf) {
        self.worktree = Some(worktree);
        self.wants_worktree = false;
        self.working_dir = working_dir;
    }

    pub fn touch(&mut self) {
        self.updated_at = now_millis();
    }

    pub fn status_changed(&mut self) {
        self.status_changed_at = Some(now_millis());
    }

    pub fn in_status_since(&self) -> u64 {
        self.completed_at
            .or(self.status_changed_at)
            .unwrap_or(self.updated_at)
    }

    pub fn is_completed(&self) -> bool {
        self.completed_at.is_some()
    }

    pub fn set_completed(&mut self, completed: bool) -> bool {
        if completed == self.is_completed() {
            return false;
        }
        self.status_changed();
        self.completed_at = self.status_changed_at.filter(|_| completed);
        self.unseen = None;
        true
    }
}

pub fn split_completed(threads: &[ThreadMeta]) -> (Vec<&ThreadMeta>, Vec<&ThreadMeta>) {
    let mut latest_first: Vec<&ThreadMeta> = threads.iter().collect();
    latest_first.sort_by_key(|meta| std::cmp::Reverse(meta.in_status_since()));
    let (completed, open) = latest_first
        .into_iter()
        .partition(|meta| meta.is_completed());
    (open, completed)
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sections<'a> {
    pub ready: Vec<&'a ThreadMeta>,
    pub running: Vec<&'a ThreadMeta>,
    pub completed: Vec<&'a ThreadMeta>,
}

impl<'a> Sections<'a> {
    pub fn of(threads: &'a [ThreadMeta], is_working: impl Fn(&ThreadId) -> bool) -> Self {
        let (open, completed) = split_completed(threads);
        let (running, ready) = open.into_iter().partition(|meta| is_working(&meta.id));
        Self {
            ready,
            running,
            completed,
        }
    }
}

const MINUTE_MILLIS: u64 = 60_000;

pub fn age_label(then_millis: u64, now_millis: u64) -> String {
    let minutes = now_millis.saturating_sub(then_millis) / MINUTE_MILLIS;
    match minutes {
        0 => "now".to_owned(),
        1..60 => format!("{minutes}m"),
        60..1440 => format!("{}h", minutes / 60),
        _ => format!("{}d", minutes / 1440),
    }
}

pub fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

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
    fn age_is_counted_in_minutes_then_hours_then_days() {
        let minute = 60_000;
        let age = |elapsed: u64| age_label(1_000_000, 1_000_000 + elapsed);
        assert_eq!(age(0), "now");
        assert_eq!(age(minute - 1), "now");
        assert_eq!(age(minute), "1m");
        assert_eq!(age(59 * minute), "59m");
        assert_eq!(age(60 * minute), "1h");
        assert_eq!(age(23 * 60 * minute + 59 * minute), "23h");
        assert_eq!(age(24 * 60 * minute), "1d");
        assert_eq!(age(40 * 24 * 60 * minute), "40d");
    }

    #[test]
    fn a_time_ahead_of_the_clock_reads_as_now() {
        assert_eq!(age_label(2_000_000, 1_000_000), "now");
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
        assert_eq!((&meta.repo, &meta.worktree), (&None, &None));
        assert!(!meta.rewound);
        assert_eq!(meta.permission_mode, PermissionMode::Ask);
        assert_eq!(meta.title, "Show me the demo");
        assert!(!meta.is_completed());
        assert_eq!(meta.unseen, None);
        assert_eq!(meta.in_status_since(), 2);
        assert!(meta.queue.is_empty());
        assert!(serde_json::to_value(&meta).unwrap().get("queue").is_none());
    }

    #[test]
    fn an_open_chat_does_not_write_a_completion() {
        let meta = ThreadMeta::new(
            ThreadId::generate(),
            "Open",
            HarnessId::new("replay"),
            "/tmp/x".into(),
        );
        let json = serde_json::to_value(&meta).unwrap();
        assert!(json.get("completed_at").is_none());
    }

    #[test]
    fn completed_chats_come_apart_newest_completion_first() {
        let meta = |title: &str, updated_at: u64, completed_at: Option<u64>| ThreadMeta {
            updated_at,
            completed_at,
            ..ThreadMeta::new(
                ThreadId::generate(),
                title,
                HarnessId::new("replay"),
                "/tmp/x".into(),
            )
        };
        let threads = [
            meta("open newest", 9, None),
            meta("done first", 8, Some(1)),
            meta("open older", 7, None),
            meta("done last", 6, Some(5)),
        ];
        let titles = |list: Vec<&ThreadMeta>| -> Vec<String> {
            list.into_iter().map(|meta| meta.title.clone()).collect()
        };
        let (open, completed) = split_completed(&threads);
        assert_eq!(titles(open), ["open newest", "open older"]);
        assert_eq!(titles(completed), ["done last", "done first"]);
    }

    #[test]
    fn each_section_puts_the_latest_status_change_first() {
        let meta = |title: &str, updated_at: u64, status_changed_at: Option<u64>| ThreadMeta {
            updated_at,
            status_changed_at,
            ..ThreadMeta::new(
                ThreadId::generate(),
                title,
                HarnessId::new("replay"),
                "/tmp/x".into(),
            )
        };
        let mut threads = [
            meta("ready, from before status times", 5, None),
            meta("running longest", 9, Some(2)),
            meta("ready last", 1, Some(8)),
            meta("running last", 1, Some(4)),
            meta("completed while working", 1, Some(9)),
        ];
        threads[4].completed_at = Some(3);
        let working = [&threads[1].id, &threads[3].id, &threads[4].id];
        let sections = Sections::of(&threads, |id| working.contains(&id));
        assert_eq!(
            sections,
            Sections {
                ready: vec![&threads[2], &threads[0]],
                running: vec![&threads[3], &threads[1]],
                completed: vec![&threads[4]],
            }
        );
    }

    #[test]
    fn completing_twice_changes_nothing_the_second_time() {
        let mut meta = ThreadMeta::new(
            ThreadId::generate(),
            "Chat",
            HarnessId::new("replay"),
            "/tmp/x".into(),
        );
        assert!(meta.set_completed(true));
        let completed_at = meta.completed_at;
        assert!(!meta.set_completed(true));
        assert_eq!(meta.completed_at, completed_at);
        meta.updated_at = 1;
        assert!(meta.set_completed(false));
        assert_eq!(meta.completed_at, None);
        assert!(
            meta.in_status_since() >= completed_at.unwrap(),
            "reopening is a status change"
        );
    }
}
