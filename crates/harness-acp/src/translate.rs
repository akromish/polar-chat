use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use anyhow::{Result, bail};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use polar_core::{
    APP_TOOL_SERVER, Decision, Effort, FileChange, HarnessEvent, Image, Item, ItemKind, Message,
    Model, Request, RequestKind, Response, RunSettings, SessionOptions, SessionRef, ToolKind,
    ToolServer, ToolStatus, TurnOutcome, paths,
};
use polar_json_rpc::{
    Incoming, Output, Protocol, error_text, failure, notification, request, response,
};
use serde_json::{Value, json};
use similar::TextDiff;

const PROTOCOL_VERSION: u64 = 1;
const SIGN_IN_NEEDED: i64 = -32000;

const MODEL: &str = "model";
const EFFORT: &str = "thought_level";
const OWN_LEVEL: &str = "default";

const COMMAND: &str = "Command";
const READ: &str = "Read";
const EDIT: &str = "Edit";
const DELETE: &str = "Delete";
const MOVE: &str = "Move";
const SEARCH: &str = "Search";
const FETCH: &str = "Fetch";

pub fn tool_kind(tool_name: &str) -> ToolKind {
    match tool_name {
        COMMAND => ToolKind::Command,
        READ => ToolKind::Read,
        EDIT | DELETE | MOVE => ToolKind::Edit,
        SEARCH => ToolKind::Search,
        FETCH => ToolKind::Web,
        name if name.contains(&format!("{APP_TOOL_SERVER}_browser_"))
            || name.contains(&format!("{APP_TOOL_SERVER}__browser_")) =>
        {
            ToolKind::Web
        }
        _ => ToolKind::Other,
    }
}

fn effort_from_agent(value: &str) -> Option<Effort> {
    match value.to_lowercase().replace(['-', '_', ' '], "").as_str() {
        "low" => Some(Effort::Low),
        "medium" => Some(Effort::Medium),
        "high" => Some(Effort::High),
        "xhigh" | "extrahigh" => Some(Effort::ExtraHigh),
        "max" => Some(Effort::Max),
        _ => None,
    }
}

pub fn initialize_params() -> Value {
    json!({
        "protocolVersion": PROTOCOL_VERSION,
        "clientCapabilities": {
            "fs": { "readTextFile": false, "writeTextFile": false },
            "terminal": false,
        },
        "clientInfo": {
            "name": "polar-code",
            "title": "Polar Code",
            "version": env!("CARGO_PKG_VERSION"),
        },
    })
}

fn setting<'a>(options: &'a Value, category: &str) -> Option<&'a Value> {
    list(options).find(|option| option["category"] == category && option["type"] == "select")
}

fn values(option: &Value) -> impl Iterator<Item = &Value> {
    list(&option["options"]).flat_map(|entry| match entry["options"].as_array() {
        Some(group) => group.iter().collect::<Vec<_>>(),
        None => vec![entry],
    })
}

pub fn models(options: &Value) -> Vec<Model> {
    let Some(model) = setting(options, MODEL) else {
        return Vec::new();
    };
    values(model)
        .filter_map(|entry| {
            let id = entry["value"].as_str()?;
            let is_default = model["currentValue"] == id;
            let (efforts, default_effort) = match is_default {
                true => levels(options),
                false => (Vec::new(), None),
            };
            Some(Model {
                id: id.to_owned(),
                name: entry["name"].as_str().unwrap_or(id).to_owned(),
                description: text(&entry["description"]).to_owned(),
                is_default,
                efforts,
                default_effort,
                toggles: Vec::new(),
            })
        })
        .collect()
}

pub fn levels(options: &Value) -> (Vec<Effort>, Option<Effort>) {
    let Some(effort) = setting(options, EFFORT) else {
        return (Vec::new(), None);
    };
    let named = values(effort)
        .filter_map(|level| effort_from_agent(level["value"].as_str()?))
        .collect();
    let current = effort["currentValue"].as_str().and_then(effort_from_agent);
    (named, current)
}

