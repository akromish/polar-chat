use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use polar_core::{
    Capabilities, Decision, Effort, HarnessEvent, Item, ItemKind, Message, PermissionMode, Request,
    RequestKind, Response, RunSettings, SessionOptions, SessionRef, ToolKind, ToolServer,
    ToolStatus, TurnOutcome, Upload,
};
use polar_harness_codex::translate::{Codex, PERMISSION_MODES, models, tool_kind};
use polar_harness_testkit::validate;
use polar_json_rpc::{Incoming, Output, Protocol};
use serde_json::{Value, json};

const MODEL: &str = "gpt-6.3-astra";

const CAPABILITIES: Capabilities = Capabilities {
    resume: true,
    interrupt: true,
    switch_model: true,
    permission_modes: &PERMISSION_MODES,
    app_tools: true,
    rewind: false,
    usage: false,
    steer: true,
    background: false,
    plan: false,
};

fn fixture(name: &str) -> Vec<(bool, Value)> {
    let path = format!("{}/tests/fixtures/{name}.jsonl", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|raw| {
            let mut entry: Value = serde_json::from_str(raw).unwrap();
            (entry["dir"] == "out", entry["line"].take())
        })
        .collect()
}

fn options() -> SessionOptions {
    SessionOptions {
        working_dir: "/work".into(),
        model: Some(MODEL.into()),
        effort: None,
        toggles: Vec::new(),
        resume: None,
        rewind: false,
        permission_mode: PermissionMode::Ask,
        tools: None,
    }
}

fn recorded_options(lines: &[(bool, Value)]) -> SessionOptions {
    let sent = |method: &str| {
        lines
            .iter()
            .find(|(_, line)| line["method"] == method)
            .map(|(_, line)| &line["params"])
    };
    let thread = sent("thread/resume").or(sent("thread/start")).unwrap();
    let server = &thread["config"]["mcp_servers.polar"];
    SessionOptions {
        resume: thread["threadId"].as_str().map(|id| SessionRef {
            native_id: id.to_owned(),
            resume_cursor: None,
        }),
        permission_mode: match sent("turn/start").unwrap()["approvalPolicy"].as_str() {
            Some("never") => PermissionMode::FullAccess,
            _ => PermissionMode::Ask,
        },
        tools: server["command"].as_str().map(|command| ToolServer {
            name: "polar".into(),
            command: command.into(),
            args: Vec::new(),
        }),
        ..options()
    }
}

fn recorded_message(params: &Value) -> Message {
    let mut message = Message::default();
    for part in params["input"].as_array().unwrap() {
        if let Some(url) = part["url"].as_str() {
            let bytes = BASE64.decode(url.split_once(',').unwrap().1).unwrap();
            message
                .uploads
                .extend(Upload::from_image("pixel.png", bytes));
            continue;
        }
        let text = part["text"].as_str().unwrap();
        let (text, file) = match text.split_once("\n\nAttached: ") {
            Some((text, file)) => (text, Some(file)),
            None => (text, None),
        };
        message.text = text.to_owned();
        message
            .uploads
            .extend(file.map(|path| Upload::File { path: path.into() }));
    }
    message
}

fn answer(codex: &mut Codex, open: &[Request], result: &Value) -> Output {
    let mut output = Output::default();
    for request in open {
        let response = match &request.kind {
            RequestKind::Question { choices, .. } => {
                Response::Answer(vec![choices[0].label.clone()])
            }
            RequestKind::Approval { .. } => Response::Decision(
                match (
                    &result["decision"],
                    result["_meta"]["persist"].as_str(),
                    result["action"].as_str(),
                ) {
                    (Value::Object(_), _, _) => Decision::AcceptAlways,
                    (Value::String(decision), _, _) if decision == "decline" => Decision::Decline,
                    (_, Some("session"), _) => Decision::AcceptForSession,
                    _ => Decision::Accept,
                },
            ),
        };
        output.extend(codex.respond(&request.id, &response).unwrap());
    }
    output
}

