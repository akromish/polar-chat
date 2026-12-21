//! Turns the Claude Code CLI's streaming JSON into harness events.
//!
//! This is the whole of the protocol knowledge, with no process handling: it
//! takes lines the CLI printed and says which events they amount to and what
//! to write back. That keeps it testable against recorded sessions.
//!
//! What the CLI sends, one JSON object per line:
//!
//! - `system` / `init` at the start of every turn, carrying the session id.
//! - `stream_event`, wrapping the model API's streaming events: a message
//!   starts, each of its content blocks starts, receives deltas and stops.
//! - `assistant`, one per finished content block, carrying the block in full.
//!   A message with a thinking block and a text block arrives as two of
//!   these with the same message id.
//! - `user`, carrying tool results (the CLI ran the tool and reports back).
//! - `control_request` / `can_use_tool` when it needs permission.
//! - `result` when the turn is over.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use polar_core::{
    Decision, FileChange, HarnessEvent, Image, Item, ItemKind, PermissionMode, Request,
    RequestKind, Response, SessionRef, ToolStatus, TurnOutcome,
};
use serde_json::{Value, json};

/// Input keys worth showing as a tool call's one-line summary, in order of
/// preference.
const SUMMARY_KEYS: [&str; 10] = [
    "command",
    "file_path",
    "path",
    "notebook_path",
    "pattern",
    "url",
    "query",
    "prompt",
    "description",
    // What the CLI asks approval for when it leaves plan mode.
    "plan",
];

/// The permission modes this adapter maps, and what the CLI calls them.
pub const PERMISSION_MODES: [PermissionMode; 4] = [
    PermissionMode::Ask,
    PermissionMode::AcceptEdits,
    PermissionMode::Plan,
    PermissionMode::FullAccess,
];

pub fn cli_mode(mode: PermissionMode) -> &'static str {
    match mode {
        PermissionMode::Ask => "default",
        PermissionMode::AcceptEdits => "acceptEdits",
        PermissionMode::Plan => "plan",
        PermissionMode::FullAccess => "bypassPermissions",
    }
}

/// The CLI has modes this app has no equivalent for (`auto`, `dontAsk`);
/// those map to nothing.
fn mode_from_cli(name: &str) -> Option<PermissionMode> {
    match name {
        // Newer CLIs call the default mode "manual".
        "default" | "manual" => Some(PermissionMode::Ask),
        "acceptEdits" => Some(PermissionMode::AcceptEdits),
        "plan" => Some(PermissionMode::Plan),
        "bypassPermissions" => Some(PermissionMode::FullAccess),
        _ => None,
    }
}

const DECLINED_MESSAGE: &str = "The user declined this action.";

/// What handling one line produced.
#[derive(Debug, Default, PartialEq)]
pub struct Output {
    pub events: Vec<HarnessEvent>,
    /// Lines to write back to the CLI.
    pub replies: Vec<Value>,
}

#[derive(Debug)]
pub struct Translator {
    /// Stripped from the front of paths shown in tool summaries.
    working_dir: PathBuf,
    /// The permission mode the CLI is believed to be in.
    mode: PermissionMode,
    mode_changes_sent: u32,
    turn_active: bool,
    interrupt_requested: bool,
    interrupts_sent: u32,
    /// The message currently streaming, from its `message_start`.
    streaming_message: Option<String>,
    /// For each message, how many of its blocks have arrived in full. This
    /// is the index of the next `assistant` block, which does not carry one.
    blocks_finished: HashMap<String, usize>,
    /// Items that have started and not completed, as they currently stand.
    open: Vec<Item>,
    /// Thinking blocks that have started streaming but have produced no text
    /// yet, by item id. They are only announced once they have text, since
    /// the CLI often sends thinking with its text withheld.
    silent_thinking: HashSet<String>,
    /// Approvals the CLI is waiting on, by request id.
    requests: HashMap<String, PendingApproval>,
    /// Tool calls the user declined, so their results read as denied.
    declined: HashSet<String>,
}

