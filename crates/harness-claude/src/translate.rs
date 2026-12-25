use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use polar_core::{
    APP_TOOL_SERVER, BackgroundOutcome, BackgroundTask, Choice, Decision, Effort, FileChange,
    HarnessEvent, Image, Item, ItemKind, Message, Model, ModelChoice, PLAN_TOOL, PermissionMode,
    Prompt, Request, RequestKind, Response, RunSettings, SessionRef, Toggle, ToolKind, ToolServer,
    ToolStatus, TurnOutcome, UsageLimit, plan_from_call,
};
use serde_json::{Value, json};

const SESSION_MILLIS: u64 = 5 * 60 * 60 * 1000;

const WEEK_MILLIS: u64 = 7 * 24 * 60 * 60 * 1000;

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
    "plan",
];

pub const PERMISSION_MODES: [PermissionMode; 4] = [
    PermissionMode::Ask,
    PermissionMode::AcceptEdits,
    PermissionMode::Auto,
    PermissionMode::FullAccess,
];

pub const FULL_ACCESS_STILL_ASKS: &str = "Claude Code still asks where its own settings say so, \
while it plans, and before it deletes the chat\u{2019}s folder, your home or a top-level folder.";

const MODE_CHANGE_ID: &str = "polar-mode-";

pub fn title_model() -> ModelChoice {
    ModelChoice {
        model: "haiku".into(),
        effort: Some(Effort::Medium),
    }
}

pub fn complete_args(prompt: &Prompt) -> Vec<String> {
    let mut args: Vec<String> = [
        "--print",
        "--output-format",
        "stream-json",
        "--input-format",
        "stream-json",
        "--verbose",
        "--model",
        &prompt.model.model,
    ]
    .map(str::to_owned)
    .to_vec();
    if let Some(effort) = prompt.model.effort {
        args.extend(["--effort".to_owned(), cli_effort(effort).to_owned()]);
    }
    args.extend(
        [
            "--system-prompt",
            &prompt.instructions,
            "--tools",
            "",
            "--strict-mcp-config",
            "--no-session-persistence",
            "--disable-slash-commands",
            "--settings",
            r#"{"disableAllHooks":true}"#,
        ]
        .map(str::to_owned),
    );
    args
}

pub fn completion(line: &str) -> Option<Result<String>> {
    let message: Value = serde_json::from_str(line).ok()?;
    if message["type"] != "result" {
        return None;
    }
    if message["subtype"] == "success" && message["is_error"] != true {
        return Some(
            message["result"]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| anyhow!("Claude Code's answer had no text.")),
        );
    }
    let detail = match &message["errors"] {
        Value::Array(errors) if !errors.is_empty() => errors
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("; "),
        _ => message["subtype"].as_str().unwrap_or("unknown").to_owned(),
    };
    Some(Err(anyhow!("Claude Code could not answer: {detail}")))
}

pub fn mcp_config(tools: &ToolServer) -> String {
    json!({
        "mcpServers": {
            tools.name.as_str(): {
                "type": "stdio",
                "command": tools.command,
                "args": tools.args,
            }
        }
    })
    .to_string()
}

pub fn plan_tool() -> String {
    format!("mcp__{APP_TOOL_SERVER}__{PLAN_TOOL}")
}

pub fn tool_kind(tool_name: &str) -> ToolKind {
    if tool_name
        .strip_prefix("mcp__")
        .and_then(|rest| rest.strip_prefix(APP_TOOL_SERVER))
        .is_some_and(|rest| rest.starts_with("__browser_"))
    {
        return ToolKind::Web;
    }
    match tool_name {
        "Bash" | "BashOutput" | "KillShell" => ToolKind::Command,
        "Read" | "NotebookRead" => ToolKind::Read,
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => ToolKind::Edit,
        "Grep" | "Glob" | "LS" => ToolKind::Search,
        "WebFetch" | "WebSearch" => ToolKind::Web,
        _ => ToolKind::Other,
    }
}

pub fn cli_effort(effort: Effort) -> &'static str {
    match effort {
        Effort::Low => "low",
        Effort::Medium => "medium",
        Effort::High => "high",
        Effort::ExtraHigh => "xhigh",
        Effort::Max => "max",
    }
}

fn effort_from_cli(name: &str) -> Option<Effort> {
    [
        Effort::Low,
        Effort::Medium,
        Effort::High,
        Effort::ExtraHigh,
        Effort::Max,
    ]
    .into_iter()
    .find(|effort| cli_effort(*effort) == name)
}