fn replay(name: &str) -> Vec<HarnessEvent> {
    let lines = fixture(name);
    let mut codex = Codex::new(recorded_options(&lines));
    let mut events = Vec::new();
    let mut open: Vec<Request> = Vec::new();
    let mut sent = codex.open().messages;
    for (from_codex, line) in &lines {
        let output = match (from_codex, line["method"].as_str()) {
            (true, _) => codex.receive(Incoming::parse(&line.to_string()).unwrap()),
            (false, Some("turn/start")) => codex.send(&recorded_message(&line["params"])),
            (false, Some("turn/steer")) => {
                let id = line["params"]["clientUserMessageId"].as_str().unwrap();
                codex.steer(id, &recorded_message(&line["params"])).unwrap()
            }
            (false, Some("turn/interrupt")) => codex.interrupt(),
            (false, None) => answer(&mut codex, &std::mem::take(&mut open), &line["result"]),
            (false, _) => Output::default(),
        };
        for event in &output.events {
            match event {
                HarnessEvent::RequestOpened { request } => open.push(request.clone()),
                HarnessEvent::RequestResolved { request_id } => {
                    open.retain(|request| request.id != *request_id);
                }
                _ => {}
            }
        }
        sent.extend(output.messages);
        events.extend(output.events);
        if !from_codex {
            assert!(!sent.is_empty(), "{name}: the adapter did not send {line}");
            assert_eq!(sent.remove(0), *line, "{name}: Codex was sent this instead");
        }
    }
    assert_eq!(sent, Vec::<Value>::new(), "{name}: the adapter sent more");
    if let Err(violation) = validate(&events, CAPABILITIES) {
        panic!("{name} does not translate to a valid stream: {violation}\n{events:#?}");
    }
    assert!(!codex.is_turn_active(), "{name} left a turn running");
    events
}

fn told(events: &[HarnessEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::ItemCompleted { item } => Some(match &item.kind {
                ItemKind::AssistantMessage { text } => format!("said {text}"),
                ItemKind::ToolCall { status, .. } => format!("tool {status:?}"),
                other => panic!("unexpected {other:?}"),
            }),
            HarnessEvent::SteerTaken { id } => Some(format!("took {id}")),
            HarnessEvent::TurnEnded { outcome } => Some(format!("{outcome:?}")),
            _ => None,
        })
        .collect()
}

#[test]
fn a_steer_is_taken_when_codex_records_it() {
    assert_eq!(
        told(&replay("steer-tool")),
        [
            "tool Succeeded",
            "took steer-1",
            "said Waited. Done.",
            "Completed"
        ]
    );
}

#[test]
fn a_steer_cuts_the_reply_short_and_keeps_what_was_said() {
    assert_eq!(
        told(&replay("steer-text")),
        [
            "said one ",
            "took steer-1",
            "said three two one",
            "Completed"
        ]
    );
}

#[test]
fn a_steer_codex_never_read_is_not_reported() {
    assert_eq!(
        told(&replay("steer-interrupt")),
        ["Interrupted", "said Carried on.", "Completed"]
    );
}

#[test]
fn a_steer_after_the_turn_is_refused_here_and_by_codex() {
    let mut codex = Codex::new(options());
    assert!(codex.steer("steer-1", &"late".into()).is_err());
    let lines = fixture("steer-late");
    let (_, refusal) = lines.last().unwrap();
    assert_eq!(refusal["error"]["message"], "no active turn to steer");
}

#[test]
fn a_steer_waits_for_the_turn_to_have_an_id() {
    let lines = fixture("steer-tool");
    let mut codex = Codex::new(recorded_options(&lines));
    codex.open();
    codex.send(&"Wait.".into());
    let early = codex.steer("steer-1", &"Also say done.".into()).unwrap();
    assert_eq!(early, Output::default());
    let steers: Vec<Value> = lines
        .iter()
        .filter(|(from_codex, _)| *from_codex)
        .flat_map(|(_, line)| {
            codex
                .receive(Incoming::parse(&line.to_string()).unwrap())
                .messages
        })
        .filter(|message| message["method"] == "turn/steer")
        .collect();
    let (_, recorded) = lines
        .iter()
        .find(|(_, line)| line["method"] == "turn/steer")
        .unwrap();
    assert_eq!(steers, std::slice::from_ref(recorded));
}