#[derive(Debug)]
struct PendingApproval {
    tool_use_id: String,
    input: Value,
    /// Permission changes the CLI offered to make this allowed from now on.
    suggestions: Vec<Value>,
}

impl Translator {
    /// `mode` is the permission mode the CLI was started in.
    pub fn new(working_dir: impl Into<PathBuf>, mode: PermissionMode) -> Self {
        Self {
            working_dir: working_dir.into(),
            mode,
            mode_changes_sent: 0,
            turn_active: false,
            interrupt_requested: false,
            interrupts_sent: 0,
            streaming_message: None,
            blocks_finished: HashMap::new(),
            open: Vec::new(),
            silent_thinking: HashSet::new(),
            requests: HashMap::new(),
            declined: HashSet::new(),
        }
    }

    pub fn is_turn_active(&self) -> bool {
        self.turn_active
    }

    /// The first line to send: it switches on the control protocol that
    /// permission requests and interrupts travel over.
    pub fn initialize() -> Value {
        json!({
            "type": "control_request",
            "request_id": "polar-init",
            "request": { "subtype": "initialize", "hooks": null },
        })
    }

    /// The line that sends a user message.
    pub fn user_message(text: &str) -> Value {
        json!({
            "type": "user",
            "message": { "role": "user", "content": text },
            "parent_tool_use_id": null,
            "session_id": "",
        })
    }

    /// Call when a user message has been sent.
    pub fn begin_turn(&mut self) -> Vec<HarnessEvent> {
        self.interrupt_requested = false;
        self.start_turn_if_needed()
    }

    fn start_turn_if_needed(&mut self) -> Vec<HarnessEvent> {
        if self.turn_active {
            return Vec::new();
        }
        self.turn_active = true;
        vec![HarnessEvent::TurnStarted]
    }

    /// The line that asks the CLI to stop the turn, if one is running.
    pub fn interrupt(&mut self) -> Option<Value> {
        if !self.turn_active {
            return None;
        }
        self.interrupt_requested = true;
        self.interrupts_sent += 1;
        Some(json!({
            "type": "control_request",
            "request_id": format!("polar-interrupt-{}", self.interrupts_sent),
            "request": { "subtype": "interrupt" },
        }))
    }

    /// The line that switches the running CLI to another permission mode.
    /// The CLI only enters its bypass mode at launch, so full access cannot
    /// be switched to here.
    pub fn set_permission_mode(&mut self, mode: PermissionMode) -> Result<Value> {
        if mode == PermissionMode::FullAccess {
            bail!("Claude Code can only be given full access when a chat's session starts.");
        }
        self.mode = mode;
        self.mode_changes_sent += 1;
        Ok(json!({
            "type": "control_request",
            "request_id": format!("polar-mode-{}", self.mode_changes_sent),
            "request": { "subtype": "set_permission_mode", "mode": cli_mode(mode) },
        }))
    }