pub const TOGGLE_ULTRACODE: &str = "ultracode";
pub const TOGGLE_FAST: &str = "fast";
const DEFAULT_ENTRY: &str = "default";

pub fn listed_model_ids(initialize: &Value) -> Vec<String> {
    listed(initialize)
        .filter_map(|model| model["value"].as_str())
        .map(str::to_owned)
        .collect()
}

fn listed(initialize: &Value) -> impl Iterator<Item = &Value> {
    initialize["models"]
        .as_array()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .filter(|model| model["value"].is_string() && model["value"] != DEFAULT_ENTRY)
}

pub const USAGE_ARGS: [&str; 10] = [
    "--print",
    "--output-format",
    "stream-json",
    "--input-format",
    "stream-json",
    "--verbose",
    "--strict-mcp-config",
    "--no-session-persistence",
    "--settings",
    r#"{"disableAllHooks":true}"#,
];

pub fn usage_question() -> Value {
    json!({ "subtype": "get_usage", "skip_behaviors": true })
}

pub fn usage_limits(answer: &Value) -> Vec<UsageLimit> {
    answer["rate_limits"]["limits"]
        .as_array()
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .filter_map(|limit| {
            let name = match limit["kind"].as_str()? {
                "session" => "Session",
                "weekly_all" => "Weekly",
                kind => limit["scope"]["model"]["display_name"]
                    .as_str()
                    .unwrap_or(kind),
            };
            Some(UsageLimit {
                name: name.to_owned(),
                used_percent: limit["percent"].as_f64()?,
                resets_at: limit["resets_at"]
                    .as_str()
                    .and_then(|time| time.parse::<jiff::Timestamp>().ok())
                    .and_then(|time| u64::try_from(time.as_millisecond()).ok()),
                window_millis: match limit["group"].as_str() {
                    Some("session") => Some(SESSION_MILLIS),
                    Some("weekly") => Some(WEEK_MILLIS),
                    _ => None,
                },
            })
        })
        .collect()
}

pub fn models(initialize: &Value, settings: &Value, settings_per_model: &[Value]) -> Vec<Model> {
    let applied = &settings["applied"];
    let ultracode = applied["ultracodeAvailable"] == true;
    let mut default_claimed = false;
    listed(initialize)
        .enumerate()
        .map(|(index, model)| {
            let id = model["value"].as_str().unwrap_or_default();
            let efforts: Vec<Effort> = model["supportedEffortLevels"]
                .as_array()
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .filter_map(|level| effort_from_cli(level.as_str()?))
                .collect();
            let default_effort = settings_per_model
                .get(index)
                .and_then(|settings| settings["applied"]["effort"].as_str())
                .and_then(effort_from_cli)
                .filter(|effort| efforts.contains(effort));
            let is_default = !default_claimed
                && applied["model"].is_string()
                && applied["model"] == model["resolvedModel"];
            default_claimed |= is_default;

            let mut toggles = Vec::new();
            if ultracode {
                toggles.push(Toggle {
                    id: TOGGLE_ULTRACODE.into(),
                    name: "Ultracode".into(),
                    description: "Lets Claude Code put many agents on one task.".into(),
                });
            }
            if model["supportsFastMode"] == true {
                toggles.push(Toggle {
                    id: TOGGLE_FAST.into(),
                    name: "Fast".into(),
                    description: "Faster replies. May use paid credits.".into(),
                });
            }

            let blurb = model["description"].as_str().unwrap_or_default();
            let (name, description) = match blurb.split_once(" \u{b7} ") {
                Some((name, description)) => (name, description),
                None => (model["displayName"].as_str().unwrap_or(id), blurb),
            };
            Model {
                id: id.to_owned(),
                name: name.to_owned(),
                description: description.to_owned(),
                is_default,
                efforts,
                default_effort,
                toggles,
            }
        })
        .collect()
}

pub fn settings_flag(toggles: &[String]) -> Option<String> {
    let mut settings = serde_json::Map::new();
    for toggle in toggles {
        match toggle.as_str() {
            TOGGLE_ULTRACODE => settings.insert("ultracode".into(), Value::Bool(true)),
            TOGGLE_FAST => settings.insert("fastMode".into(), Value::Bool(true)),
            _ => None,
        };
    }
    (!settings.is_empty()).then(|| Value::Object(settings).to_string())
}

