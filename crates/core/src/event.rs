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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolStatus {
    Running,
    Succeeded,
    Failed,
}

/// The harness wants a decision before it runs a tool.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PermissionRequest {
    pub request_id: String,
    pub tool_name: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HarnessEvent {
    /// The harness's own id for this session, kept so the thread can be resumed.
    SessionStarted {
        session_id: String,
    },
    TurnStarted,
    /// An item began. Its content may still grow through `TextDelta`.
    ItemStarted {
        item: Item,
    },
    /// More text for an assistant message that is still streaming.
    TextDelta {
        item_id: String,
        delta: String,
    },
    /// The final form of an item. Replaces whatever was streamed under its id.
    ItemCompleted {
        item: Item,
    },
    PermissionRequested {
        request: PermissionRequest,
    },
    TurnCompleted,
    /// The turn failed. No `TurnCompleted` follows.
    Error {
        message: String,
    },
}