    /// Answers an approval. Returns the line to send and the events that
    /// follow from it; the CLI does not confirm an answer, so the request is
    /// resolved here.
    pub fn respond(
        &mut self,
        request_id: &str,
        response: &Response,
    ) -> Result<(Value, Vec<HarnessEvent>)> {
        let Response::Decision(decision) = response else {
            bail!("Claude Code asked for a decision, not a typed answer.");
        };
        let Some(approval) = self.requests.remove(request_id) else {
            bail!("That request is no longer waiting for an answer.");
        };
        let answer = match decision {
            Decision::Accept => json!({
                "behavior": "allow",
                "updatedInput": approval.input,
            }),
            Decision::AcceptForSession | Decision::AcceptAlways => json!({
                "behavior": "allow",
                "updatedInput": approval.input,
                "updatedPermissions": approval.suggestions,
            }),
            Decision::Decline => {
                self.declined.insert(approval.tool_use_id);
                json!({ "behavior": "deny", "message": DECLINED_MESSAGE })
            }
        };
        let line = json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": request_id,
                "response": answer,
            },
        });
        let resolved = HarnessEvent::RequestResolved {
            request_id: request_id.to_owned(),
        };
        Ok((line, vec![resolved]))
    }

    /// Call when the CLI process has gone. Ends a turn that was running.
    pub fn process_exited(&mut self, detail: &str) -> Vec<HarnessEvent> {
        if !self.turn_active {
            return Vec::new();
        }
        let outcome = match self.interrupt_requested {
            true => TurnOutcome::Interrupted,
            false => TurnOutcome::Failed {
                message: detail.to_owned(),
            },
        };
        self.end_turn(outcome)
    }

    /// Handles one line the CLI printed. A line that is not JSON, or is a
    /// kind this adapter has no use for, produces nothing.
    pub fn handle_line(&mut self, line: &str) -> Output {
        let mut output = Output::default();
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            return output;
        };
        // Messages from inside a subagent carry the id of the tool call that
        // spawned it. Only the top-level conversation is shown for now.
        let from_subagent = message
            .get("parent_tool_use_id")
            .is_some_and(|id| !id.is_null());

        match message["type"].as_str() {
            Some("system") => self.handle_system(&message, &mut output),
            Some("stream_event") if !from_subagent => {
                self.handle_stream_event(&message["event"], &mut output);
            }
            Some("assistant") if !from_subagent => self.handle_assistant(&message, &mut output),
            Some("user") if !from_subagent => self.handle_user(&message, &mut output),
            Some("control_request") => self.handle_control_request(&message, &mut output),
            Some("control_cancel_request") => {
                if let Some(request_id) = message["request_id"].as_str()
                    && self.requests.remove(request_id).is_some()
                {
                    output.events.push(HarnessEvent::RequestResolved {
                        request_id: request_id.to_owned(),
                    });
                }
            }
            Some("result") => self.handle_result(&message, &mut output),
            _ => {}
        }
        output
    }

    fn handle_system(&mut self, message: &Value, output: &mut Output) {
        if message["subtype"] == "init"
            && let Some(session_id) = message["session_id"].as_str()
        {
            output.events.push(HarnessEvent::SessionUpdated {
                session: SessionRef {
                    native_id: session_id.to_owned(),
                    resume_cursor: None,
                },
            });
            // The CLI changes mode by itself, e.g. when the user allows edits
            // for the rest of the session, and it can refuse a change we
            // asked for. What it reports each turn is the truth.
            if let Some(mode) = message["permissionMode"].as_str().and_then(mode_from_cli)
                && mode != self.mode
            {
                self.mode = mode;
                output
                    .events
                    .push(HarnessEvent::PermissionModeChanged { mode });
            }
        }
    }

    fn handle_stream_event(&mut self, event: &Value, output: &mut Output) {
        match event["type"].as_str() {
            Some("message_start") => {
                self.streaming_message = event["message"]["id"].as_str().map(str::to_owned);
                // The CLI can start a turn unprompted, e.g. when a background
                // task finishes.
                output.events.extend(self.start_turn_if_needed());
            }
            Some("content_block_start") => {
                let Some(id) = self.streaming_item_id(event) else {
                    return;
                };
                match event["content_block"]["type"].as_str() {
                    Some("text") => {
                        let item = Item {
                            id,
                            kind: ItemKind::AssistantMessage {
                                text: String::new(),
                            },
                        };
                        self.open.push(item.clone());
                        output.events.push(HarnessEvent::ItemStarted { item });
                    }
                    Some("thinking") => {
                        self.silent_thinking.insert(id);
                    }
                    // A tool call is announced when its input has arrived in
                    // full, with the `assistant` message.
                    _ => {}
                }
            }
            Some("content_block_delta") => {
                let Some(id) = self.streaming_item_id(event) else {
                    return;
                };
                let delta = &event["delta"];
                let text = match delta["type"].as_str() {
                    Some("text_delta") => delta["text"].as_str(),
                    Some("thinking_delta") => delta["thinking"].as_str(),
                    _ => None,
                };
                let Some(text) = text.filter(|text| !text.is_empty()) else {
                    return;
                };
                if self.silent_thinking.remove(&id) {
                    let item = Item {
                        id: id.clone(),
                        kind: ItemKind::Reasoning {
                            text: String::new(),
                        },
                    };
                    self.open.push(item.clone());
                    output.events.push(HarnessEvent::ItemStarted { item });
                }
                let Some(open) = self.open.iter_mut().find(|item| item.id == id) else {
                    return;
                };
                if let Some(streamed) = open.kind.streaming_text_mut() {
                    streamed.push_str(text);
                    output.events.push(HarnessEvent::TextDelta {
                        item_id: id,
                        delta: text.to_owned(),
                    });
                }
            }
            _ => {}
        }
    }

    /// The id of the item a streaming event is about: its message and the
    /// block's position in it.
    fn streaming_item_id(&self, event: &Value) -> Option<String> {
        let message_id = self.streaming_message.as_ref()?;
        let index = event["index"].as_u64()?;
        Some(block_item_id(message_id, index as usize))
    }

    fn handle_assistant(&mut self, message: &Value, output: &mut Output) {
        let Some(message_id) = message["message"]["id"].as_str() else {
            return;
        };
        let Some(blocks) = message["message"]["content"].as_array() else {
            return;
        };
        output.events.extend(self.start_turn_if_needed());

        for block in blocks {
            let finished = self
                .blocks_finished
                .entry(message_id.to_owned())
                .or_default();
            let id = block_item_id(message_id, *finished);
            *finished += 1;

            match block["type"].as_str() {
                Some("text") => {
                    let text = block["text"].as_str().unwrap_or_default();
                    self.complete_text(id, text, false, output);
                }
                Some("thinking") => {
                    let text = block["thinking"].as_str().unwrap_or_default();
                    self.silent_thinking.remove(&id);
                    self.complete_text(id, text, true, output);
                }
                Some("tool_use") => {
                    let Some(tool_use_id) = block["id"].as_str() else {
                        continue;
                    };
                    let name = block["name"].as_str().unwrap_or("Tool");
                    let item = Item {
                        id: tool_use_id.to_owned(),
                        kind: ItemKind::ToolCall {
                            name: name.to_owned(),
                            input: self.summarize_input(&block["input"]),
                            output: None,
                            status: ToolStatus::Running,
                            changes: self.changes_from_input(name, &block["input"]),
                            images: Vec::new(),
                        },
                    };
                    self.open.push(item.clone());
                    output.events.push(HarnessEvent::ItemStarted { item });
                }
                _ => {}
            }
        }
    }

    /// Completes a text or thinking block. If it streamed, what streamed is
    /// kept whenever the final text is empty, since thinking arrives in full
    /// with its text withheld.
    fn complete_text(&mut self, id: String, text: &str, thinking: bool, output: &mut Output) {
        let streamed = self.take_open(&id);
        let text = match &streamed {
            Some(item) if text.is_empty() => item.kind.streaming_text().unwrap_or_default(),
            _ => text,
        };
        if streamed.is_none() && text.is_empty() {
            return;
        }
        let text = text.to_owned();
        let kind = match thinking {
            true => ItemKind::Reasoning { text },
            false => ItemKind::AssistantMessage { text },
        };
        output.events.push(HarnessEvent::ItemCompleted {
            item: Item { id, kind },
        });
    }

    fn handle_user(&mut self, message: &Value, output: &mut Output) {
        let Some(blocks) = message["message"]["content"].as_array() else {
            return;
        };
        for block in blocks {
            if block["type"] != "tool_result" {
                continue;
            }
            let Some(tool_use_id) = block["tool_use_id"].as_str() else {
                continue;
            };
            let Some(mut item) = self.take_open(tool_use_id) else {
                continue;
            };
            let failed = block["is_error"].as_bool().unwrap_or(false);
            let result_text = result_text(&block["content"]);
            if let ItemKind::ToolCall {
                output,
                status,
                changes,
                images,
                ..
            } = &mut item.kind
            {
                *status = if self.declined.remove(tool_use_id) {
                    ToolStatus::Denied
                } else if failed {
                    ToolStatus::Failed
                } else {
                    ToolStatus::Succeeded
                };
                // A denied call's "result" is only the refusal message.
                if *status != ToolStatus::Denied && !result_text.is_empty() {
                    *output = Some(result_text);
                }
                *images = result_images(&block["content"]);
                // The structured result describes the message's one tool
                // result. For an edit that went through, it holds the patch
                // as applied, with line numbers and context, which replaces
                // the diff that was guessed from the request.
                if *status == ToolStatus::Succeeded
                    && blocks.len() == 1
                    && let [change] = changes.as_mut_slice()
                    && let Some(diff) = patch_diff(&message["tool_use_result"]["structuredPatch"])
                {
                    change.diff = diff;
                }
            }
            output.events.push(HarnessEvent::ItemCompleted { item });
        }
    }

    fn handle_control_request(&mut self, message: &Value, output: &mut Output) {
        let Some(request_id) = message["request_id"].as_str() else {
            return;
        };
        let request = &message["request"];
        if request["subtype"] != "can_use_tool" {
            // Anything left unanswered would hang the CLI.
            output.replies.push(json!({
                "type": "control_response",
                "response": {
                    "subtype": "error",
                    "request_id": request_id,
                    "error": "Polar Chat does not support this request.",
                },
            }));
            return;
        }

        let tool_use_id = request["tool_use_id"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let suggestions = request["permission_suggestions"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let mut options = vec![Decision::Accept];
        if !suggestions.is_empty() {
            options.push(Decision::AcceptForSession);
        }
        options.push(Decision::Decline);

        let title = request["display_name"]
            .as_str()
            .or(request["tool_name"].as_str())
            .unwrap_or("Tool")
            .to_owned();
        output.events.extend(self.start_turn_if_needed());
        output.events.push(HarnessEvent::RequestOpened {
            request: Request {
                id: request_id.to_owned(),
                // A tool call made inside a subagent has no item to point at.
                item_id: self
                    .open
                    .iter()
                    .any(|item| item.id == tool_use_id)
                    .then(|| tool_use_id.clone()),
                kind: RequestKind::Approval {
                    title,
                    detail: self.summarize_input(&request["input"]),
                    options,
                },
            },
        });
        self.requests.insert(
            request_id.to_owned(),
            PendingApproval {
                tool_use_id,
                input: request["input"].clone(),
                suggestions,
            },
        );
    }

    fn handle_result(&mut self, message: &Value, output: &mut Output) {
        if !self.turn_active {
            return;
        }
        let failed =
            message["is_error"].as_bool().unwrap_or(false) || message["subtype"] != "success";
        let outcome = if self.interrupt_requested {
            TurnOutcome::Interrupted
        } else if failed {
            TurnOutcome::Failed {
                message: failure_message(message),
            }
        } else {
            TurnOutcome::Completed
        };
        output.events.extend(self.end_turn(outcome));
    }

    /// Ends the turn. A turn may only complete with nothing left open, so
    /// anything the CLI never finished is closed first.
    fn end_turn(&mut self, outcome: TurnOutcome) -> Vec<HarnessEvent> {
        let mut events = Vec::new();
        if outcome == TurnOutcome::Completed {
            for (request_id, _) in self.requests.drain() {
                events.push(HarnessEvent::RequestResolved { request_id });
            }
            for mut item in self.open.drain(..) {
                if let ItemKind::ToolCall { status, .. } = &mut item.kind {
                    *status = ToolStatus::Cancelled;
                }
                events.push(HarnessEvent::ItemCompleted { item });
            }
        }
        self.requests.clear();
        self.open.clear();
        self.silent_thinking.clear();
        self.declined.clear();
        self.blocks_finished.clear();
        self.streaming_message = None;
        self.turn_active = false;
        self.interrupt_requested = false;
        events.push(HarnessEvent::TurnEnded { outcome });
        events
    }

    fn take_open(&mut self, id: &str) -> Option<Item> {
        let position = self.open.iter().position(|item| item.id == id)?;
        Some(self.open.remove(position))
    }

    /// One line describing what a tool was asked to do.
    fn summarize_input(&self, input: &Value) -> String {
        for key in SUMMARY_KEYS {
            if let Some(value) = input[key].as_str() {
                return self.shorten_path(value).to_owned();
            }
        }
        match input.as_object() {
            Some(fields) if !fields.is_empty() => input.to_string(),
            _ => String::new(),
        }
    }

    /// What a file-editing tool is about to do, worked out from what it was
    /// asked. This is available before the tool runs, so it can be shown
    /// while the call waits for approval. It has no line numbers or
    /// surrounding lines; see `patch_diff` for what replaces it afterwards.
    fn changes_from_input(&self, name: &str, input: &Value) -> Vec<FileChange> {
        let text = |key: &str| input[key].as_str();
        let diff = match name {
            "Edit" => match (text("old_string"), text("new_string")) {
                (Some(old), Some(new)) => {
                    let mut lines = prefixed('-', old);
                    lines.extend(prefixed('+', new));
                    lines
                }
                _ => return Vec::new(),
            },
            "Write" => match text("content") {
                Some(content) => prefixed('+', content),
                None => return Vec::new(),
            },
            _ => return Vec::new(),
        };
        match text("file_path") {
            Some(path) => vec![FileChange {
                path: self.shorten_path(path).to_owned(),
                diff: diff.join("\n"),
            }],
            None => Vec::new(),
        }
    }

    /// Shows a path inside the working folder relative to it.
    fn shorten_path<'a>(&self, value: &'a str) -> &'a str {
        Path::new(value)
            .strip_prefix(&self.working_dir)
            .ok()
            .and_then(Path::to_str)
            .filter(|relative| !relative.is_empty())
            .unwrap_or(value)
    }
}