pub fn control_request(request_id: &str, request: Value) -> Value {
    json!({ "type": "control_request", "request_id": request_id, "request": request })
}

pub fn cli_mode(mode: PermissionMode) -> &'static str {
    match mode {
        PermissionMode::Ask => "default",
        PermissionMode::AcceptEdits => "acceptEdits",
        PermissionMode::Auto => "auto",
        PermissionMode::Plan => "plan",
        PermissionMode::FullAccess => "bypassPermissions",
    }
}

fn mode_from_cli(name: &str) -> Option<PermissionMode> {
    match name {
        "default" | "manual" => Some(PermissionMode::Ask),
        "acceptEdits" => Some(PermissionMode::AcceptEdits),
        "auto" => Some(PermissionMode::Auto),
        "bypassPermissions" => Some(PermissionMode::FullAccess),
        _ => None,
    }
}

fn text_block(text: &str) -> Value {
    json!({ "type": "text", "text": text })
}

fn message_content(message: &Message) -> Value {
    let text = text_with_paths(message);
    let mut blocks: Vec<Value> = message
        .images()
        .map(|image| {
            json!({
                "type": "image",
                "source": {
                    "type": "base64",
                    "media_type": image.media_type,
                    "data": BASE64.encode(&image.bytes),
                },
            })
        })
        .collect();
    blocks.extend(message.history.as_deref().map(text_block));
    if blocks.is_empty() {
        return Value::String(text);
    }
    if !text.is_empty() {
        blocks.push(text_block(&text));
    }
    Value::Array(blocks)
}

fn text_with_paths(message: &Message) -> String {
    let mentions = message
        .files()
        .map(|path| format!("@\"{}\"", path.display()));
    let paths: Vec<String> = message.image_notes().into_iter().chain(mentions).collect();
    match (message.text.trim().is_empty(), paths.is_empty()) {
        (_, true) => message.text.clone(),
        (true, false) => paths.join("\n"),
        (false, false) => format!("{}\n\n{}", message.text, paths.join("\n")),
    }
}

const QUESTION_TOOL: &str = "AskUserQuestion";

const STEER_CHECK_ID: &str = "polar-steer-check";

const ASIDE_ID: &str = "polar-aside-";

const MOST_ASIDE_REQUESTS: u32 = 15;

const SHELL_TOOL: &str = "Bash";

const DECLINED_MESSAGE: &str = "The user declined this action.";

#[derive(Debug, Default, PartialEq)]
pub struct Output {
    pub events: Vec<HarnessEvent>,
    pub replies: Vec<Value>,
}

#[derive(Debug)]
pub struct Translator {
    working_dir: PathBuf,
    session_id: Option<String>,
    cursor: Option<String>,
    mode: PermissionMode,
    mode_in_effect: PermissionMode,
    mode_changes_sent: u32,
    model_switches_sent: u32,
    turn_active: bool,
    interrupt_requested: bool,
    interrupts_sent: u32,
    streaming_message: Option<String>,
    blocks_finished: HashMap<String, usize>,
    open: Vec<Item>,
    silent_thinking: HashSet<String>,
    requests: HashMap<String, PendingApproval>,
    questions: HashMap<String, PendingQuestions>,
    declined: HashSet<String>,
    steers: Vec<Steer>,
    held: Option<TurnOutcome>,
    in_the_way: Vec<InTheWay>,
    moving_aside: bool,
    asides_sent: u32,
    background: Vec<BackgroundTask>,
    background_commands: HashMap<String, BackgroundCommand>,
}

#[derive(Debug)]
struct InTheWay {
    tool_use_id: String,
    asked: u32,
}

#[derive(Debug, Default, PartialEq)]
pub struct Aside {
    pub lines: Vec<Value>,
    pub goes_on: bool,
}

#[derive(Debug, Clone)]
struct BackgroundCommand {
    command: String,
    output: Option<PathBuf>,
}

#[derive(Debug)]
struct Steer {
    id: String,
    acknowledged: bool,
}

#[derive(Debug)]
struct PendingApproval {
    tool_use_id: String,
    input: Value,
    suggestions: Vec<Value>,
}

#[derive(Debug)]
struct PendingQuestions {
    input: Value,
    asked: Vec<Asked>,
}