pub fn model_change(options: &Value, session: &Value, model: &Value) -> Option<Value> {
    let setting = setting(options, MODEL)?;
    Some(json!({ "sessionId": session, "configId": setting["id"], "value": model }))
}

pub fn model_in_use(options: &Value) -> Option<&Value> {
    setting(options, MODEL).map(|setting| &setting["currentValue"])
}

fn is_own_level(level: &Value) -> bool {
    level["value"]
        .as_str()
        .is_some_and(|value| value.eq_ignore_ascii_case(OWN_LEVEL))
}

fn tool_servers(tools: Option<&ToolServer>) -> Value {
    tools
        .map(|tools| {
            json!({
                "name": tools.name,
                "command": tools.command,
                "args": tools.args,
                "env": [],
            })
        })
        .into_iter()
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Call {
    Initialize,
    OpenSession,
    Configure,
    Prompt,
}

#[derive(Debug, Clone, PartialEq)]
enum Wish {
    Model(String),
    Effort(Option<Effort>),
}

#[derive(Debug)]
struct Steer {
    id: String,
    call: u64,
}

#[derive(Debug)]
struct Speaking {
    item: Item,
    message_id: Value,
}

#[derive(Debug, Default)]
struct ToolCall {
    kind: String,
    name: String,
    title: String,
    input: Value,
    path: Option<String>,
    output: Option<String>,
    changes: Vec<FileChange>,
    lines_compared: usize,
    images: Vec<Image>,
    started: bool,
}

#[derive(Debug)]
struct Pending {
    rpc_id: Value,
    tool_call_id: String,
    choices: Vec<(Decision, Option<String>)>,
}

pub struct Acp {
    agent: String,
    working_dir: PathBuf,
    resume: Option<String>,
    tools: Option<ToolServer>,
    run: String,
    texts: u64,
    calls: u64,
    waiting: HashMap<u64, Call>,
    takes_images: bool,
    sign_in: Option<String>,
    session_id: Option<String>,
    unopened: Option<String>,
    options: Value,
    wishes: VecDeque<Wish>,
    queued: Option<Message>,
    turn_active: bool,
    interrupt_requested: bool,
    speaking: Option<Speaking>,
    tool_calls: HashMap<String, ToolCall>,
    finished: HashSet<String>,
    declined: HashSet<String>,
    requests: HashMap<String, Pending>,
    steers: Vec<Steer>,
    unsent_steers: Vec<(String, Message)>,
    message_id: Option<Value>,
    tool_finished: bool,
}

impl Acp {
    pub fn new(agent: &str, options: SessionOptions) -> Self {
        let mut acp = Self {
            agent: agent.to_owned(),
            working_dir: options.working_dir,
            resume: options.resume.map(|session| session.native_id),
            tools: options.tools,
            run: uuid::Uuid::now_v7().to_string(),
            texts: 0,
            calls: 0,
            waiting: HashMap::new(),
            takes_images: false,
            sign_in: None,
            session_id: None,
            unopened: None,
            options: Value::Null,
            wishes: VecDeque::new(),
            queued: None,
            turn_active: false,
            interrupt_requested: false,
            speaking: None,
            tool_calls: HashMap::new(),
            finished: HashSet::new(),
            declined: HashSet::new(),
            requests: HashMap::new(),
            steers: Vec::new(),
            unsent_steers: Vec::new(),
            message_id: None,
            tool_finished: false,
        };
        acp.wish(&RunSettings {
            model: options.model,
            effort: options.effort,
            toggles: Vec::new(),
        });
        acp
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
        match self.unopened.clone() {
            Some(reason) => output.events.extend(self.fail_turn(reason)),
            None => {
                self.queued = Some(message.clone());
                output.extend(self.advance());
            }
        }
        output
    }

    pub fn steer(&mut self, id: &str, message: &Message) -> Result<Output> {
        if !self.turn_active || self.interrupt_requested {
            bail!("{} has no turn that can take a message.", self.agent);
        }
        match self.is_prompting() {
            true => self.send_steer(id, message),
            false => {
                self.unsent_steers.push((id.to_owned(), message.clone()));
                Ok(Output::default())
            }
        }
    }

    fn send_steer(&mut self, id: &str, message: &Message) -> Result<Output> {
        let params = json!({ "sessionId": self.session_id, "prompt": self.prompt(message)? });
        let prompt = self.call(Call::Prompt, "session/prompt", params);
        self.steers.push(Steer {
            id: id.to_owned(),
            call: self.calls,
        });
        Ok(Output::message(prompt))
    }

    fn take_steers(&mut self) -> Vec<HarnessEvent> {
        self.steers
            .drain(..)
            .map(|steer| HarnessEvent::SteerTaken { id: steer.id })
            .collect()
    }

    fn is_prompting(&self) -> bool {
        self.waiting.values().any(|call| *call == Call::Prompt)
    }

    fn wish(&mut self, settings: &RunSettings) {
        self.wishes.clear();
        self.wishes.extend(settings.model.clone().map(Wish::Model));
        self.wishes.push_back(Wish::Effort(settings.effort));
    }

    pub fn switch_model(&mut self, settings: &RunSettings) -> Output {
        self.wish(settings);
        self.advance()
    }

    fn advance(&mut self) -> Output {
        let is_busy = self
            .waiting
            .values()
            .any(|call| matches!(call, Call::Configure | Call::Prompt));
        if self.session_id.is_none() || is_busy {
            return Output::default();
        }
        while let Some(wish) = self.wishes.pop_front() {
            if let Some(params) = self.change(&wish) {
                return Output::message(self.call(
                    Call::Configure,
                    "session/set_config_option",
                    params,
                ));
            }
        }
        let Some(message) = self.queued.take() else {
            return Output::default();
        };
        match self.prompt(&message) {
            Ok(prompt) => {
                let params = json!({ "sessionId": self.session_id, "prompt": prompt });
                let mut output = Output::message(self.call(Call::Prompt, "session/prompt", params));
                for (id, message) in std::mem::take(&mut self.unsent_steers) {
                    if let Ok(steer) = self.send_steer(&id, &message) {
                        output.extend(steer);
                    }
                }
                output
            }
            Err(error) => Output::events(self.fail_turn(format!("{error:#}"))),
        }
    }

    fn change(&self, wish: &Wish) -> Option<Value> {
        let (option, value) = match wish {
            Wish::Model(model) => (setting(&self.options, MODEL)?, json!(model)),
            Wish::Effort(effort) => {
                let option = setting(&self.options, EFFORT)?;
                let level = values(option).find(|level| match effort {
                    Some(effort) => {
                        level["value"].as_str().and_then(effort_from_agent) == Some(*effort)
                    }
                    None => is_own_level(level),
                })?;
                (option, level["value"].clone())
            }
        };
        (option["currentValue"] != value).then(
            || json!({ "sessionId": self.session_id, "configId": option["id"], "value": value }),
        )
    }

    fn prompt(&self, message: &Message) -> Result<Vec<Value>> {
        let mut blocks = Vec::new();
        for image in message.images() {
            if self.takes_images {
                blocks.push(json!({
                    "type": "image",
                    "mimeType": image.media_type,
                    "data": BASE64.encode(&image.bytes),
                }));
            }
            match &image.original {
                Some(path) => blocks.push(link(path)),
                None if self.takes_images => {}
                None => bail!("{} does not take images.", self.agent),
            }
        }
        blocks.extend(message.files().map(link));
        if let Some(history) = &message.history {
            blocks.push(json!({ "type": "text", "text": history }));
        }
        if !message.text.trim().is_empty() {
            let marks = message.image_marks_explained();
            let text = std::iter::once(&*message.text).chain(marks);
            let text = text.collect::<Vec<_>>().join("\n\n");
            blocks.push(json!({ "type": "text", "text": text }));
        }
        Ok(blocks)
    }

    pub fn interrupt(&mut self) -> Output {
        if !self.turn_active || self.interrupt_requested {
            return Output::default();
        }
        self.interrupt_requested = true;
        if self.queued.take().is_some() {
            return Output::events(self.end_turn(TurnOutcome::Interrupted));
        }
        let mut output = Output::message(notification(
            "session/cancel",
            json!({ "sessionId": self.session_id }),
        ));
        for (id, pending) in self.requests.drain() {
            output.events.push(resolved(&id));
            output.messages.push(cancelled(pending.rpc_id));
        }
        output
    }

    pub fn respond(&mut self, request_id: &str, answer: &Response) -> Result<Output> {
        let Response::Decision(decision) = answer else {
            bail!("{} asked for a decision, not a typed answer.", self.agent);
        };
        let Some(pending) = self.requests.remove(request_id) else {
            bail!("That request is no longer waiting for an answer.");
        };
        if *decision == Decision::Decline {
            self.declined.insert(pending.tool_call_id);
        }
        let chosen = pending
            .choices
            .into_iter()
            .find(|(choice, _)| choice == decision)
            .and_then(|(_, option)| option);
        Ok(Output {
            events: vec![resolved(request_id)],
            messages: vec![match chosen {
                Some(option) => response(
                    pending.rpc_id,
                    json!({ "outcome": { "outcome": "selected", "optionId": option } }),
                ),
                None => cancelled(pending.rpc_id),
            }],
        })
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
            events.extend(self.stop_speaking());
            let unfinished: Vec<String> = self
                .tool_calls
                .iter()
                .filter(|(_, call)| call.started)
                .map(|(id, _)| id.clone())
                .collect();
            for id in unfinished {
                events.extend(self.finish_tool(&id, ToolStatus::Cancelled));
            }
        }
        self.speaking = None;
        self.steers.clear();
        self.unsent_steers.clear();
        self.message_id = None;
        self.tool_finished = false;
        self.finished
            .extend(self.tool_calls.drain().map(|(id, _)| id));
        self.requests.clear();
        self.declined.clear();
        self.queued = None;
        self.turn_active = false;
        self.interrupt_requested = false;
        events.push(HarnessEvent::TurnEnded { outcome });
        events
    }

    fn answered(&mut self, id: &Value, result: Result<Value, Value>) -> Output {
        let id = id.as_u64().unwrap_or_default();
        let Some(call) = self.waiting.remove(&id) else {
            return Output::default();
        };
        match (call, result) {
            (Call::Initialize, Ok(agent)) => self.open_session(&agent),
            (Call::OpenSession, Ok(session)) => self.session_opened(&session),
            (Call::Initialize | Call::OpenSession, Err(error)) => {
                let sign_in = self
                    .sign_in
                    .as_ref()
                    .filter(|_| error["code"] == SIGN_IN_NEEDED);
                let reason = match sign_in {
                    Some(how) => format!("{} needs you to sign in: {how}.", self.agent),
                    None => format!(
                        "{} could not open the chat: {}",
                        self.agent,
                        error_text(&error)
                    ),
                };
                self.cannot_open(reason)
            }
            (Call::Configure, Ok(result)) => {
                self.keep_options(&result["configOptions"]);
                self.advance()
            }
            (Call::Configure, Err(error)) => {
                self.wishes.clear();
                Output::events(self.fail_turn(format!(
                    "{} did not accept the model settings: {}",
                    self.agent,
                    error_text(&error)
                )))
            }
            (Call::Prompt, result) if self.is_prompting() => {
                if result.is_err() {
                    self.steers.retain(|steer| steer.call != id);
                }
                Output::default()
            }
            (Call::Prompt, result) => {
                if result.is_err() {
                    self.steers.retain(|steer| steer.call != id);
                }
                let outcome = self.outcome(result);
                let mut output = Output::default();
                if self.turn_active {
                    output.events.extend(self.take_steers());
                    output.events.extend(self.end_turn(outcome));
                }
                output.extend(self.advance());
                output
            }
        }
    }

    fn outcome(&self, result: Result<Value, Value>) -> TurnOutcome {
        let failed = |message: String| TurnOutcome::Failed { message };
        match result {
            _ if self.interrupt_requested => TurnOutcome::Interrupted,
            Err(error) => failed(error_text(&error)),
            Ok(result) => match result["stopReason"].as_str() {
                Some("cancelled") => TurnOutcome::Interrupted,
                Some("max_tokens") => failed(format!("{} reached its token limit.", self.agent)),
                Some("max_turn_requests") => failed(format!(
                    "{} reached its limit of steps in one turn.",
                    self.agent
                )),
                Some("refusal") => failed(format!("{} declined to answer.", self.agent)),
                _ => TurnOutcome::Completed,
            },
        }
    }

    fn cannot_open(&mut self, reason: String) -> Output {
        self.unopened = Some(reason.clone());
        Output::events(self.fail_turn(reason))
    }

    fn open_session(&mut self, agent: &Value) -> Output {
        if agent["protocolVersion"] != PROTOCOL_VERSION {
            let reason = format!(
                "{} speaks a version of the Agent Client Protocol that Polar Code does not.",
                self.agent
            );
            return self.cannot_open(reason);
        }
        let can = &agent["agentCapabilities"];
        self.takes_images = can["promptCapabilities"]["image"] == true;
        self.sign_in = list(&agent["authMethods"])
            .find_map(|method| method["description"].as_str())
            .map(|how| how.trim_end_matches('.').to_owned());
        let mut params = json!({
            "cwd": self.working_dir,
            "mcpServers": tool_servers(self.tools.as_ref()),
        });
        let method = match self.resume.clone() {
            None => "session/new",
            Some(session_id) => {
                params["sessionId"] = json!(session_id);
                if can["sessionCapabilities"]["resume"].is_object() {
                    "session/resume"
                } else if can["loadSession"] == true {
                    "session/load"
                } else {
                    let reason = format!("{} cannot carry on an earlier chat.", self.agent);
                    return self.cannot_open(reason);
                }
            }
        };
        Output::message(self.call(Call::OpenSession, method, params))
    }

    fn session_opened(&mut self, session: &Value) -> Output {
        let id = match self.resume.clone() {
            Some(id) => id,
            None => text(&session["sessionId"]).to_owned(),
        };
        self.session_id = Some(id.clone());
        self.keep_options(&session["configOptions"]);
        let mut output = Output::events(vec![HarnessEvent::SessionUpdated {
            session: SessionRef {
                native_id: id,
                resume_cursor: None,
            },
        }]);
        output.extend(self.advance());
        output
    }

    fn keep_options(&mut self, options: &Value) {
        if options.is_array() {
            self.options = options.clone();
        }
    }

    fn updated(&mut self, params: &Value) -> Vec<HarnessEvent> {
        if self.session_id.is_none() || params["sessionId"].as_str() != self.session_id.as_deref() {
            return Vec::new();
        }
        let update = &params["update"];
        let kind = text(&update["sessionUpdate"]);
        if kind == "config_option_update" {
            self.keep_options(&update["configOptions"]);
        }
        if !self.turn_active {
            return Vec::new();
        }
        match kind {
            "agent_message_chunk" => self.speak(update, false),
            "agent_thought_chunk" => self.speak(update, true),
            "tool_call" | "tool_call_update" => self.tool_updated(update),
            _ => Vec::new(),
        }
    }

    fn speak(&mut self, update: &Value, thinking: bool) -> Vec<HarnessEvent> {
        let delta = text(&update["content"]["text"]);
        if delta.is_empty() {
            return Vec::new();
        }
        let message_id = &update["messageId"];
        let carries_on = self.speaking.as_ref().is_some_and(|speaking| {
            matches!(speaking.item.kind, ItemKind::Reasoning { .. }) == thinking
                && speaking.message_id == *message_id
        });
        let mut events = Vec::new();
        let is_next_step = self
            .message_id
            .replace(message_id.clone())
            .map_or(self.tool_finished, |last| last != *message_id);
        if is_next_step {
            self.tool_finished = false;
            events.extend(self.stop_speaking());
            events.extend(self.take_steers());
        }
        if !carries_on {
            events.extend(self.stop_speaking());
            self.texts += 1;
            let text = String::new();
            let item = Item {
                id: format!("{}/text-{}", self.run, self.texts),
                kind: match thinking {
                    true => ItemKind::Reasoning { text },
                    false => ItemKind::AssistantMessage { text },
                },
            };
            events.push(HarnessEvent::ItemStarted { item: item.clone() });
            self.speaking = Some(Speaking {
                item,
                message_id: message_id.clone(),
            });
        }
        if let Some(speaking) = &mut self.speaking
            && let Some(streamed) = speaking.item.kind.streaming_text_mut()
        {
            streamed.push_str(delta);
            events.push(HarnessEvent::TextDelta {
                item_id: speaking.item.id.clone(),
                delta: delta.to_owned(),
            });
        }
        events
    }

    fn stop_speaking(&mut self) -> Option<HarnessEvent> {
        let speaking = self.speaking.take()?;
        Some(HarnessEvent::ItemCompleted {
            item: speaking.item,
        })
    }

    fn tool_updated(&mut self, update: &Value) -> Vec<HarnessEvent> {
        let id = text(&update["toolCallId"]).to_owned();
        if self.finished.contains(&id) {
            return Vec::new();
        }
        let mut events = Vec::new();
        if self.tool_finished && self.tool_calls.is_empty() {
            self.tool_finished = false;
            events.extend(self.take_steers());
        }
        self.note_tool(&id, update);
        events.extend(match update["status"].as_str() {
            Some("in_progress") => self.start_tool(&id),
            Some("completed") => self.finish_tool(&id, ToolStatus::Succeeded),
            Some("failed") => {
                let status = match self.declined.contains(&id) {
                    true => ToolStatus::Denied,
                    false => ToolStatus::Failed,
                };
                self.finish_tool(&id, status)
            }
            _ => Vec::new(),
        });
        events
    }

    fn note_tool(&mut self, id: &str, update: &Value) {
        let content = &update["content"];
        let diffs = || list(content).filter(|block| block["type"] == "diff");
        let lines_compared = diffs()
            .map(|block| text(&block["oldText"]).lines().count())
            .sum();
        let changes: Vec<FileChange> = diffs()
            .map(|block| FileChange {
                path: self.shorten_path(text(&block["path"])).to_owned(),
                diff: line_diff(text(&block["oldText"]), text(&block["newText"])),
            })
            .collect();
        let path = update["locations"][0]["path"]
            .as_str()
            .map(|path| self.shorten_path(path).to_owned());
        let blocks: Vec<&Value> = list(content)
            .filter(|block| block["type"] == "content")
            .map(|block| &block["content"])
            .collect();
        let said: Vec<&str> = blocks
            .iter()
            .filter_map(|block| block["text"].as_str())
            .collect();
        let images: Vec<Image> = blocks
            .iter()
            .filter(|block| block["type"] == "image")
            .filter_map(|block| {
                Some(Image::Inline {
                    media_type: block["mimeType"].as_str()?.to_owned(),
                    data: block["data"].as_str()?.to_owned(),
                })
            })
            .collect();
        let raw_output = update["rawOutput"]
            .as_str()
            .or(update["rawOutput"]["output"].as_str());

        let call = self.tool_calls.entry(id.to_owned()).or_default();
        let replace = |field: &mut String, value: &Value| {
            if let Some(value) = value.as_str().filter(|value| !value.is_empty()) {
                *field = value.to_owned();
            }
        };
        replace(&mut call.kind, &update["kind"]);
        replace(&mut call.name, &update["name"]);
        replace(&mut call.title, &update["title"]);
        if update["rawInput"]
            .as_object()
            .is_some_and(|input| !input.is_empty())
        {
            call.input = update["rawInput"].clone();
        }
        if path.is_some() {
            call.path = path;
        }
        if !changes.is_empty() && lines_compared >= call.lines_compared {
            call.changes = changes;
            call.lines_compared = lines_compared;
        }
        if !images.is_empty() {
            call.images = images;
        }
        if !said.is_empty() {
            call.output = Some(said.join("\n"));
        } else if let (None, Some(raw)) = (&call.output, raw_output) {
            call.output = Some(raw.to_owned());
        }
    }

    fn start_tool(&mut self, id: &str) -> Vec<HarnessEvent> {
        let item = match self.tool_calls.get_mut(id) {
            Some(call) if !call.started => {
                call.started = true;
                Item {
                    id: format!("{}/{id}", self.run),
                    kind: call.item(ToolStatus::Running),
                }
            }
            _ => return Vec::new(),
        };
        let mut events: Vec<HarnessEvent> = self.stop_speaking().into_iter().collect();
        events.push(HarnessEvent::ItemStarted { item });
        events
    }

    fn finish_tool(&mut self, id: &str, status: ToolStatus) -> Vec<HarnessEvent> {
        let mut events = self.start_tool(id);
        if let Some(call) = self.tool_calls.remove(id) {
            self.finished.insert(id.to_owned());
            self.tool_finished = true;
            events.push(HarnessEvent::ItemCompleted {
                item: Item {
                    id: format!("{}/{id}", self.run),
                    kind: call.item(status),
                },
            });
        }
        events
    }

    fn shorten_path<'a>(&self, value: &'a str) -> &'a str {
        Path::new(value)
            .strip_prefix(&self.working_dir)
            .ok()
            .and_then(Path::to_str)
            .filter(|relative| !relative.is_empty())
            .unwrap_or(value)
    }

    fn asked(&mut self, id: Value, params: &Value) -> Output {
        if !self.turn_active || self.interrupt_requested {
            return Output::message(cancelled(id));
        }
        let tool_call_id = text(&params["toolCall"]["toolCallId"]).to_owned();
        let mut output = Output::default();
        let is_open = !self.finished.contains(&tool_call_id);
        if is_open {
            self.note_tool(&tool_call_id, &params["toolCall"]);
            output.events.extend(self.start_tool(&tool_call_id));
        }
        let option = |wanted: &str| {
            list(&params["options"])
                .find(|option| option["kind"] == wanted)
                .and_then(|option| option["optionId"].as_str())
                .map(str::to_owned)
        };
        let mut choices: Vec<(Decision, Option<String>)> = [
            (Decision::Accept, option("allow_once")),
            (Decision::AcceptAlways, option("allow_always")),
        ]
        .into_iter()
        .filter(|(_, option)| option.is_some())
        .collect();
        choices.push((
            Decision::Decline,
            option("reject_once").or(option("reject_always")),
        ));

        let (title, detail) = match self.tool_calls.get(&tool_call_id) {
            Some(call) => call.question(),
            None => ("this".into(), text(&params["toolCall"]["title"]).to_owned()),
        };
        let request_id = match &id {
            Value::String(id) => id.clone(),
            id => id.to_string(),
        };
        output.events.push(HarnessEvent::RequestOpened {
            request: Request {
                id: request_id.clone(),
                item_id: is_open.then(|| format!("{}/{tool_call_id}", self.run)),
                kind: RequestKind::Approval {
                    title,
                    detail,
                    options: choices.iter().map(|(decision, _)| *decision).collect(),
                },
            },
        });
        self.requests.insert(
            request_id,
            Pending {
                rpc_id: id,
                tool_call_id,
                choices,
            },
        );
        output
    }
}

