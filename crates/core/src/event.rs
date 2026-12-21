use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    #[serde(flatten)]
    pub kind: ItemKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ItemKind {
    UserMessage {
        text: String,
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
    Plan,
    FullAccess,
}

impl PermissionMode {
    pub fn resolve_in(self, supported: &[PermissionMode]) -> PermissionMode {
        match supported.first() {
            Some(first) if !supported.contains(&self) => *first,
            _ => self,
        }
    }

    pub fn next_in(self, supported: &[PermissionMode]) -> PermissionMode {
        let cycle: Vec<PermissionMode> = supported
            .iter()
            .copied()
            .filter(|mode| *mode != PermissionMode::FullAccess)
            .collect();
        let Some(first) = cycle.first().copied() else {
            return self;
        };
        match cycle.iter().position(|mode| *mode == self) {
            Some(position) => cycle[(position + 1) % cycle.len()],
            None => first,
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
        choices: Vec<String>,
    },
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
    Answer(String),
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
    SessionUpdated { session: SessionRef },
    TurnStarted,
    ItemStarted { item: Item },
    TextDelta { item_id: String, delta: String },
    ItemCompleted { item: Item },
    RequestOpened { request: Request },
    RequestResolved { request_id: String },
    PermissionModeChanged { mode: PermissionMode },
    TurnEnded { outcome: TurnOutcome },
}

#[cfg(test)]
mod tests {
    use super::PermissionMode::{self, AcceptEdits, Ask, FullAccess, Plan};
    use super::{FileChange, Item, ItemKind};

    #[test]
    fn a_mode_the_harness_lacks_resolves_to_its_first() {
        assert_eq!(Plan.resolve_in(&[Ask, AcceptEdits, Plan]), Plan);
        assert_eq!(Plan.resolve_in(&[Ask, FullAccess]), Ask);
        assert_eq!(FullAccess.resolve_in(&[Ask, FullAccess]), FullAccess);
        assert_eq!(Plan.resolve_in(&[]), Plan, "no modes means no opinion");
    }

    #[test]
    fn a_click_cycles_through_the_supported_modes() {
        let all = [Ask, AcceptEdits, Plan, FullAccess];
        assert_eq!(Ask.next_in(&all), AcceptEdits);
        assert_eq!(AcceptEdits.next_in(&all), Plan);
        assert_eq!(
            Plan.next_in(&all),
            Ask,
            "wraps without entering full access"
        );
    }

    #[test]
    fn full_access_can_be_left_but_not_entered_by_clicking() {
        let all = [Ask, AcceptEdits, Plan, FullAccess];
        assert_eq!(FullAccess.next_in(&all), Ask);
        for mode in [Ask, AcceptEdits, Plan] {
            assert_ne!(mode.next_in(&all), FullAccess);
        }
        assert_eq!(Ask.next_in(&[Ask, FullAccess]), Ask);
    }

    #[test]
    fn with_nothing_to_cycle_through_the_mode_stays() {
        assert_eq!(Plan.next_in(&[]), Plan);
        assert_eq!(FullAccess.next_in(&[FullAccess]), FullAccess);
        assert_eq!(Plan.next_in(&[Ask]), Ask);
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