#[derive(Debug)]
struct Asked {
    request_id: String,
    question: String,
    answer: Option<String>,
}

impl PendingQuestions {
    fn unanswered(&self) -> impl Iterator<Item = &str> {
        self.asked
            .iter()
            .filter(|asked| asked.answer.is_none())
            .map(|asked| asked.request_id.as_str())
    }

    fn answered_input(&self) -> Value {
        let answers: serde_json::Map<String, Value> = self
            .asked
            .iter()
            .filter_map(|asked| Some((asked.question.clone(), asked.answer.clone()?.into())))
            .collect();
        let mut input = self.input.clone();
        input["answers"] = Value::Object(answers);
        input
    }
}

impl Translator {
    pub fn new(working_dir: impl Into<PathBuf>, mode: PermissionMode) -> Self {
        Self {
            session_id: None,
            cursor: None,
            working_dir: working_dir.into(),
            mode,
            mode_in_effect: mode,
            mode_changes_sent: 0,
            model_switches_sent: 0,
            turn_active: false,
            interrupt_requested: false,
            interrupts_sent: 0,
            streaming_message: None,
            blocks_finished: HashMap::new(),
            open: Vec::new(),
            silent_thinking: HashSet::new(),
            requests: HashMap::new(),
            questions: HashMap::new(),
            declined: HashSet::new(),
            steers: Vec::new(),
            held: None,
            in_the_way: Vec::new(),
            moving_aside: false,
            asides_sent: 0,
            background: Vec::new(),
            background_commands: HashMap::new(),
        }
    }

    pub fn is_turn_active(&self) -> bool {
        self.turn_active
    }

    pub const INITIALIZE_ID: &str = "polar-init";

    pub fn initialize() -> Value {
        json!({
            "type": "control_request",
            "request_id": Self::INITIALIZE_ID,
            "request": { "subtype": "initialize", "hooks": null },
        })
    }

    pub fn user_message(message: &Message) -> Value {
        json!({
            "type": "user",
            "message": { "role": "user", "content": message_content(message) },
            "parent_tool_use_id": null,
            "session_id": "",
        })
    }

    pub fn resuming(mut self, session: Option<SessionRef>) -> Self {
        self.cursor = session.and_then(|session| session.resume_cursor);
        self
    }

    fn session_updated(&self) -> Option<HarnessEvent> {
        Some(HarnessEvent::SessionUpdated {
            session: SessionRef {
                native_id: self.session_id.clone()?,
                resume_cursor: self.cursor.clone(),
            },
        })
    }

    pub fn stop_background(id: &str) -> Value {
        control_request(
            &format!("polar-stop-{id}"),
            json!({ "subtype": "stop_task", "task_id": id }),
        )
    }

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

    pub fn steer(&mut self, id: &str, message: &Message) -> Result<Value> {
        if !self.turn_active || self.interrupt_requested {
            bail!("Claude Code has no turn that can take a message.");
        }
        self.steers.push(Steer {
            id: id.to_owned(),
            acknowledged: false,
        });
        let mut line = Self::user_message(message);
        line["uuid"] = id.into();
        line["priority"] = "next".into();
        Ok(line)
    }

    pub fn begin_moving_aside(&mut self) -> bool {
        !std::mem::replace(&mut self.moving_aside, true)
    }

    pub fn move_aside(&mut self) -> Aside {
        let is_unread = self.turn_active
            && !self.interrupt_requested
            && self.held.is_none()
            && !self.steers.is_empty();
        if !is_unread {
            self.moving_aside = false;
            return Aside::default();
        }
        let mut lines = Vec::new();
        for call in &mut self.in_the_way {
            if call.asked == MOST_ASIDE_REQUESTS {
                continue;
            }
            call.asked += 1;
            self.asides_sent += 1;
            lines.push(control_request(
                &format!("{ASIDE_ID}{}", self.asides_sent),
                json!({ "subtype": "background_tasks", "tool_use_id": call.tool_use_id }),
            ));
        }
        Aside {
            lines,
            goes_on: true,
        }
    }

    fn handle_lifecycle(&mut self, message: &Value, output: &mut Output) {
        let id = message["command_uuid"].as_str().unwrap_or_default();
        let Some(position) = self.steers.iter().position(|steer| steer.id == id) else {
            return;
        };
        match message["state"].as_str() {
            Some("queued") => self.steers[position].acknowledged = true,
            Some("started" | "completed") => self.take_steer(position, output),
            _ => {
                self.steers.remove(position);
                if self.steers.is_empty()
                    && let Some(outcome) = self.held.take()
                {
                    output.events.extend(self.end_turn(outcome));
                }
            }
        }
    }