fn outcomes(events: &[HarnessEvent]) -> Vec<&TurnOutcome> {
    events
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::TurnEnded { outcome } => Some(outcome),
            _ => None,
        })
        .collect()
}

fn finished(events: &[HarnessEvent]) -> Vec<&Item> {
    events
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::ItemCompleted { item } => Some(item),
            _ => None,
        })
        .collect()
}

fn tools(events: &[HarnessEvent]) -> Vec<(&str, &str, Option<&str>, ToolStatus)> {
    finished(events)
        .into_iter()
        .filter_map(|item| match &item.kind {
            ItemKind::ToolCall {
                name,
                input,
                output,
                status,
                ..
            } => Some((name.as_str(), input.as_str(), output.as_deref(), *status)),
            _ => None,
        })
        .collect()
}

fn requests(events: &[HarnessEvent]) -> Vec<&Request> {
    events
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::RequestOpened { request } => Some(request),
            _ => None,
        })
        .collect()
}

#[test]
fn text_and_reasoning_stream_over_two_turns() {
    let events = replay("text-two-turns");
    let said: Vec<&ItemKind> = finished(&events).iter().map(|item| &item.kind).collect();
    let text = |text: &str| ItemKind::AssistantMessage { text: text.into() };
    assert_eq!(
        said,
        [
            &ItemKind::Reasoning {
                text: "Greeting them.\n\nKeeping it short.".into()
            },
            &text("Hello there."),
            &text("Hello again."),
        ]
    );
    assert_eq!(
        outcomes(&events),
        [&TurnOutcome::Completed, &TurnOutcome::Completed]
    );
}

#[test]
fn a_command_shows_what_ran_and_whether_it_worked() {
    let events = replay("command");
    let tools = tools(&events);
    assert_eq!(
        tools[0],
        (
            "Read",
            "note.txt",
            Some("one\ntwo\n"),
            ToolStatus::Succeeded
        )
    );
    let (name, input, _, status) = tools[1];
    assert_eq!(
        (name, input, status),
        ("List", "ls missing.txt", ToolStatus::Failed)
    );
}

#[test]
fn a_command_outside_the_sandbox_asks_and_can_be_allowed_for_good() {
    let events = replay("command-always");
    let RequestKind::Approval {
        title,
        detail,
        options,
    } = &requests(&events)[0].kind
    else {
        panic!("expected an approval");
    };
    assert_eq!(title, "this command");
    assert!(detail.contains("touch /tmp/polar-code-recording"));
    assert!(detail.ends_with("It is outside the folder."));
    assert_eq!(
        options[..],
        [Decision::Accept, Decision::AcceptAlways, Decision::Decline],
        "only what Codex offers, and always a way to say no"
    );
}

#[test]
fn an_edit_carries_its_diffs() {
    let events = replay("edit-allowed");
    let Some(ItemKind::ToolCall {
        input,
        changes,
        status,
        ..
    }) = finished(&events).first().map(|item| &item.kind)
    else {
        panic!("expected a tool call");
    };
    assert_eq!(input, "new.txt, note.txt");
    assert_eq!(*status, ToolStatus::Succeeded);
    let diffs: Vec<(&str, &str)> = changes
        .iter()
        .map(|change| (change.path.as_str(), change.diff.as_str()))
        .collect();
    assert_eq!(
        diffs,
        [
            ("new.txt", "+hello"),
            ("note.txt", "@@ -1,2 +1,2 @@\n one\n-two\n+TWO"),
        ]
    );
    assert!(requests(&events)[0].item_id.is_some());
}

#[test]
fn a_declined_edit_is_marked_denied() {
    let events = replay("edit-declined");
    assert_eq!(tools(&events)[0].3, ToolStatus::Denied);
    assert_eq!(outcomes(&events), [&TurnOutcome::Completed]);
}

