use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::background::{BackgroundOutcome, BackgroundTask};
use crate::chats::{ChatRef, Origin};
use crate::harness::HarnessId;
use crate::plan::PlanStep;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    #[serde(flatten)]
    pub kind: ItemKind,
}

impl Item {
    pub fn made_at(&self) -> Option<u64> {
        let (seconds, nanos) = uuid::Uuid::parse_str(&self.id)
            .ok()?
            .get_timestamp()?
            .to_unix();
        Some(seconds * 1000 + u64::from(nanos / 1_000_000))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ItemKind {
    UserMessage {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<Attachment>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sent_from: Option<SessionRef>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        steered: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        origin: Option<Origin>,
    },
    AssistantMessage {
        text: String,
    },
    Reasoning {
        text: String,
    },
    ToolCall {
        name: String,
        input: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        output: Option<String>,
        status: ToolStatus,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        changes: Vec<FileChange>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<Image>,
    },
    Error {
        message: String,
    },
    TurnTime {
        millis: u64,
    },
    HarnessSwitched {
        from: HarnessId,
        to: HarnessId,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolKind {
    Command,
    Read,
    Edit,
    Search,
    Web,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    pub diff: String,
}

impl FileChange {
    pub fn is_well_formed(&self) -> bool {
        self.diff
            .lines()
            .all(|line| line.starts_with([' ', '+', '-']) || line.starts_with("@@"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum Image {
    Inline { media_type: String, data: String },
    Saved { media_type: String, file: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Attachment {
    Image {
        name: String,
        media_type: String,
        file: String,
    },
    File {
        path: PathBuf,
    },
    Chat(ChatRef),
}

impl ItemKind {
    pub fn streaming_text_mut(&mut self) -> Option<&mut String> {
        match self {
            ItemKind::AssistantMessage { text } | ItemKind::Reasoning { text } => Some(text),
            _ => None,
        }
    }

    pub fn streaming_text(&self) -> Option<&str> {
        match self {
            ItemKind::AssistantMessage { text } | ItemKind::Reasoning { text } => Some(text),
            _ => None,
        }
    }

    pub fn description(&self) -> Option<&str> {
        let ItemKind::ToolCall {
            input, description, ..
        } = self
        else {
            return None;
        };
        let line = description.as_deref()?.trim().lines().next()?.trim_end();
        (line != input.trim()).then_some(line)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Running,
    Succeeded,
    Failed,
    Denied,
    Cancelled,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    #[default]
    Ask,
    AcceptEdits,
    Auto,
    Plan,
    FullAccess,
}

impl PermissionMode {
    pub const ALL: [PermissionMode; 5] = [
        PermissionMode::Ask,
        PermissionMode::AcceptEdits,
        PermissionMode::Auto,
        PermissionMode::Plan,
        PermissionMode::FullAccess,
    ];

    pub fn word(self) -> &'static str {
        match self {
            PermissionMode::Ask => "ask",
            PermissionMode::AcceptEdits => "accept edits",
            PermissionMode::Auto => "auto",
            PermissionMode::Plan => "plan",
            PermissionMode::FullAccess => "full access",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PermissionMode::Ask => "Ask for approval",
            PermissionMode::AcceptEdits => "Accept edits",
            PermissionMode::Auto => "Approve for me",
            PermissionMode::Plan => "Plan only",
            PermissionMode::FullAccess => "Full access",
        }
    }

    pub fn reach(self) -> u8 {
        match self {
            PermissionMode::Plan => 0,
            PermissionMode::Ask => 1,
            PermissionMode::AcceptEdits => 2,
            PermissionMode::Auto => 3,
            PermissionMode::FullAccess => 4,
        }
    }

    pub fn resolve_in(self, supported: &[PermissionMode]) -> PermissionMode {
        match supported.first() {
            Some(first) if !supported.contains(&self) => *first,
            _ => self,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRef {
    pub native_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    #[serde(flatten)]
    pub kind: RequestKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RequestKind {
    Approval {
        title: String,
        detail: String,
        options: Vec<Decision>,
    },
    Question {
        prompt: String,
        #[serde(default)]
        choices: Vec<Choice>,
        #[serde(default)]
        several: bool,
        #[serde(default)]
        typed: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Choice {
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
}

impl Choice {
    pub fn new(label: impl Into<String>, description: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            description: description.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Accept,
    AcceptForSession,
    AcceptAlways,
    Decline,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum Response {
    Decision(Decision),
    Answer(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum TurnOutcome {
    Completed,
    Interrupted,
    Failed { message: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HarnessEvent {
    SessionUpdated {
        session: SessionRef,
    },
    TurnStarted,
    ItemStarted {
        item: Item,
    },
    TextDelta {
        item_id: String,
        delta: String,
    },
    ItemCompleted {
        item: Item,
    },
    RequestOpened {
        request: Request,
    },
    RequestResolved {
        request_id: String,
    },
    PermissionModeChanged {
        mode: PermissionMode,
    },
    SteerTaken {
        id: String,
    },
    BackgroundChanged {
        tasks: Vec<BackgroundTask>,
    },
    BackgroundEnded {
        id: String,
        outcome: BackgroundOutcome,
    },
    PlanChanged {
        steps: Vec<PlanStep>,
    },
    TurnEnded {
        outcome: TurnOutcome,
    },
}

#[cfg(test)]
mod tests {
    use super::PermissionMode::{self, AcceptEdits, Ask, FullAccess, Plan};
    use super::{Attachment, FileChange, Item, ItemKind, ToolStatus};

    #[test]
    fn a_description_is_one_line_that_says_more_than_the_input() {
        let described = |description: Option<&str>| {
            ItemKind::ToolCall {
                name: "Bash".into(),
                input: "ls".into(),
                description: description.map(str::to_owned),
                output: None,
                status: ToolStatus::Running,
                changes: Vec::new(),
                images: Vec::new(),
            }
            .description()
            .map(str::to_owned)
        };
        assert_eq!(
            described(Some("\n List the files \nand more")).as_deref(),
            Some("List the files")
        );
        assert_eq!(described(None), None);
        assert_eq!(described(Some(" \n ")), None);
        assert_eq!(described(Some("ls")), None);
    }

    #[test]
    fn a_mode_the_harness_lacks_resolves_to_its_first() {
        assert_eq!(Plan.resolve_in(&[Ask, AcceptEdits, Plan]), Plan);
        assert_eq!(Plan.resolve_in(&[Ask, FullAccess]), Ask);
        assert_eq!(FullAccess.resolve_in(&[Ask, FullAccess]), FullAccess);
        assert_eq!(Plan.resolve_in(&[]), Plan, "no modes means no opinion");
    }

    #[test]
    fn a_tool_call_saved_without_changes_or_images_still_loads() {
        let old = r#"{"id":"t1","kind":"tool_call","name":"Read","input":"a.txt","output":"hi","status":"succeeded"}"#;
        let item: Item = serde_json::from_str(old).unwrap();
        assert!(matches!(
            &item.kind,
            ItemKind::ToolCall { changes, images, .. } if changes.is_empty() && images.is_empty()
        ));
        assert_eq!(serde_json::to_string(&item).unwrap(), old);
    }

    #[test]
    fn a_user_message_saved_without_attachments_still_loads() {
        let old = r#"{"id":"u1","kind":"user_message","text":"hi"}"#;
        let mut item: Item = serde_json::from_str(old).unwrap();
        assert_eq!(serde_json::to_string(&item).unwrap(), old);

        let ItemKind::UserMessage { attachments, .. } = &mut item.kind else {
            panic!("expected a user message, got {item:?}");
        };
        attachments.push(Attachment::File {
            path: "/work/a.log".into(),
        });
        let saved = serde_json::to_string(&item).unwrap();
        assert_eq!(serde_json::from_str::<Item>(&saved).unwrap(), item);
    }

    #[test]
    fn a_diff_is_lines_marked_as_kept_added_or_removed() {
        let change = |diff: &str| FileChange {
            path: "a.txt".into(),
            diff: diff.into(),
        };
        assert!(change("@@ -1,2 +1,2 @@\n one\n-two\n+TWO").is_well_formed());
        assert!(change("+a new file").is_well_formed());
        assert!(change("").is_well_formed());
        assert!(!change("one\n+two").is_well_formed());
        assert!(!change("+one\n\n+three").is_well_formed(), "a blank line");
    }

    #[test]
    fn modes_are_stored_in_snake_case() {
        assert_eq!(
            serde_json::to_string(&AcceptEdits).unwrap(),
            "\"accept_edits\""
        );
        let mode: PermissionMode = serde_json::from_str("\"full_access\"").unwrap();
        assert_eq!(mode, FullAccess);
    }
}