    fn take_steer(&mut self, position: usize, output: &mut Output) {
        let Steer { id, .. } = self.steers.remove(position);
        self.held = None;
        output.events.push(HarnessEvent::SteerTaken { id });
    }

    fn handle_control_response(&mut self, message: &Value, output: &mut Output) {
        let answer = &message["response"];
        let mode_change = answer["request_id"]
            .as_str()
            .and_then(|id| id.strip_prefix(MODE_CHANGE_ID)?.parse().ok());
        if mode_change == Some(self.mode_changes_sent) {
            return self.mode_change_answered(answer["subtype"] == "success", output);
        }
        if answer["request_id"] != STEER_CHECK_ID {
            return;
        }
        let Some(outcome) = self.held.clone() else {
            return;
        };
        while let Some(position) = self.steers.iter().position(|steer| !steer.acknowledged) {
            self.take_steer(position, output);
        }
        match self.steers.is_empty() {
            true => output.events.extend(self.end_turn(outcome)),
            false => self.held = Some(outcome),
        }
    }

    pub fn interrupt(&mut self) -> Vec<Value> {
        if !self.turn_active {
            return Vec::new();
        }
        self.interrupt_requested = true;
        self.interrupts_sent += 1;
        let interrupt = self.interrupts_sent;
        let take_back = self.steers.iter().map(|steer| {
            control_request(
                &format!("polar-take-back-{interrupt}-{}", steer.id),
                json!({ "subtype": "cancel_async_message", "message_uuid": steer.id }),
            )
        });
        let stop = control_request(
            &format!("polar-interrupt-{interrupt}"),
            json!({ "subtype": "interrupt" }),
        );
        take_back.chain([stop]).collect()
    }

    pub fn switch_model(&mut self, settings: &RunSettings) -> Vec<Value> {
        self.model_switches_sent += 1;
        let switch = self.model_switches_sent;
        let mut lines = Vec::new();
        if let Some(model) = &settings.model {
            lines.push(control_request(
                &format!("polar-model-{switch}"),
                json!({ "subtype": "set_model", "model": model }),
            ));
        }
        let on = |toggle: &str| settings.toggles.iter().any(|id| id == toggle);
        lines.push(control_request(
            &format!("polar-flags-{switch}"),
            json!({
                "subtype": "apply_flag_settings",
                "settings": {
                    "effortLevel": settings.effort.map(cli_effort),
                    "fastMode": on(TOGGLE_FAST),
                    "ultracode": on(TOGGLE_ULTRACODE),
                },
            }),
        ));
        lines
    }

    fn mode_change_answered(&mut self, was_taken: bool, output: &mut Output) {
        match was_taken {
            true => self.mode_in_effect = self.mode,
            false => {
                let mode = self.mode_in_effect;
                self.mode = mode;
                output
                    .events
                    .push(HarnessEvent::PermissionModeChanged { mode });
            }
        }
    }

    pub fn set_permission_mode(&mut self, mode: PermissionMode) -> Result<Value> {
        if !PERMISSION_MODES.contains(&mode) {
            bail!("Claude Code is not offered that permission mode here.");
        }
        self.mode = mode;
        self.mode_changes_sent += 1;
        Ok(json!({
            "type": "control_request",
            "request_id": format!("{MODE_CHANGE_ID}{}", self.mode_changes_sent),
            "request": { "subtype": "set_permission_mode", "mode": cli_mode(mode) },
        }))
    }

