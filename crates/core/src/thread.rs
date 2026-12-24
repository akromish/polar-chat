use std::fmt;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::carry::Carried;
use crate::event::{PermissionMode, SessionRef, TurnOutcome};
use crate::follow_up::Queued;
use crate::handoff::{Handoff, Parked};
use crate::harness::HarnessId;
use crate::model::Effort;
use crate::snooze::Snooze;
use crate::worktree::{LeftAt, Worktree};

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

    pub fn parse(text: &str) -> Option<Self> {
        const HYPHENATED: usize = 36;
        let id = uuid::Uuid::parse_str(text).ok()?;
        (text.len() == HYPHENATED).then(|| Self(id.to_string()))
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
    Marked,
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
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wants_folder: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub own_folder: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub carried: Option<Carried>,
    #[serde(default)]
    pub session: Option<SessionRef>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rewound: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff: Option<Handoff>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parked: Vec<Parked>,
    #[serde(default)]
    pub permission_mode: PermissionMode,
    pub created_at: u64,
    pub updated_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_changed_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snoozed: Option<Snooze>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unseen: Option<Unseen>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queue: Vec<Queued>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub beside: Option<Beside>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reports_to: Vec<ThreadId>,
    #[serde(skip)]
    pub machine: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Beside {
    pub chat: ThreadId,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub was_read: bool,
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
            wants_folder: false,
            own_folder: false,
            carried: None,
            session: None,
            rewound: false,
            handoff: None,
            parked: Vec::new(),
            permission_mode: PermissionMode::default(),
            created_at: now,
            updated_at: now,
            status_changed_at: None,
            completed_at: None,
            snoozed: None,
            unseen: None,
            queue: Vec::new(),
            parent: None,
            beside: None,
            reports_to: Vec::new(),
            machine: None,
        }
    }

    pub fn side_chat(&self) -> Self {
        Self {
            repo: self.repo.clone(),
            model: self.model.clone(),
            effort: self.effort,
            permission_mode: self.permission_mode,
            machine: self.machine.clone(),
            beside: Some(Beside {
                chat: self.id.clone(),
                was_read: false,
            }),
            ..Self::new(
                ThreadId::generate(),
                DEFAULT_TITLE,
                self.harness.clone(),
                self.working_dir.clone(),
            )
        }
    }

    pub fn work_in(&mut self, worktree: Worktree, working_dir: PathBuf) {
        self.worktree = Some(worktree);
        self.wants_worktree = false;
        self.carried = None;
        self.working_dir = working_dir;
    }

    pub fn work_in_own(&mut self, folder: PathBuf) {
        self.wants_folder = false;
        self.own_folder = true;
        self.working_dir = folder;
    }

    pub fn set_left_at(&mut self, left_at: LeftAt) -> bool {
        let Some(worktree) = &mut self.worktree else {
            return false;
        };
        worktree.left_at = Some(left_at);
        true
    }

    pub fn touch(&mut self) {
        self.updated_at = now_millis();
    }

    pub fn status_changed(&mut self) {
        self.status_changed_at = Some(now_millis());
    }

    pub fn in_status_since(&self, now: u64) -> u64 {
        self.completed_at
            .or(self.status_changed_at.max(self.woke_at(now)))
            .unwrap_or(self.updated_at)
    }

    pub fn section(&self, now: u64, is_working: bool) -> Section {
        if self.is_completed() {
            Section::Completed
        } else if self.snoozed.is_some() && self.woke_at(now).is_none() {
            Section::Snoozed
        } else if is_working {
            Section::Running
        } else {
            Section::Ready
        }
    }

    pub fn woke_at(&self, now: u64) -> Option<u64> {
        self.snoozed?.ended_at(now)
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
        self.snoozed = None;
        self.unseen = None;
        true
    }

    pub fn set_snoozed(&mut self, snoozed: Option<Snooze>) -> bool {
        if self.is_completed() || snoozed == self.snoozed {
            return false;
        }
        self.status_changed();
        self.snoozed = snoozed;
        true
    }

    pub fn set_reports_to(&mut self, receiver: &ThreadId) -> bool {
        let is_new = !self.reports_to.contains(receiver);
        if is_new {
            self.reports_to.push(receiver.clone());
        }
        is_new
    }

    pub fn forget_report_to(&mut self, receiver: &ThreadId) -> bool {
        let owed = self.reports_to.len();
        self.reports_to.retain(|other| other != receiver);
        self.reports_to.len() != owed
    }

    pub fn reported_to(&mut self, receiver: &ThreadId) -> bool {
        if self.reports_to == [receiver.clone()] && self.unseen == Some(Unseen::Reply) {
            self.unseen = None;
        }
        self.forget_report_to(receiver)
    }

    pub fn rename(&mut self, title: &str) -> bool {
        let title = title_from(title);
        let changed = self.title != title;
        self.title = title;
        changed
    }

    pub fn can_mark_unread(&self, now: u64) -> bool {
        !self.is_completed() && self.unseen.is_none() && self.woke_at(now).is_none()
    }

    pub fn mark_unread(&mut self, now: u64) -> bool {
        let changed = self.can_mark_unread(now);
        if changed {
            self.unseen = Some(Unseen::Marked);
        }
        changed
    }

    pub fn mark_seen(&mut self, now: u64) -> bool {
        let woke_at = self.woke_at(now);
        if woke_at.is_some() {
            self.status_changed_at = self.status_changed_at.max(woke_at);
            self.snoozed = None;
        }
        self.unseen.take().is_some() || woke_at.is_some()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Ready,
    Running,
    Snoozed,
    Completed,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sections<'a> {
    pub ready: Vec<&'a ThreadMeta>,
    pub running: Vec<&'a ThreadMeta>,
    pub snoozed: Vec<&'a ThreadMeta>,
    pub completed: Vec<&'a ThreadMeta>,
}

