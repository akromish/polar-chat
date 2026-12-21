//! The vocabulary every harness adapter translates into.
//!
//! An adapter reads whatever its CLI emits and produces a stream of
//! [`HarnessEvent`]s. The rest of the app only ever sees these.

use serde::{Deserialize, Serialize};

/// One entry in a conversation: a message, a tool call, or an error.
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
    /// The model's thinking, where the harness exposes it.
    Reasoning {
        text: String,
    },
    ToolCall {
        name: String,
        /// What the tool was asked to do, already formatted for display.
        input: String,
        output: Option<String>,
        status: ToolStatus,
    },
    Error {
        message: String,
    },
}

impl ItemKind {
    /// The text that `TextDelta` events append to, for kinds that stream.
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
    /// The user declined the request to run it.
    Denied,
    /// The turn ended before the tool finished.
    Cancelled,
}

/// How much an agent may do without asking. These are this app's own terms;
/// each adapter maps them onto what its harness calls them, and declares
/// which ones it supports.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    /// Ask before changing files or running commands.
    #[default]
    Ask,
    /// Change files without asking; still ask before running commands.
    AcceptEdits,
    /// Look and plan only. Change nothing.
    Plan,
    /// Never ask.
    FullAccess,
}

impl PermissionMode {
    /// The mode that applies when this one is asked of a harness supporting
    /// `supported`: this one if the harness has it, or has no modes at all,
    /// and otherwise the first the harness does have.
    pub fn resolve_in(self, supported: &[PermissionMode]) -> PermissionMode {
        match supported.first() {
            Some(first) if !supported.contains(&self) => *first,
            _ => self,
        }
    }

    /// The mode a click on the mode control selects: the next of `supported`
    /// after this one, wrapping around. `FullAccess` is never stepped into,
    /// only out of, so that it cannot be reached by an idle click.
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

/// What the harness needs in order to continue a session later.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRef {
    /// The harness's own id for the session.
    pub native_id: String,
    /// A position within the session, for harnesses that resume from a
    /// specific point and not just "the end".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_cursor: Option<String>,
}

/// The harness is waiting on the user before it continues the turn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub id: String,
    /// The item this is about, e.g. the tool call awaiting approval.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    #[serde(flatten)]
    pub kind: RequestKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RequestKind {
    /// Permission to do something. Answered with a [`Response::Decision`]
    /// that is one of `options`.
    Approval {
        title: String,
        detail: String,
        /// The decisions this harness accepts for this request.
        options: Vec<Decision>,
    },
    /// A question for the user. Answered with a [`Response::Answer`]. Empty
    /// `choices` means any text is accepted.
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

/// How a turn ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum TurnOutcome {
    Completed,
    /// Stopped at the user's request.
    Interrupted,
    Failed {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HarnessEvent {
    /// The harness's current reference for this session. Sent once it is
    /// known and again whenever it changes.
    SessionUpdated {
        session: SessionRef,
    },
    TurnStarted,
    /// An item began. Text kinds may still grow through `TextDelta`.
    ItemStarted {
        item: Item,
    },
    /// More text for an assistant message or reasoning item that is streaming.
    TextDelta {
        item_id: String,
        delta: String,
    },
    /// The final form of an item. Replaces whatever was streamed under its id.
    ItemCompleted {
        item: Item,
    },
    /// The turn is paused until the user answers through `Session::respond`.
    RequestOpened {
        request: Request,
    },
    /// The request no longer needs an answer.
    RequestResolved {
        request_id: String,
    },
    /// The harness changed permission mode by itself, e.g. after the user
    /// allowed something for the rest of the session.
    PermissionModeChanged {
        mode: PermissionMode,
    },
    /// Exactly one of these ends every turn, however it ended.
    TurnEnded {
        outcome: TurnOutcome,
    },
}

#[cfg(test)]
mod tests {
    use super::PermissionMode::{self, AcceptEdits, Ask, FullAccess, Plan};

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
        // A mode the harness lacks moves to one it has.
        assert_eq!(Plan.next_in(&[Ask]), Ask);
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