    pub fn respond(
        &mut self,
        request_id: &str,
        response: &Response,
    ) -> Result<(Option<Value>, Vec<HarnessEvent>)> {
        let decision = match response {
            Response::Decision(decision) => decision,
            Response::Answer(answer) => return self.answer(request_id, answer),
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
        Ok((
            Some(control_response(request_id, answer)),
            vec![resolved(request_id)],
        ))
    }

    fn answer(
        &mut self,
        request_id: &str,
        answer: &[String],
    ) -> Result<(Option<Value>, Vec<HarnessEvent>)> {
        let waiting = self.questions.iter_mut().find_map(|(id, pending)| {
            let asked = pending
                .asked
                .iter_mut()
                .find(|asked| asked.request_id == request_id && asked.answer.is_none())?;
            Some((id.clone(), asked))
        });
        let Some((control_id, asked)) = waiting else {
            bail!("That question is no longer waiting for an answer.");
        };
        asked.answer = Some(answer.join(", "));

        let events = vec![resolved(request_id)];
        if self.questions[&control_id].unanswered().next().is_some() {
            return Ok((None, events));
        }
        let line = self.questions.remove(&control_id).map(|pending| {
            control_response(
                &control_id,
                json!({ "behavior": "allow", "updatedInput": pending.answered_input() }),
            )
        });
        Ok((line, events))
    }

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

    pub fn handle_line(&mut self, line: &str) -> Output {
        let mut output = Output::default();
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            return output;
        };
        let from_subagent = message
            .get("parent_tool_use_id")
            .is_some_and(|id| !id.is_null());

        if matches!(message["type"].as_str(), Some("assistant" | "user"))
            && !from_subagent
            && let Some(uuid) = message["uuid"].as_str()
        {
            self.cursor = Some(uuid.to_owned());
        }

        match message["type"].as_str() {
            Some("system") => self.handle_system(&message, &mut output),
            Some("stream_event") if !from_subagent => {
                self.handle_stream_event(&message["event"], &mut output);
            }
            Some("assistant") if !from_subagent => self.handle_assistant(&message, &mut output),
            Some("user") if !from_subagent => self.handle_user(&message, &mut output),
            Some("control_request") => self.handle_control_request(&message, &mut output),
            Some("control_cancel_request") => {
                let request_id = message["request_id"].as_str().unwrap_or_default();
                if self.requests.remove(request_id).is_some() {
                    output.events.push(resolved(request_id));
                }
                if let Some(pending) = self.questions.remove(request_id) {
                    output.events.extend(pending.unanswered().map(resolved));
                }
            }
            Some("command_lifecycle") => self.handle_lifecycle(&message, &mut output),
            Some("control_response") => self.handle_control_response(&message, &mut output),
            Some("result") => self.handle_result(&message, &mut output),
            _ => {}
        }
        output
    }

    fn handle_system(&mut self, message: &Value, output: &mut Output) {
        if message["subtype"] == "background_tasks_changed"
            && let Some(tasks) = message["tasks"].as_array()
        {
            self.background = tasks.iter().filter_map(background_task).collect();
            let listed = &self.background;
            self.background_commands
                .retain(|id, _| listed.iter().any(|task| task.id == *id));
            output.events.push(self.background_changed());
        }
        if message["subtype"] == "task_notification"
            && let Some(id) = message["task_id"].as_str()
            && let Some(outcome) = background_outcome(&message["status"])
            && let Some(index) = self.background.iter().position(|task| task.id == id)
        {
            self.background.remove(index);
            output.events.push(HarnessEvent::BackgroundEnded {
                id: id.to_owned(),
                outcome,
            });
        }
        if message["subtype"] == "init"
            && let Some(session_id) = message["session_id"].as_str()
        {
            self.session_id = Some(session_id.to_owned());
            output.events.extend(self.session_updated());
            if let Some(mode) = message["permissionMode"].as_str().and_then(mode_from_cli) {
                self.mode_in_effect = mode;
                if mode != self.mode {
                    self.mode = mode;
                    output
                        .events
                        .push(HarnessEvent::PermissionModeChanged { mode });
                }
            }
        }
    }