fn block_item_id(message_id: &str, index: usize) -> String {
    format!("{message_id}/{index}")
}

/// Each line of `text` with `prefix` in front, as a diff marks lines.
fn prefixed(prefix: char, text: &str) -> Vec<String> {
    text.lines().map(|line| format!("{prefix}{line}")).collect()
}

/// The CLI's structured patch for an edit, as the body of a unified diff.
/// `None` if there is no patch, as when a file is created.
fn patch_diff(patch: &Value) -> Option<String> {
    let hunks = patch.as_array().filter(|hunks| !hunks.is_empty())?;
    let mut lines = Vec::new();
    for hunk in hunks {
        let number = |key: &str| hunk[key].as_u64().unwrap_or(0);
        lines.push(format!(
            "@@ -{},{} +{},{} @@",
            number("oldStart"),
            number("oldLines"),
            number("newStart"),
            number("newLines"),
        ));
        for line in hunk["lines"].as_array()? {
            let line = line.as_str()?;
            // Notes such as "\ No newline at end of file" are not changes.
            if line.starts_with([' ', '+', '-']) {
                lines.push(line.to_owned());
            }
        }
    }
    Some(lines.join("\n"))
}

/// A tool result's content is either a string or a list of content blocks.
/// Images are left out of the text; `result_images` carries them.
fn result_text(content: &Value) -> String {
    match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|block| match block["type"].as_str() {
                Some("text") => Some(block["text"].as_str().unwrap_or_default().to_owned()),
                Some("image") | None => None,
                Some(other) => Some(format!("[{other}]")),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// The images among a tool result's content blocks.
fn result_images(content: &Value) -> Vec<Image> {
    let Some(blocks) = content.as_array() else {
        return Vec::new();
    };
    blocks
        .iter()
        .filter(|block| block["type"] == "image" && block["source"]["type"] == "base64")
        .filter_map(|block| {
            Some(Image::Inline {
                media_type: block["source"]["media_type"].as_str()?.to_owned(),
                data: block["source"]["data"].as_str()?.to_owned(),
            })
        })
        .collect()
}

fn failure_message(result: &Value) -> String {
    if let Some(text) = result["result"].as_str().filter(|text| !text.is_empty()) {
        return text.to_owned();
    }
    let errors: Vec<&str> = result["errors"]
        .as_array()
        .map(|errors| errors.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if !errors.is_empty() {
        return errors.join("\n");
    }
    format!(
        "Claude Code ended the turn with \"{}\".",
        result["subtype"].as_str().unwrap_or("an unknown error")
    )
}
