use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use polar_core::{
    APP_TOOL_SERVER, Choice, Decision, Effort, FileChange, HarnessEvent, Image, Item, ItemKind,
    Message, Model, ModelChoice, PermissionMode, Request, RequestKind, Response, RunSettings,
    SessionOptions, SessionRef, Toggle, ToolKind, ToolServer, ToolStatus, TurnOutcome,
};
use polar_json_rpc::{
    Incoming, Output, Protocol, error_text, failure, notification, request, response,
};
use serde_json::{Map, Value, json};

pub const PERMISSION_MODES: [PermissionMode; 4] = [
    PermissionMode::Ask,
    PermissionMode::AcceptEdits,
    PermissionMode::Auto,
    PermissionMode::FullAccess,
];

const COMMAND: &str = "Command";
const READ: &str = "Read";
const SEARCH: &str = "Search";
const LIST: &str = "List";
const EDIT: &str = "Edit";
const WEB_SEARCH: &str = "Web search";
const VIEW_IMAGE: &str = "View image";
const AGENT: &str = "Agent";

pub fn title_model() -> ModelChoice {
    ModelChoice {
        model: "gpt-6-luna".into(),
        effort: Some(Effort::Low),
    }
}

pub fn tool_kind(tool_name: &str) -> ToolKind {
    let browser_tools = format!("mcp__{APP_TOOL_SERVER}__browser_");
    match tool_name {
        COMMAND => ToolKind::Command,
        READ | VIEW_IMAGE => ToolKind::Read,
        SEARCH | LIST => ToolKind::Search,
        EDIT => ToolKind::Edit,
        WEB_SEARCH => ToolKind::Web,
        name if name.starts_with(&browser_tools) => ToolKind::Web,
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

pub fn initialize_params() -> Value {
    json!({
        "clientInfo": {
            "name": "polar_code",
            "title": "Polar Code",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "capabilities": { "experimentalApi": false, "requestAttestation": false },
    })
}

pub fn models(entries: &[Value], config: &Value) -> Vec<Model> {
    let configured = config["model"].as_str();
    let configured_effort = config["model_reasoning_effort"]
        .as_str()
        .and_then(effort_from_cli);
    let is_listed = entries
        .iter()
        .any(|entry| configured.is_some() && entry["model"].as_str() == configured);
    let mut models: Vec<Model> = entries
        .iter()
        .filter_map(|entry| {
            let id = entry["model"].as_str()?;
            let is_default = match is_listed {
                true => configured == Some(id),
                false => configured.is_none() && entry["isDefault"] == true,
            };
            let efforts: Vec<Effort> = list(&entry["supportedReasoningEfforts"])
                .filter_map(|level| effort_from_cli(level["reasoningEffort"].as_str()?))
                .collect();
            let default_effort = configured_effort
                .or_else(|| effort_from_cli(entry["defaultReasoningEffort"].as_str()?))
                .filter(|effort| efforts.contains(effort));
            Some(Model {
                id: id.to_owned(),
                name: text(&entry["displayName"]).to_owned(),
                description: text(&entry["description"]).to_owned(),
                is_default,
                efforts,
                default_effort,
                toggles: list(&entry["serviceTiers"])
                    .filter_map(|tier| {
                        Some(Toggle {
                            id: tier["id"].as_str()?.to_owned(),
                            name: text(&tier["name"]).to_owned(),
                            description: text(&tier["description"]).to_owned(),
                        })
                    })
                    .collect(),
            })
        })
        .collect();
    if let Some(id) = configured.filter(|_| !is_listed) {
        models.insert(
            0,
            Model {
                id: id.to_owned(),
                name: id.to_owned(),
                description: "Set in Codex's own settings.".into(),
                is_default: true,
                efforts: Vec::new(),
                default_effort: None,
                toggles: Vec::new(),
            },
        );
    }
    models
}

pub fn text_input(text: &str) -> Value {
    json!({ "type": "text", "text": text, "text_elements": [] })
}

fn message_input(message: &Message) -> Vec<Value> {
    let mut input: Vec<Value> = message
        .images()
        .map(|image| {
            let data = BASE64.encode(&image.bytes);
            json!({ "type": "image", "url": format!("data:{};base64,{data}", image.media_type) })
        })
        .collect();
    let originals = message.images().enumerate().filter_map(|(index, image)| {
        let path = image.original.as_ref()?;
        Some(format!(
            "Attached image {} is {}",
            index + 1,
            path.display()
        ))
    });
    let files = message
        .files()
        .map(|path| format!("Attached: {}", path.display()));
    let paths: Vec<String> = originals.chain(files).collect();
    let text = [message.text.trim_end(), &paths.join("\n")]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    input.extend(message.history.as_deref().map(text_input));
    if !text.is_empty() {
        input.push(text_input(&text));
    }
    input
}

fn permissions(mode: PermissionMode) -> (&'static str, &'static str, Value) {
    let read_only = json!({ "type": "readOnly", "networkAccess": false });
    let folder = json!({
        "type": "workspaceWrite",
        "writableRoots": [],
        "networkAccess": false,
        "excludeTmpdirEnvVar": false,
        "excludeSlashTmp": false,
    });
    match mode {
        PermissionMode::Ask | PermissionMode::Plan => ("on-request", "user", read_only),
        PermissionMode::AcceptEdits => ("on-request", "user", folder),
        PermissionMode::Auto => ("on-request", "auto_review", folder),
        PermissionMode::FullAccess => ("never", "user", json!({ "type": "dangerFullAccess" })),
    }
}

fn tools_config(tools: &ToolServer) -> Value {
    let mut config = Map::new();
    config.insert(
        format!("mcp_servers.{}", tools.name),
        json!({ "command": tools.command, "args": tools.args }),
    );
    Value::Object(config)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Call {
    Initialize,
    OpenThread,
    StartTurn,
    Steer,
    Interrupt,
}

#[derive(Debug)]
enum Asked {
    Command { amendment: Option<Value> },
    Edit,
    Tool,
    Permissions { wanted: Value },
}

#[derive(Debug)]
struct Pending {
    rpc_id: Value,
    asked: Asked,
}

#[derive(Debug)]
struct PendingAnswers {
    rpc_id: Value,
    answers: Vec<(String, String, Option<Vec<String>>)>,
}

#[derive(Debug)]
struct Open {
    item: Item,
    sections: u64,
}

pub struct Codex {
    working_dir: PathBuf,
    mode: PermissionMode,
    settings: RunSettings,
    tier_sent: bool,
    resume: Option<String>,
    tools: Option<ToolServer>,
    calls: u64,
    waiting: HashMap<u64, Call>,
    thread_id: Option<String>,
    unopened: Option<String>,
    queued: Option<Vec<Value>>,
    turn_active: bool,
    turn_id: Option<String>,
    interrupt_requested: bool,
    open: Vec<Open>,
    requests: HashMap<String, Pending>,
    questions: Vec<PendingAnswers>,
    steers: HashSet<String>,
    unsent_steers: Vec<(String, Vec<Value>)>,
    cut_short: HashSet<String>,
}

impl Codex {
    pub fn new(options: SessionOptions) -> Self {
        Self {
            working_dir: options.working_dir,
            mode: options.permission_mode,
            settings: RunSettings {
                model: options.model,
                effort: options.effort,
                toggles: options.toggles,
            },
            tier_sent: false,
            resume: options.resume.map(|session| session.native_id),
            tools: options.tools,
            calls: 0,
            waiting: HashMap::new(),
            thread_id: None,
            unopened: None,
            queued: None,
            turn_active: false,
            turn_id: None,
            interrupt_requested: false,
            open: Vec::new(),
            requests: HashMap::new(),
            questions: Vec::new(),
            steers: HashSet::new(),
            unsent_steers: Vec::new(),
            cut_short: HashSet::new(),
        }
    }

    pub fn is_turn_active(&self) -> bool {
        self.turn_active
    }

    fn call(&mut self, call: Call, method: &str, params: Value) -> Value {
        self.calls += 1;
        self.waiting.insert(self.calls, call);
        request(self.calls, method, params)
    }

    pub fn send(&mut self, message: &Message) -> Output {
        self.interrupt_requested = false;
        let mut output = Output::events(self.start_turn_if_needed());
        if let Some(reason) = self.unopened.clone() {
            output.events.extend(self.fail_turn(reason));
            return output;
        }
        let input = message_input(message);
        match self.thread_id.is_some() {
            true => output.messages.push(self.start_turn(input)),
            false => self.queued = Some(input),
        }
        output
    }

    fn start_turn(&mut self, input: Vec<Value>) -> Value {
        let (approvals, reviewer, sandbox) = permissions(self.mode);
        let mut params = json!({
            "threadId": self.thread_id,
            "input": input,
            "summary": "auto",
            "approvalPolicy": approvals,
            "approvalsReviewer": reviewer,
            "sandboxPolicy": sandbox,
        });
        if let Some(model) = &self.settings.model {
            params["model"] = json!(model);
        }
        if let Some(effort) = self.settings.effort {
            params["effort"] = json!(cli_effort(effort));
        }
        let tier = self.settings.toggles.first();
        if tier.is_some() || self.tier_sent {
            params["serviceTier"] = json!(tier);
            self.tier_sent = true;
        }
        self.call(Call::StartTurn, "turn/start", params)
    }

    pub fn steer(&mut self, id: &str, message: &Message) -> Result<Output> {
        if !self.turn_active || self.interrupt_requested {
            bail!("Codex has no turn that can take a message.");
        }
        self.steers.insert(id.to_owned());
        self.unsent_steers
            .push((id.to_owned(), message_input(message)));
        Ok(self.send_steers())
    }

    fn send_steers(&mut self) -> Output {
        let mut output = Output::default();
        let Some(turn_id) = self.turn_id.clone() else {
            return output;
        };
        for (id, input) in std::mem::take(&mut self.unsent_steers) {
            let params = json!({
                "threadId": self.thread_id,
                "expectedTurnId": turn_id,
                "clientUserMessageId": id,
                "input": input,
            });
            output
                .messages
                .push(self.call(Call::Steer, "turn/steer", params));
        }
        output
    }

    fn take_steer(&mut self, item: &Value) -> Vec<HarnessEvent> {
        let Some(id) = item["clientId"].as_str() else {
            return Vec::new();
        };
        if !self.steers.remove(id) {
            return Vec::new();
        }
        let (cut_short, open) = std::mem::take(&mut self.open)
            .into_iter()
            .partition(|open: &Open| open.item.kind.streaming_text().is_some());
        self.open = open;
        let mut events = Vec::new();
        for Open { item, .. } in cut_short {
            self.cut_short.insert(item.id.clone());
            events.push(HarnessEvent::ItemCompleted { item });
        }
        events.push(HarnessEvent::SteerTaken { id: id.to_owned() });
        events
    }

    pub fn interrupt(&mut self) -> Output {
        if !self.turn_active || self.interrupt_requested {
            return Output::default();
        }
        self.interrupt_requested = true;
        if self.queued.take().is_some() {
            return Output::events(self.end_turn(TurnOutcome::Interrupted));
        }
        self.interrupt_running_turn()
    }

    fn interrupt_running_turn(&mut self) -> Output {
        let Some(turn_id) = self.turn_id.clone() else {
            return Output::default();
        };
        let params = json!({ "threadId": self.thread_id, "turnId": turn_id });
        Output::message(self.call(Call::Interrupt, "turn/interrupt", params))
    }

    pub fn set_permission_mode(&mut self, mode: PermissionMode) -> Result<Output> {
        if !PERMISSION_MODES.contains(&mode) {
            bail!("Codex is not offered that permission mode here.");
        }
        self.mode = mode;
        Ok(Output::default())
    }

    pub fn switch_model(&mut self, settings: &RunSettings) -> Output {
        self.settings = settings.clone();
        Output::default()
    }

    pub fn respond(&mut self, request_id: &str, answer: &Response) -> Result<Output> {
        let decision = match answer {
            Response::Decision(decision) => *decision,
            Response::Answer(answer) => return self.answer(request_id, answer),
        };
        let Some(pending) = self.requests.remove(request_id) else {
            bail!("That request is no longer waiting for an answer.");
        };
        let persist = match decision {
            Decision::AcceptForSession => Some("session"),
            Decision::AcceptAlways => Some("always"),
            Decision::Accept | Decision::Decline => None,
        };
        let accepted = decision != Decision::Decline;
        let result = match pending.asked {
            Asked::Command {
                amendment: Some(amendment),
            } if decision == Decision::AcceptAlways => json!({ "decision": amendment }),
            Asked::Command { .. } | Asked::Edit => json!({
                "decision": match decision {
                    Decision::Accept => "accept",
                    Decision::AcceptForSession | Decision::AcceptAlways => "acceptForSession",
                    Decision::Decline => "decline",
                },
            }),
            Asked::Tool => json!({
                "action": if accepted { "accept" } else { "decline" },
                "content": null,
                "_meta": persist.map(|persist| json!({ "persist": persist })),
            }),
            Asked::Permissions { wanted } => json!({
                "permissions": if accepted { wanted } else { json!({}) },
                "scope": if persist.is_some() { "session" } else { "turn" },
            }),
        };
        Ok(Output {
            events: vec![resolved(request_id)],
            messages: vec![response(pending.rpc_id, result)],
        })
    }

    fn answer(&mut self, request_id: &str, answer: &[String]) -> Result<Output> {
        let found = self
            .questions
            .iter_mut()
            .enumerate()
            .find_map(|(index, pending)| {
                let (_, _, given) = pending
                    .answers
                    .iter_mut()
                    .find(|(id, _, given)| id == request_id && given.is_none())?;
                *given = Some(answer.to_vec());
                Some(index)
            });
        let Some(index) = found else {
            bail!("That question is no longer waiting for an answer.");
        };
        let mut output = Output::events(vec![resolved(request_id)]);
        let is_complete = self.questions[index]
            .answers
            .iter()
            .all(|(_, _, given)| given.is_some());
        if is_complete {
            let pending = self.questions.remove(index);
            let answers: Map<String, Value> = pending
                .answers
                .into_iter()
                .map(|(_, question, given)| (question, json!({ "answers": given })))
                .collect();
            output
                .messages
                .push(response(pending.rpc_id, json!({ "answers": answers })));
        }
        Ok(output)
    }

    fn start_turn_if_needed(&mut self) -> Vec<HarnessEvent> {
        if self.turn_active {
            return Vec::new();
        }
        self.turn_active = true;
        vec![HarnessEvent::TurnStarted]
    }

    fn fail_turn(&mut self, message: String) -> Vec<HarnessEvent> {
        match self.turn_active {
            true => self.end_turn(TurnOutcome::Failed { message }),
            false => Vec::new(),
        }
    }

    fn end_turn(&mut self, outcome: TurnOutcome) -> Vec<HarnessEvent> {
        let mut events = Vec::new();
        if outcome == TurnOutcome::Completed {
            events.extend(self.requests.keys().map(|id| resolved(id)));
            events.extend(self.questions.iter().flat_map(unanswered));
            for Open { mut item, .. } in self.open.drain(..) {
                if let ItemKind::ToolCall { status, .. } = &mut item.kind {
                    *status = ToolStatus::Cancelled;
                }
                events.push(HarnessEvent::ItemCompleted { item });
            }
        }
        self.requests.clear();
        self.questions.clear();
        self.open.clear();
        self.steers.clear();
        self.unsent_steers.clear();
        self.cut_short.clear();
        self.queued = None;
        self.turn_id = None;
        self.turn_active = false;
        self.interrupt_requested = false;
        events.push(HarnessEvent::TurnEnded { outcome });
        events
    }

    fn answered(&mut self, id: &Value, result: Result<Value, Value>) -> Output {
        let Some(call) = id.as_u64().and_then(|id| self.waiting.remove(&id)) else {
            return Output::default();
        };
        match (call, result) {
            (Call::Initialize, Ok(_)) => self.open_thread(),
            (Call::OpenThread, Ok(result)) => self.thread_opened(&result["thread"]["id"]),
            (Call::Initialize | Call::OpenThread, Err(error)) => {
                let reason = format!("Codex could not open the chat: {}", error_text(&error));
                self.unopened = Some(reason.clone());
                Output::events(self.fail_turn(reason))
            }
            (Call::StartTurn, Ok(result)) => self.turn_began(&result["turn"]["id"]),
            (Call::StartTurn, Err(error)) => Output::events(self.fail_turn(error_text(&error))),
            (Call::Steer | Call::Interrupt, _) => Output::default(),
        }
    }

    fn open_thread(&mut self) -> Output {
        let mut params = json!({ "cwd": self.working_dir });
        if let Some(model) = &self.settings.model {
            params["model"] = json!(model);
        }
        if let Some(tools) = &self.tools {
            params["config"] = tools_config(tools);
        }
        let method = match &self.resume {
            Some(thread_id) => {
                params["threadId"] = json!(thread_id);
                "thread/resume"
            }
            None => "thread/start",
        };
        Output {
            events: Vec::new(),
            messages: vec![
                notification("initialized", json!({})),
                self.call(Call::OpenThread, method, params),
            ],
        }
    }

    fn thread_opened(&mut self, id: &Value) -> Output {
        let id = text(id).to_owned();
        self.thread_id = Some(id.clone());
        let mut output = Output::events(vec![HarnessEvent::SessionUpdated {
            session: SessionRef {
                native_id: id,
                resume_cursor: None,
            },
        }]);
        if let Some(input) = self.queued.take() {
            output.messages.push(self.start_turn(input));
        }
        output
    }

    fn turn_began(&mut self, id: &Value) -> Output {
        if !self.turn_active || self.turn_id.is_some() {
            return Output::default();
        }
        self.turn_id = id.as_str().map(str::to_owned);
        match self.interrupt_requested {
            true => self.interrupt_running_turn(),
            false => self.send_steers(),
        }
    }

    fn notified(&mut self, method: &str, params: &Value) -> Output {
        if params["threadId"].as_str() != self.thread_id.as_deref() {
            return Output::default();
        }
        match method {
            "turn/started" => {
                let mut output = Output::events(self.start_turn_if_needed());
                output.extend(self.turn_began(&params["turn"]["id"]));
                output
            }
            "turn/completed" => Output::events(self.turn_completed(&params["turn"])),
            "item/started" => Output::events(self.item_started(&params["turnId"], &params["item"])),
            "item/completed" => {
                Output::events(self.item_completed(&params["turnId"], &params["item"]))
            }
            "item/agentMessage/delta" => Output::events(self.stream(params, false)),
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                Output::events(self.stream(params, true))
            }
            "serverRequest/resolved" => {
                Output::events(self.resolved_elsewhere(&params["requestId"]))
            }
            _ => Output::default(),
        }
    }

    fn turn_completed(&mut self, turn: &Value) -> Vec<HarnessEvent> {
        let is_ours = self.turn_id.is_none() || self.turn_id.as_deref() == turn["id"].as_str();
        if !self.turn_active || !is_ours {
            return Vec::new();
        }
        self.end_turn(match turn["status"].as_str() {
            Some("completed") => TurnOutcome::Completed,
            Some("interrupted") => TurnOutcome::Interrupted,
            _ => TurnOutcome::Failed {
                message: failure_message(&turn["error"]),
            },
        })
    }

    fn stream(&mut self, params: &Value, thinking: bool) -> Vec<HarnessEvent> {
        let delta = text(&params["delta"]);
        if delta.is_empty() || !self.turn_active {
            return Vec::new();
        }
        let id = scoped(&params["turnId"], &params["itemId"]);
        if self.cut_short.contains(&id) {
            return Vec::new();
        }
        let section = params["summaryIndex"].as_u64().unwrap_or(0);
        let mut events = Vec::new();
        let position = match self.open.iter().position(|open| open.item.id == id) {
            Some(position) => position,
            None => {
                let text = String::new();
                let item = Item {
                    id: id.clone(),
                    kind: match thinking {
                        true => ItemKind::Reasoning { text },
                        false => ItemKind::AssistantMessage { text },
                    },
                };
                events.push(HarnessEvent::ItemStarted { item: item.clone() });
                self.open.push(Open {
                    item,
                    sections: section,
                });
                self.open.len() - 1
            }
        };
        let open = &mut self.open[position];
        let delta = match section > open.sections {
            true => format!("\n\n{delta}"),
            false => delta.to_owned(),
        };
        open.sections = section;
        if let Some(streamed) = open.item.kind.streaming_text_mut() {
            streamed.push_str(&delta);
            events.push(HarnessEvent::TextDelta { item_id: id, delta });
        }
        events
    }

    fn item_started(&mut self, turn_id: &Value, item: &Value) -> Vec<HarnessEvent> {
        if item["type"] == "userMessage" {
            return self.take_steer(item);
        }
        let Some(kind) = self.tool_call(item) else {
            return Vec::new();
        };
        let item = Item {
            id: scoped(turn_id, &item["id"]),
            kind,
        };
        let mut events = self.start_turn_if_needed();
        self.open.push(Open {
            item: item.clone(),
            sections: 0,
        });
        events.push(HarnessEvent::ItemStarted { item });
        events
    }

    fn item_completed(&mut self, turn_id: &Value, item: &Value) -> Vec<HarnessEvent> {
        if !self.turn_active {
            return Vec::new();
        }
        let id = scoped(turn_id, &item["id"]);
        if self.cut_short.contains(&id) {
            return Vec::new();
        }
        let streamed = self
            .open
            .iter()
            .position(|open| open.item.id == id)
            .map(|position| self.open.remove(position).item.kind);
        let kind = match item["type"].as_str() {
            Some("agentMessage" | "reasoning") => match (streamed, finished_text(item)) {
                (Some(streamed), _) => streamed,
                (None, Some(kind)) => kind,
                (None, None) => return Vec::new(),
            },
            _ => match self.tool_call(item) {
                Some(kind) => kind,
                None => return Vec::new(),
            },
        };
        vec![HarnessEvent::ItemCompleted {
            item: Item { id, kind },
        }]
    }

    fn tool_call(&self, item: &Value) -> Option<ItemKind> {
        let mut output = None;
        let mut changes = Vec::new();
        let mut images = Vec::new();
        let (name, input) = match item["type"].as_str()? {
            "commandExecution" => {
                output = item["aggregatedOutput"]
                    .as_str()
                    .filter(|text| !text.is_empty())
                    .map(str::to_owned);
                self.command(item)
            }
            "fileChange" => {
                changes = list(&item["changes"])
                    .map(|change| self.file_change(change))
                    .collect();
                let paths: Vec<&str> = changes.iter().map(|change| change.path.as_str()).collect();
                (EDIT.to_owned(), paths.join(", "))
            }
            "mcpToolCall" => {
                let content = &item["result"]["content"];
                output = match item["error"]["message"].as_str() {
                    Some(error) => Some(error.to_owned()),
                    None => tool_text(content),
                };
                images = tool_images(content);
                (
                    format!("mcp__{}__{}", text(&item["server"]), text(&item["tool"])),
                    arguments(&item["arguments"]),
                )
            }
            "webSearch" => (WEB_SEARCH.to_owned(), text(&item["query"]).to_owned()),
            "imageView" => (
                VIEW_IMAGE.to_owned(),
                self.shorten_path(text(&item["path"])).to_owned(),
            ),
            "collabAgentToolCall" => (AGENT.to_owned(), text(&item["prompt"]).to_owned()),
            _ => return None,
        };
        Some(ItemKind::ToolCall {
            name,
            input,
            description: None,
            output,
            status: match item["status"].as_str() {
                Some("inProgress") => ToolStatus::Running,
                Some("failed") => ToolStatus::Failed,
                Some("declined") => ToolStatus::Denied,
                _ => ToolStatus::Succeeded,
            },
            changes,
            images,
        })
    }

    fn command(&self, item: &Value) -> (String, String) {
        let actions: Vec<&Value> = list(&item["commandActions"]).collect();
        let all = |kind: &str| actions.iter().all(|action| action["type"] == kind);
        let name = match actions.is_empty() {
            true => COMMAND,
            false if all("read") => READ,
            false if all("search") => SEARCH,
            false if all("listFiles") => LIST,
            false => COMMAND,
        };
        let input = match &actions[..] {
            [action] if name == READ => match action["path"].as_str() {
                Some(path) => self.shorten_path(path),
                None => text(&action["command"]),
            },
            [action] => text(&action["command"]),
            _ => text(&item["command"]),
        };
        (name.to_owned(), input.to_owned())
    }

    fn file_change(&self, change: &Value) -> FileChange {
        let diff = text(&change["diff"]);
        let lines: Vec<String> = match change["kind"]["type"].as_str() {
            Some("add") => diff.lines().map(|line| format!("+{line}")).collect(),
            Some("delete") => diff.lines().map(|line| format!("-{line}")).collect(),
            _ => diff
                .lines()
                .filter(|line| line.starts_with([' ', '+', '-']) || line.starts_with("@@"))
                .map(str::to_owned)
                .collect(),
        };
        FileChange {
            path: self.shorten_path(text(&change["path"])).to_owned(),
            diff: lines.join("\n"),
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

    fn requested(&mut self, id: Value, method: &str, params: &Value) -> Output {
        let item = scoped(&params["turnId"], &params["itemId"]);
        let mut item_id = self.open_item(|open| open.item.id == item);
        let (asked, title, detail, options) = match method {
            "item/tool/requestUserInput" => return self.ask(id, params, item_id),
            "item/commandExecution/requestApproval" => {
                let amendment = list(&params["availableDecisions"])
                    .find(|decision| decision["acceptWithExecpolicyAmendment"].is_object())
                    .cloned();
                let for_session =
                    list(&params["availableDecisions"]).any(|choice| choice == "acceptForSession");
                let host = params["networkApprovalContext"]["host"].as_str();
                let mut options = vec![Decision::Accept];
                if for_session {
                    options.push(Decision::AcceptForSession);
                }
                if amendment.is_some() {
                    options.push(Decision::AcceptAlways);
                }
                options.push(Decision::Decline);
                let what = match host {
                    Some(host) => format!("Connect to {host}"),
                    None => text(&params["command"]).to_owned(),
                };
                (
                    Asked::Command { amendment },
                    "this command".to_owned(),
                    with_reason(what, &params["reason"]),
                    options,
                )
            }
            "item/fileChange/requestApproval" => {
                let files = self.open.iter().find(|open| open.item.id == item);
                let files = match files.map(|open| &open.item.kind) {
                    Some(ItemKind::ToolCall { input, .. }) => input.clone(),
                    _ => text(&params["grantRoot"]).to_owned(),
                };
                (
                    Asked::Edit,
                    "this edit".to_owned(),
                    with_reason(files, &params["reason"]),
                    vec![
                        Decision::Accept,
                        Decision::AcceptForSession,
                        Decision::Decline,
                    ],
                )
            }
            "mcpServer/elicitation/request"
                if params["_meta"]["codex_approval_kind"] == "mcp_tool_call" =>
            {
                let meta = &params["_meta"];
                let tool = text(&meta["tool_name"]).to_owned();
                let name = format!("mcp__{}__{tool}", text(&params["serverName"]));
                item_id = self.open_item(|open| {
                    matches!(&open.item.kind, ItemKind::ToolCall { name: open, .. } if *open == name)
                });
                let can_persist = |scope: &str| list(&meta["persist"]).any(|item| item == scope);
                let mut options = vec![Decision::Accept];
                if can_persist("session") {
                    options.push(Decision::AcceptForSession);
                }
                if can_persist("always") {
                    options.push(Decision::AcceptAlways);
                }
                options.push(Decision::Decline);
                (Asked::Tool, tool, arguments(&meta["tool_params"]), options)
            }
            "mcpServer/elicitation/request" => {
                return Output::message(response(
                    id,
                    json!({ "action": "decline", "content": null, "_meta": null }),
                ));
            }
            "item/permissions/requestApproval" => {
                let wanted: Map<String, Value> = params["permissions"]
                    .as_object()
                    .into_iter()
                    .flatten()
                    .filter(|(_, access)| !access.is_null())
                    .map(|(name, access)| (name.clone(), access.clone()))
                    .collect();
                let wanted = Value::Object(wanted);
                (
                    Asked::Permissions {
                        wanted: wanted.clone(),
                    },
                    "more access".to_owned(),
                    with_reason(wanted.to_string(), &params["reason"]),
                    vec![
                        Decision::Accept,
                        Decision::AcceptForSession,
                        Decision::Decline,
                    ],
                )
            }
            _ => {
                return Output::message(failure(id, "Polar Code does not support this request."));
            }
        };
        let request_id = request_id(&id);
        let mut output = Output::events(self.start_turn_if_needed());
        output.events.push(HarnessEvent::RequestOpened {
            request: Request {
                id: request_id.clone(),
                item_id,
                kind: RequestKind::Approval {
                    title,
                    detail,
                    options,
                },
            },
        });
        self.requests
            .insert(request_id, Pending { rpc_id: id, asked });
        output
    }

    fn open_item(&self, wanted: impl Fn(&Open) -> bool) -> Option<String> {
        self.open
            .iter()
            .find(|open| wanted(open))
            .map(|open| open.item.id.clone())
    }

    fn ask(&mut self, id: Value, params: &Value, item_id: Option<String>) -> Output {
        let mut output = Output::events(self.start_turn_if_needed());
        let mut answers = Vec::new();
        for (index, question) in list(&params["questions"]).enumerate() {
            let request_id = format!("{}/{index}", request_id(&id));
            let choices: Vec<Choice> = list(&question["options"])
                .map(|option| Choice::new(text(&option["label"]), text(&option["description"])))
                .collect();
            output.events.push(HarnessEvent::RequestOpened {
                request: Request {
                    id: request_id.clone(),
                    item_id: item_id.clone(),
                    kind: RequestKind::Question {
                        prompt: text(&question["question"]).to_owned(),
                        typed: choices.is_empty() || question["isOther"] == true,
                        several: false,
                        choices,
                    },
                },
            });
            answers.push((request_id, text(&question["id"]).to_owned(), None));
        }
        if answers.is_empty() {
            return Output::message(response(id, json!({ "answers": {} })));
        }
        self.questions.push(PendingAnswers {
            rpc_id: id,
            answers,
        });
        output
    }

    fn resolved_elsewhere(&mut self, id: &Value) -> Vec<HarnessEvent> {
        let request_id = request_id(id);
        let mut events = Vec::new();
        if self.requests.remove(&request_id).is_some() {
            events.push(resolved(&request_id));
        }
        self.questions.retain(|pending| {
            if pending.rpc_id != *id {
                return true;
            }
            events.extend(unanswered(pending));
            false
        });
        events
    }
}

impl Protocol for Codex {
    fn open(&mut self) -> Output {
        Output::message(self.call(Call::Initialize, "initialize", initialize_params()))
    }

    fn receive(&mut self, message: Incoming) -> Output {
        match message {
            Incoming::Answer { id, result } => self.answered(&id, result),
            Incoming::Notification { method, params } => self.notified(&method, &params),
            Incoming::Request { id, method, params } => self.requested(id, &method, &params),
        }
    }

    fn exited(&mut self, detail: &str) -> Vec<HarnessEvent> {
        match (self.turn_active, self.interrupt_requested) {
            (false, _) => Vec::new(),
            (true, true) => self.end_turn(TurnOutcome::Interrupted),
            (true, false) => self.fail_turn(detail.to_owned()),
        }
    }
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().map_or(&[][..], Vec::as_slice).iter()
}

fn scoped(turn_id: &Value, item_id: &Value) -> String {
    format!("{}/{}", text(turn_id), text(item_id))
}

fn request_id(id: &Value) -> String {
    match id {
        Value::String(id) => id.clone(),
        id => id.to_string(),
    }
}

fn resolved(request_id: &str) -> HarnessEvent {
    HarnessEvent::RequestResolved {
        request_id: request_id.to_owned(),
    }
}

fn unanswered(pending: &PendingAnswers) -> impl Iterator<Item = HarnessEvent> {
    pending
        .answers
        .iter()
        .filter(|(_, _, given)| given.is_none())
        .map(|(id, _, _)| resolved(id))
}

fn with_reason(what: String, reason: &Value) -> String {
    match reason.as_str().filter(|reason| !reason.is_empty()) {
        Some(reason) if what.is_empty() => reason.to_owned(),
        Some(reason) => format!("{what}\n{reason}"),
        None => what,
    }
}

fn arguments(value: &Value) -> String {
    match value.as_object() {
        Some(fields) if !fields.is_empty() => value.to_string(),
        _ => String::new(),
    }
}

fn finished_text(item: &Value) -> Option<ItemKind> {
    let text = match item["type"].as_str()? {
        "reasoning" => {
            let sections: Vec<&str> = list(&item["summary"]).filter_map(Value::as_str).collect();
            sections.join("\n\n")
        }
        _ => text(&item["text"]).to_owned(),
    };
    if text.is_empty() {
        return None;
    }
    Some(match item["type"] == "reasoning" {
        true => ItemKind::Reasoning { text },
        false => ItemKind::AssistantMessage { text },
    })
}

pub fn completed_text(item: &Value) -> Option<String> {
    (item["type"] == "agentMessage")
        .then(|| text(&item["text"]).to_owned())
        .filter(|text| !text.is_empty())
}

fn tool_text(content: &Value) -> Option<String> {
    let parts: Vec<&str> = list(content)
        .filter(|block| block["type"] == "text")
        .map(|block| text(&block["text"]))
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n"))
}

fn tool_images(content: &Value) -> Vec<Image> {
    list(content)
        .filter(|block| block["type"] == "image")
        .filter_map(|block| {
            Some(Image::Inline {
                media_type: block["mimeType"].as_str()?.to_owned(),
                data: block["data"].as_str()?.to_owned(),
            })
        })
        .collect()
}

pub fn failure_message(error: &Value) -> String {
    let message = text(&error["message"]);
    let inner = serde_json::from_str::<Value>(message)
        .ok()
        .and_then(|body| Some(body["error"]["message"].as_str()?.to_owned()));
    match inner {
        Some(inner) => inner,
        None if message.is_empty() => "Codex ended the turn with an unknown error.".into(),
        None => message.to_owned(),
    }
}