    fn handle_stream_event(&mut self, event: &Value, output: &mut Output) {
        match event["type"].as_str() {
            Some("message_start") => {
                self.streaming_message = event["message"]["id"].as_str().map(str::to_owned);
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
                    if name == plan_tool() {
                        let plan = plan_from_call(&block["input"]).ok();
                        let changed = plan.map(|steps| HarnessEvent::PlanChanged { steps });
                        output.events.extend(changed);
                        continue;
                    }
                    let item = Item {
                        id: tool_use_id.to_owned(),
                        kind: ItemKind::ToolCall {
                            name: name.to_owned(),
                            input: self.summarize_input(&block["input"]),
                            description: description_from_input(name, &block["input"]),
                            output: None,
                            status: ToolStatus::Running,
                            changes: self.changes_from_input(name, &block["input"]),
                            images: Vec::new(),
                        },
                    };
                    let waits_for_it = name == SHELL_TOOL
                        && message["parent_tool_use_id"].is_null()
                        && block["input"]["run_in_background"] != true;
                    if waits_for_it {
                        self.in_the_way.push(InTheWay {
                            tool_use_id: tool_use_id.to_owned(),
                            asked: 0,
                        });
                    }
                    self.open.push(item.clone());
                    output.events.push(HarnessEvent::ItemStarted { item });
                }
                _ => {}
            }
        }
    }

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
                if *status != ToolStatus::Denied && !result_text.is_empty() {
                    *output = Some(result_text);
                }
                *images = result_images(&block["content"]);
                if *status == ToolStatus::Succeeded
                    && blocks.len() == 1
                    && let [change] = changes.as_mut_slice()
                    && let Some(diff) = patch_diff(&message["tool_use_result"]["structuredPatch"])
                {
                    change.diff = diff;
                }
            }
            let command = match &item.kind {
                ItemKind::ToolCall { input, .. } => Some(input.clone()),
                _ => None,
            };
            output.events.push(HarnessEvent::ItemCompleted { item });
            if let Some(command) = command {
                self.learn_background_command(command, &message["tool_use_result"], output);
            }
        }
    }

    fn learn_background_command(&mut self, command: String, result: &Value, output: &mut Output) {
        let Some(id) = result["backgroundTaskId"].as_str() else {
            return;
        };
        let path = result["backgroundOutputPath"].as_str().map(PathBuf::from);
        let command = BackgroundCommand {
            command,
            output: path.filter(|path| path.is_absolute()),
        };
        self.background_commands.insert(id.to_owned(), command);
        if self.background.iter().any(|task| task.id == id) {
            output.events.push(self.background_changed());
        }
    }

    fn background_changed(&self) -> HarnessEvent {
        let tasks = self.background.iter().map(|task| {
            let known = self.background_commands.get(&task.id);
            BackgroundTask {
                command: known.map(|known| known.command.clone()),
                output: known.and_then(|known| known.output.clone()),
                ..task.clone()
            }
        });
        HarnessEvent::BackgroundChanged {
            tasks: tasks.collect(),
        }
    }

    fn handle_control_request(&mut self, message: &Value, output: &mut Output) {
        let Some(request_id) = message["request_id"].as_str() else {
            return;
        };
        let request = &message["request"];
        if request["subtype"] != "can_use_tool" {
            output.replies.push(json!({
                "type": "control_response",
                "response": {
                    "subtype": "error",
                    "request_id": request_id,
                    "error": "Polar Code does not support this request.",
                },
            }));
            return;
        }

        let tool_use_id = request["tool_use_id"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if request["tool_name"] == QUESTION_TOOL
            && self.ask(request_id, &tool_use_id, &request["input"], output)
        {
            return;
        }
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

    fn ask(
        &mut self,
        control_id: &str,
        tool_use_id: &str,
        input: &Value,
        output: &mut Output,
    ) -> bool {
        let questions: Vec<&Value> = input["questions"]
            .as_array()
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .filter(|question| question["question"].is_string())
            .collect();
        if questions.is_empty() {
            return false;
        }
        output.events.extend(self.start_turn_if_needed());
        let item_id = self
            .open
            .iter()
            .any(|item| item.id == tool_use_id)
            .then(|| tool_use_id.to_owned());
        let mut asked = Vec::new();
        for (index, question) in questions.into_iter().enumerate() {
            let request_id = format!("{control_id}/{index}");
            let prompt = question["question"].as_str().unwrap_or_default();
            let choices: Vec<Choice> = question["options"]
                .as_array()
                .map_or(&[][..], Vec::as_slice)
                .iter()
                .filter_map(|option| {
                    Some(Choice::new(
                        option["label"].as_str()?,
                        option["description"].as_str().unwrap_or_default(),
                    ))
                })
                .collect();
            output.events.push(HarnessEvent::RequestOpened {
                request: Request {
                    id: request_id.clone(),
                    item_id: item_id.clone(),
                    kind: RequestKind::Question {
                        prompt: prompt.to_owned(),
                        several: question["multiSelect"] == true && !choices.is_empty(),
                        choices,
                        typed: true,
                    },
                },
            });
            asked.push(Asked {
                request_id,
                question: prompt.to_owned(),
                answer: None,
            });
        }
        self.questions.insert(
            control_id.to_owned(),
            PendingQuestions {
                input: input.clone(),
                asked,
            },
        );
        true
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
        if self.steers.is_empty() {
            output.events.extend(self.end_turn(outcome));
            return;
        }
        output.events.extend(self.settle());
        self.held = Some(outcome);
        if self.steers.iter().any(|steer| !steer.acknowledged) {
            output.replies.push(control_request(
                STEER_CHECK_ID,
                json!({ "subtype": "get_settings" }),
            ));
        }
    }

    fn settle(&mut self) -> Vec<HarnessEvent> {
        let mut events = Vec::new();
        for (request_id, _) in self.requests.drain() {
            events.push(HarnessEvent::RequestResolved { request_id });
        }
        for (_, pending) in self.questions.drain() {
            events.extend(pending.unanswered().map(resolved));
        }
        for mut item in self.open.drain(..) {
            if let ItemKind::ToolCall { status, .. } = &mut item.kind {
                *status = ToolStatus::Cancelled;
            }
            events.push(HarnessEvent::ItemCompleted { item });
        }
        events
    }

    fn end_turn(&mut self, outcome: TurnOutcome) -> Vec<HarnessEvent> {
        let mut events = match outcome {
            TurnOutcome::Completed => self.settle(),
            _ => Vec::new(),
        };
        self.steers.clear();
        self.held = None;
        self.in_the_way.clear();
        self.requests.clear();
        self.questions.clear();
        self.open.clear();
        self.silent_thinking.clear();
        self.declined.clear();
        self.blocks_finished.clear();
        self.streaming_message = None;
        self.turn_active = false;
        self.interrupt_requested = false;
        if self.cursor.is_some() {
            events.extend(self.session_updated());
        }
        events.push(HarnessEvent::TurnEnded { outcome });
        events
    }

    fn take_open(&mut self, id: &str) -> Option<Item> {
        self.in_the_way.retain(|call| call.tool_use_id != id);
        let position = self.open.iter().position(|item| item.id == id)?;
        Some(self.open.remove(position))
    }

    fn summarize_input(&self, input: &Value) -> String {
        for key in SUMMARY_KEYS {
            if let Some(value) = input[key].as_str() {
                return self.shorten_path(value).to_owned();
            }
        }
        if let Some(question) = input["questions"][0]["question"].as_str() {
            return question.to_owned();
        }
        match input.as_object() {
            Some(fields) if !fields.is_empty() => input.to_string(),
            _ => String::new(),
        }
    }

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

    fn shorten_path<'a>(&self, value: &'a str) -> &'a str {
        Path::new(value)
            .strip_prefix(&self.working_dir)
            .ok()
            .and_then(Path::to_str)
            .filter(|relative| !relative.is_empty())
            .unwrap_or(value)
    }
}