impl ToolCall {
    fn describe(&self) -> (String, String) {
        let input = |keys: &[&str]| {
            keys.iter()
                .find_map(|key| self.input[key].as_str())
                .map(str::to_owned)
        };
        let title = || self.title.clone();
        let path = || self.path.clone().unwrap_or_else(title);
        let (name, input) = match self.kind.as_str() {
            "execute" => (COMMAND, input(&["command"]).unwrap_or_else(title)),
            "read" => (READ, path()),
            "edit" => (EDIT, path()),
            "delete" => (DELETE, path()),
            "move" => (MOVE, title()),
            "search" => (SEARCH, input(&["pattern", "query"]).unwrap_or_else(title)),
            "fetch" => (FETCH, input(&["url", "query"]).unwrap_or_else(title)),
            _ => {
                let name = match (self.name.as_str(), self.title.as_str()) {
                    ("", "") => "Tool",
                    ("", title) => title,
                    (name, _) => name,
                };
                let input = match self.input.as_object() {
                    Some(fields) if !fields.is_empty() => self.input.to_string(),
                    _ => String::new(),
                };
                return (name.to_owned(), input);
            }
        };
        (name.to_owned(), input)
    }

    fn description(&self) -> Option<String> {
        match self.kind.as_str() {
            "execute" => self.input["description"].as_str().map(str::to_owned),
            _ => None,
        }
    }

