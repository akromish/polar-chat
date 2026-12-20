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
    /// Exactly one of these ends every turn, however it ended.
    TurnEnded {
        outcome: TurnOutcome,
    },
}