fn background_task(task: &Value) -> Option<BackgroundTask> {
    let id = task["task_id"].as_str().filter(|id| !id.is_empty())?;
    let description = task["description"].as_str().unwrap_or_default();
    let label = description.split_whitespace().collect::<Vec<_>>().join(" ");
    Some(BackgroundTask {
        id: id.to_owned(),
        label: match label.is_empty() {
            true => "Background task".to_owned(),
            false => label,
        },
        ..BackgroundTask::default()
    })
}

fn background_outcome(status: &Value) -> Option<BackgroundOutcome> {
    match status.as_str()? {
        "completed" => Some(BackgroundOutcome::Completed),
        "failed" => Some(BackgroundOutcome::Failed),
        "stopped" | "killed" => Some(BackgroundOutcome::Stopped),
        _ => None,
    }
}

fn control_response(request_id: &str, response: Value) -> Value {
    json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": request_id,
            "response": response,
        },
    })
}

fn resolved(request_id: &str) -> HarnessEvent {
    HarnessEvent::RequestResolved {
        request_id: request_id.to_owned(),
    }
}

fn block_item_id(message_id: &str, index: usize) -> String {
    format!("{message_id}/{index}")
}

fn description_from_input(tool: &str, input: &Value) -> Option<String> {
    if tool.starts_with("mcp__") {
        return None;
    }
    input["description"].as_str().map(str::to_owned)
}

fn prefixed(prefix: char, text: &str) -> Vec<String> {
    text.lines().map(|line| format!("{prefix}{line}")).collect()
}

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
            if line.starts_with([' ', '+', '-']) {
                lines.push(line.to_owned());
            }
        }
    }
    Some(lines.join("\n"))
}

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