    fn question(&self) -> (String, String) {
        let (name, input) = self.describe();
        let title = match self.kind.as_str() {
            "execute" => "this command".to_owned(),
            "edit" => "this edit".to_owned(),
            _ => name,
        };
        (title, input)
    }

    fn item(&self, status: ToolStatus) -> ItemKind {
        let (name, input) = self.describe();
        ItemKind::ToolCall {
            name,
            input,
            description: self.description(),
            output: match status {
                ToolStatus::Denied => None,
                _ => self.output.clone(),
            },
            status,
            changes: self.changes.clone(),
            images: self.images.clone(),
        }
    }
}

impl Protocol for Acp {
    fn open(&mut self) -> Output {
        Output::message(self.call(Call::Initialize, "initialize", initialize_params()))
    }

    fn receive(&mut self, message: Incoming) -> Output {
        match message {
            Incoming::Answer { id, result } => self.answered(&id, result),
            Incoming::Notification { method, params } if method == "session/update" => {
                Output::events(self.updated(&params))
            }
            Incoming::Notification { .. } => Output::default(),
            Incoming::Request { id, method, params } if method == "session/request_permission" => {
                self.asked(id, &params)
            }
            Incoming::Request { id, .. } => {
                Output::message(failure(id, "Polar Code does not support this request."))
            }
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

fn resolved(request_id: &str) -> HarnessEvent {
    HarnessEvent::RequestResolved {
        request_id: request_id.to_owned(),
    }
}

fn cancelled(id: Value) -> Value {
    response(id, json!({ "outcome": { "outcome": "cancelled" } }))
}

fn link(path: impl AsRef<Path>) -> Value {
    let path = path.as_ref();
    json!({ "type": "resource_link", "uri": file_uri(path), "name": paths::file_name(path) })
}

pub fn file_uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for byte in path.as_os_str().as_encoded_bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'.' | b'_' | b'~' => {
                uri.push(char::from(*byte));
            }
            other => uri.push_str(&format!("%{other:02X}")),
        }
    }
    uri
}

fn line_diff(old: &str, new: &str) -> String {
    TextDiff::from_lines(old, new)
        .unified_diff()
        .to_string()
        .lines()
        .filter(|line| line.starts_with([' ', '+', '-']) || line.starts_with("@@"))
        .collect::<Vec<_>>()
        .join("\n")
}