impl<'a> Sections<'a> {
    pub fn of(
        threads: impl IntoIterator<Item = &'a ThreadMeta>,
        now: u64,
        is_working: impl Fn(&ThreadId) -> bool,
    ) -> Self {
        let mut latest_first: Vec<&ThreadMeta> = threads.into_iter().collect();
        latest_first.sort_by_key(|meta| std::cmp::Reverse(meta.in_status_since(now)));
        let mut sections = Self::default();
        for meta in latest_first {
            let section = match meta.section(now, is_working(&meta.id)) {
                Section::Ready => &mut sections.ready,
                Section::Running => &mut sections.running,
                Section::Snoozed => &mut sections.snoozed,
                Section::Completed => &mut sections.completed,
            };
            section.push(meta);
        }
        sections
            .snoozed
            .sort_by_key(|meta| meta.snoozed.map(Snooze::wakes_at));
        sections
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
        assert!(!meta.wants_folder && !meta.own_folder);
        assert!(!meta.rewound);
        assert_eq!(meta.permission_mode, PermissionMode::Ask);
        assert_eq!(meta.title, "Show me the demo");
        assert!(!meta.is_completed());
        assert_eq!(meta.unseen, None);
        assert_eq!(meta.snoozed, None);
        assert_eq!(meta.in_status_since(9), 2);
        assert!(meta.queue.is_empty());
        assert_eq!((&meta.parent, meta.reports_to.len()), (&None, 0));
        let written = serde_json::to_value(&meta).unwrap();
        for left_out in [
            "queue",
            "parent",
            "reports_to",
            "wants_folder",
            "own_folder",
        ] {
            assert!(written.get(left_out).is_none(), "{left_out}");
        }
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
        assert!(json.get("snoozed").is_none());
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
        let sections = Sections::of(&threads, 10, |_| false);
        assert_eq!(titles(sections.ready), ["open newest", "open older"]);
        assert_eq!(titles(sections.completed), ["done last", "done first"]);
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
        let sections = Sections::of(&threads, 10, |id| working.contains(&id));
        assert_eq!(
            sections,
            Sections {
                ready: vec![&threads[2], &threads[0]],
                running: vec![&threads[3], &threads[1]],
                snoozed: vec![],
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
            meta.in_status_since(now_millis()) >= completed_at.unwrap(),
            "reopening is a status change"
        );
    }

    fn snoozed_chat(title: &str, snoozed: Snooze) -> ThreadMeta {
        ThreadMeta {
            status_changed_at: Some(1),
            snoozed: Some(snoozed),
            ..ThreadMeta::new(
                ThreadId::generate(),
                title,
                HarnessId::new("replay"),
                "/tmp/x".into(),
            )
        }
    }

    #[test]
    fn snoozed_chats_stand_apart_until_their_time_and_then_top_ready() {
        let mut threads = [
            snoozed_chat("until woken", Snooze::UntilWoken),
            snoozed_chat("later", Snooze::Until(90)),
            snoozed_chat("soon, and working", Snooze::Until(50)),
            snoozed_chat("changed last", Snooze::Until(50)),
        ];
        threads[3].snoozed = None;
        threads[3].status_changed_at = Some(40);
        let titles = |list: &[&ThreadMeta]| -> Vec<String> {
            list.iter().map(|meta| meta.title.clone()).collect()
        };
        let at = |now: u64, working: bool| {
            Sections::of(&threads, now, |id| working && *id == threads[2].id)
        };

        let before = at(49, true);
        assert_eq!(titles(&before.ready), ["changed last"]);
        assert!(before.running.is_empty(), "a snoozed chat works unseen");
        assert_eq!(
            titles(&before.snoozed),
            ["soon, and working", "later", "until woken"],
            "the next to wake is on top"
        );

        assert_eq!(titles(&at(50, true).running), ["soon, and working"]);
        let after = at(50, false);
        assert_eq!(titles(&after.ready), ["soon, and working", "changed last"]);
        assert_eq!(titles(&after.snoozed), ["later", "until woken"]);
    }

    #[test]
    fn only_a_chat_without_news_can_be_marked_unread() {
        let mut meta = snoozed_chat("Chat", Snooze::Until(50));
        assert!(!meta.mark_unread(50), "it says already that it woke up");
        assert!(meta.mark_unread(49));
        assert_eq!(meta.unseen, Some(Unseen::Marked));
        assert_eq!(meta.section(49, false), Section::Snoozed);
        assert!(meta.mark_seen(49));

        meta.unseen = Some(Unseen::Failure);
        assert!(!meta.mark_unread(49));
        assert_eq!(meta.unseen, Some(Unseen::Failure));

        meta.set_completed(true);
        assert!(!meta.mark_unread(49));
        assert_eq!(meta.unseen, None);
    }

    #[test]
    fn a_chat_that_woke_keeps_its_place_once_it_is_seen() {
        let mut meta = snoozed_chat("Chat", Snooze::Until(50));
        assert!(!meta.mark_seen(49), "looking at it does not wake it");
        assert_eq!(meta.section(49, false), Section::Snoozed);
        assert_eq!(meta.woke_at(49), None);

        assert_eq!(meta.woke_at(60), Some(50));
        assert_eq!(meta.in_status_since(60), 50);
        assert!(meta.mark_seen(60));
        assert_eq!(meta.woke_at(60), None);
        assert_eq!(meta.in_status_since(60), 50);
        assert!(!meta.mark_seen(60));
    }

    #[test]
    fn a_chat_is_never_both_snoozed_and_completed() {
        let mut meta = snoozed_chat("Chat", Snooze::UntilWoken);
        assert!(meta.set_completed(true));
        assert_eq!(meta.snoozed, None);
        assert!(!meta.set_snoozed(Some(Snooze::UntilWoken)));
        assert_eq!(meta.section(9, false), Section::Completed);
    }

    #[test]
    fn a_snooze_is_saved_with_its_end() {
        for snoozed in [Snooze::Until(1_775_000_000_000), Snooze::UntilWoken] {
            let meta = snoozed_chat("Chat", snoozed);
            let saved = serde_json::to_string(&meta).unwrap();
            assert_eq!(serde_json::from_str::<ThreadMeta>(&saved).unwrap(), meta);
        }
        let meta = snoozed_chat("Chat", Snooze::Until(7));
        let json = serde_json::to_value(&meta).unwrap();
        assert_eq!(json["snoozed"], serde_json::json!({ "until": 7 }));
    }
}