#[test]
fn questions_are_answered_together() {
    let events = replay("questions");
    let prompts: Vec<&str> = requests(&events)
        .into_iter()
        .map(|request| match &request.kind {
            RequestKind::Question { prompt, typed, .. } => {
                assert!(typed, "Codex takes another answer than the ones it lists");
                prompt.as_str()
            }
            other => panic!("expected a question, got {other:?}"),
        })
        .collect();
    assert_eq!(prompts, ["Which colour?", "Which size?"]);
}

#[test]
fn an_interrupted_chat_carries_on() {
    let events = replay("interrupt");
    assert_eq!(
        outcomes(&events),
        [&TurnOutcome::Interrupted, &TurnOutcome::Completed]
    );
}

#[test]
fn a_failure_reads_as_the_reason_not_as_json() {
    let events = replay("failure");
    assert_eq!(
        outcomes(&events),
        [&TurnOutcome::Failed {
            message: "The scripted model refused.".into()
        }]
    );
}

#[test]
fn attachments_reach_codex_as_recorded() {
    replay("attachments");
}

#[test]
fn a_chat_is_resumed_by_its_thread() {
    let events = replay("resume");
    assert!(matches!(
        &events[..],
        [HarnessEvent::SessionUpdated { .. }, ..]
    ));
    assert_eq!(outcomes(&events), [&TurnOutcome::Completed]);
}

#[test]
fn the_browser_tools_ask_unless_the_chat_has_full_access() {
    let events = replay("browser-tool");
    let asked = requests(&events);
    assert_eq!(asked.len(), 2);
    assert!(asked.iter().all(|request| request.item_id.is_some()));
    let used = tools(&events);
    assert_eq!(used[0].0, "mcp__polar__browser_snapshot");
    assert!(used[0].2.unwrap().starts_with("Page: Example Domain"));
    assert_eq!(tool_kind(used[0].0), ToolKind::Web);

    assert_eq!(requests(&replay("browser-tool-session")).len(), 1);
    assert_eq!(requests(&replay("browser-tool-full-access")).len(), 0);
}

fn opened(options: SessionOptions) -> Codex {
    let mut codex = Codex::new(options);
    codex.open();
    let receive =
        |codex: &mut Codex, line: Value| codex.receive(Incoming::parse(&line.to_string()).unwrap());
    receive(&mut codex, json!({ "id": 1, "result": {} }));
    receive(
        &mut codex,
        json!({ "id": 2, "result": { "thread": { "id": "t" } } }),
    );
    codex
}

#[test]
fn an_earlier_conversation_comes_before_the_message() {
    let message = Message {
        text: "Go on".into(),
        history: Some("What was said".into()),
        ..Message::default()
    };
    let sent = opened(options()).send(&message);
    let input = sent.messages[0]["params"]["input"].as_array().unwrap();
    let texts: Vec<&Value> = input.iter().map(|part| &part["text"]).collect();
    assert_eq!(texts, ["What was said", "Go on"]);
}

#[test]
fn a_message_sent_before_the_thread_is_open_waits_for_it() {
    let mut codex = Codex::new(options());
    codex.open();
    let sent = codex.send(&"hi".into());
    assert_eq!(sent.events, [HarnessEvent::TurnStarted]);
    assert_eq!(sent.messages, Vec::<Value>::new());

    let stopped = codex.interrupt();
    assert_eq!(
        stopped.events,
        [HarnessEvent::TurnEnded {
            outcome: TurnOutcome::Interrupted
        }]
    );
    codex.send(&"again".into());
    let answer = |id: u64, result: Value| {
        Incoming::parse(&json!({ "id": id, "result": result }).to_string()).unwrap()
    };
    codex.receive(answer(1, json!({})));
    let opened = codex.receive(answer(2, json!({ "thread": { "id": "t" } })));
    assert_eq!(opened.messages.len(), 1);
    assert_eq!(opened.messages[0]["params"]["input"][0]["text"], "again");
}

#[test]
fn a_thread_that_cannot_open_fails_every_message() {
    let mut codex = Codex::new(options());
    codex.open();
    codex.send(&"hi".into());
    let refused = json!({ "id": 1, "error": { "message": "Not signed in" } });
    let failed = TurnOutcome::Failed {
        message: "Codex could not open the chat: Not signed in".into(),
    };
    let output = codex.receive(Incoming::parse(&refused.to_string()).unwrap());
    assert_eq!(outcomes(&output.events), [&failed]);
    let again = codex.send(&"hi".into());
    assert_eq!(outcomes(&again.events), [&failed]);
}

#[test]
fn stopping_before_codex_names_the_turn_stops_it_once_it_does() {
    let mut codex = opened(options());
    codex.send(&"hi".into());
    assert_eq!(codex.interrupt(), Output::default());
    let named = json!({ "id": 3, "result": { "turn": { "id": "turn-1" } } });
    let output = codex.receive(Incoming::parse(&named.to_string()).unwrap());
    assert_eq!(output.messages[0]["method"], "turn/interrupt");
    assert_eq!(output.messages[0]["params"]["turnId"], "turn-1");
}

#[test]
fn a_new_mode_and_model_apply_from_the_next_message() {
    let mut codex = opened(options());
    codex
        .set_permission_mode(PermissionMode::FullAccess)
        .unwrap();
    codex.switch_model(&RunSettings {
        model: Some("gpt-6.2-sol".into()),
        effort: Some(Effort::ExtraHigh),
        toggles: vec!["priority".into()],
    });
    let sent = codex.send(&"hi".into());
    let params = &sent.messages[0]["params"];
    assert_eq!(params["sandboxPolicy"]["type"], "dangerFullAccess");
    assert_eq!(params["approvalPolicy"], "never");
    assert_eq!(params["model"], "gpt-6.2-sol");
    assert_eq!(params["effort"], "xhigh");
    assert_eq!(params["serviceTier"], "priority");
    assert!(codex.set_permission_mode(PermissionMode::Plan).is_err());
}

#[test]
fn work_in_another_thread_is_not_shown_as_this_one() {
    let mut codex = opened(options());
    codex.send(&"hi".into());
    let elsewhere = json!({
        "method": "turn/completed",
        "params": { "threadId": "child", "turn": { "id": "x", "status": "completed" } },
    });
    let output = codex.receive(Incoming::parse(&elsewhere.to_string()).unwrap());
    assert_eq!(output, Output::default());
    assert!(codex.is_turn_active());
}

#[test]
fn a_request_the_adapter_cannot_handle_is_refused_not_ignored() {
    let mut codex = opened(options());
    let ask = |method: &str, params: Value| {
        let line = json!({ "id": 7, "method": method, "params": params });
        Incoming::parse(&line.to_string()).unwrap()
    };
    let unknown = codex.receive(ask("item/tool/call", json!({})));
    assert!(unknown.messages[0]["error"]["message"].is_string());
    let form = codex.receive(ask(
        "mcpServer/elicitation/request",
        json!({ "_meta": null }),
    ));
    assert_eq!(form.messages[0]["result"]["action"], "decline");
}

fn recorded_models() -> (Vec<Value>, Value) {
    let lines = fixture("models");
    let result = |key: &str| {
        lines
            .iter()
            .find(|(from_codex, line)| *from_codex && !line["result"][key].is_null())
            .map(|(_, line)| line["result"][key].clone())
            .unwrap()
    };
    (result("data").as_array().unwrap().clone(), result("config"))
}

#[test]
fn models_come_from_codex_with_the_users_own_defaults() {
    let (entries, config) = recorded_models();
    let listed = models(&entries, &config);
    let default: Vec<&str> = listed
        .iter()
        .filter(|model| model.is_default)
        .map(|model| model.id.as_str())
        .collect();
    assert_eq!(default, [MODEL]);
    assert_eq!(listed[0].name, "GPT-6.3-Astra");
    assert_eq!(
        listed[0].default_effort,
        Some(Effort::High),
        "from config.toml, not the model's own"
    );
    assert_eq!(listed[0].toggles[0].name, "Fast");

    let unset = models(&entries, &json!({}));
    assert_eq!(unset[0].default_effort, Some(Effort::Low));
    assert!(unset[0].is_default);

    let local = models(&entries, &json!({ "model": "my-local-model" }));
    assert_eq!(local[0].id, "my-local-model");
    assert_eq!(local.iter().filter(|model| model.is_default).count(), 1);
}
