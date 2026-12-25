use std::path::Path;

use polar_core::{
    Capabilities, Decision, Effort, HarnessEvent, Item, ItemKind, Message, PermissionMode, Request,
    RequestKind, Response, RunSettings, SessionOptions, SessionRef, ToolKind, ToolServer,
    ToolStatus, TurnOutcome, Upload,
};
use polar_harness_acp::translate::{Acp, file_uri, models, tool_kind};
use polar_harness_testkit::{PIXEL, validate};
use polar_json_rpc::{Incoming, Output, Protocol};
use serde_json::{Value, json};

const CAPABILITIES: Capabilities = Capabilities {
    resume: true,
    interrupt: true,
    switch_model: true,
    permission_modes: &[],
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
        model: None,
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
    let session = sent("session/resume").or(sent("session/new")).unwrap();
    let configured = sent("session/set_config_option").is_some();
    SessionOptions {
        model: configured.then(|| "scripted/large".to_owned()),
        effort: configured.then_some(Effort::High),
        resume: session["sessionId"].as_str().map(|id| SessionRef {
            native_id: id.to_owned(),
            resume_cursor: None,
        }),
        tools: session["mcpServers"][0]["command"]
            .as_str()
            .map(|command| ToolServer {
                name: "polar".into(),
                command: command.into(),
                args: Vec::new(),
            }),
        ..options()
    }
}

fn recorded_message(params: &Value) -> Message {
    let mut message = Message::default();
    for block in params["prompt"].as_array().unwrap() {
        match block["type"].as_str().unwrap() {
            "text" => message.text = block["text"].as_str().unwrap().to_owned(),
            "image" => message
                .uploads
                .extend(Upload::from_image("pixel.png", png(block))),
            _ => message.uploads.push(Upload::File {
                path: "/work/note.txt".into(),
            }),
        }
    }
    message
}

fn png(block: &Value) -> Vec<u8> {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD
        .decode(block["data"].as_str().unwrap())
        .unwrap()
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
fn a_steer_shows_before_the_step_that_read_it() {
    assert_eq!(
        told(&replay("steer-tool")),
        [
            "tool Succeeded",
            "took steer-1",
            "said Waited. Done.",
            "Completed"
        ]
    );
    assert_eq!(
        told(&replay("steer-text")),
        [
            "said one two three",
            "took steer-1",
            "said three two one",
            "Completed"
        ]
    );
}

#[test]
fn a_steer_opencode_keeps_after_a_stop_is_not_offered_again() {
    assert_eq!(
        told(&replay("steer-interrupt")),
        [
            "tool Succeeded",
            "took steer-1",
            "Interrupted",
            "said Carried on.",
            "Completed"
        ]
    );
}

fn replay(name: &str) -> Vec<HarnessEvent> {
    let lines = fixture(name);
    let mut acp = Acp::new("OpenCode", recorded_options(&lines));
    let mut events = Vec::new();
    let mut open: Vec<Request> = Vec::new();
    let mut sent = acp.open().messages;
    for (from_agent, line) in &lines {
        let output = match (from_agent, line["method"].as_str()) {
            (true, _) => acp.receive(Incoming::parse(&line.to_string()).unwrap()),
            (false, Some("session/prompt")) if acp.is_turn_active() => acp
                .steer("steer-1", &recorded_message(&line["params"]))
                .unwrap(),
            (false, Some("session/prompt")) => acp.send(&recorded_message(&line["params"])),
            (false, Some("session/cancel")) => acp.interrupt(),
            (false, Some(_)) => Output::default(),
            (false, None) if line["error"].is_object() => Output::default(),
            (false, None) => {
                let decision = match line["result"]["outcome"]["optionId"].as_str() {
                    Some("once") => Decision::Accept,
                    Some("always") => Decision::AcceptAlways,
                    _ => Decision::Decline,
                };
                acp.respond(&open.remove(0).id, &Response::Decision(decision))
                    .unwrap()
            }
        };
        for event in &output.events {
            if let HarnessEvent::RequestOpened { request } = event {
                open.push(request.clone());
            }
        }
        sent.extend(output.messages);
        events.extend(output.events);
        if !from_agent {
            assert!(!sent.is_empty(), "{name}: the adapter did not send {line}");
            assert_eq!(sent.remove(0), *line, "{name}: the agent was sent this");
        }
    }
    assert_eq!(sent, Vec::<Value>::new(), "{name}: the adapter sent more");
    if let Err(violation) = validate(&events, CAPABILITIES) {
        panic!("{name} does not translate to a valid stream: {violation}\n{events:#?}");
    }
    assert!(!acp.is_turn_active(), "{name} left a turn running");
    events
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

fn finished(events: &[HarnessEvent]) -> Vec<&ItemKind> {
    events
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::ItemCompleted {
                item: Item { kind, .. },
            } => Some(kind),
            _ => None,
        })
        .collect()
}

fn tools(events: &[HarnessEvent]) -> Vec<(&str, &str, Option<&str>, ToolStatus)> {
    finished(events)
        .into_iter()
        .filter_map(|kind| match kind {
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

fn approvals(events: &[HarnessEvent]) -> Vec<(&str, &str, &[Decision])> {
    events
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::RequestOpened { request } => match &request.kind {
                RequestKind::Approval {
                    title,
                    detail,
                    options,
                } => Some((title.as_str(), detail.as_str(), options.as_slice())),
                RequestKind::Question { .. } => None,
            },
            _ => None,
        })
        .collect()
}

#[test]
fn text_and_thoughts_become_separate_items() {
    let events = replay("text-two-turns");
    let said = |text: &str| ItemKind::AssistantMessage { text: text.into() };
    assert_eq!(
        finished(&events),
        [
            &ItemKind::Reasoning {
                text: "Greeting them.".into()
            },
            &said("Hello there."),
            &said("Hello again."),
        ]
    );
    assert_eq!(
        outcomes(&events),
        [&TurnOutcome::Completed, &TurnOutcome::Completed]
    );
}

#[test]
fn a_command_asks_shows_its_output_and_a_failure_is_marked() {
    let events = replay("command");
    assert_eq!(
        approvals(&events),
        [(
            "this command",
            "cat note.txt",
            &[Decision::Accept, Decision::AcceptAlways, Decision::Decline][..]
        )]
    );
    let tools = tools(&events);
    assert_eq!(
        tools[0],
        (
            "Command",
            "cat note.txt",
            Some("one\ntwo\n"),
            ToolStatus::Succeeded
        )
    );
    assert_eq!(
        (tools[1].0, tools[1].1, tools[1].3),
        ("Read", "missing.txt", ToolStatus::Failed)
    );
}

#[test]
fn a_running_tool_already_says_what_it_does() {
    let events = replay("command");
    let started = events.iter().find_map(|event| match event {
        HarnessEvent::ItemStarted { item } => match &item.kind {
            ItemKind::ToolCall { input, .. } => Some(input.as_str()),
            _ => None,
        },
        _ => None,
    });
    assert_eq!(started, Some("cat note.txt"));
    let described: Vec<&str> = finished(&events)
        .into_iter()
        .filter_map(ItemKind::description)
        .collect();
    assert_eq!(described, ["Show"]);
}

#[test]
fn always_allowing_is_passed_on_and_not_asked_again() {
    let events = replay("command-always");
    assert_eq!(approvals(&events).len(), 1);
    assert_eq!(tools(&events).len(), 2);
}

#[test]
fn an_edit_carries_a_diff_with_its_real_line_numbers() {
    let events = replay("edit-allowed");
    let Some(ItemKind::ToolCall {
        name,
        input,
        changes,
        ..
    }) = finished(&events)
        .into_iter()
        .find(|kind| matches!(kind, ItemKind::ToolCall { name, .. } if name == "Edit"))
    else {
        panic!("expected an edit");
    };
    assert_eq!((name.as_str(), input.as_str()), ("Edit", "note.txt"));
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].path, "note.txt");
    assert_eq!(changes[0].diff, "@@ -1,2 +1,2 @@\n one\n-two\n+TWO");
    assert_eq!(approvals(&events)[0].0, "this edit");
}

#[test]
fn a_declined_edit_is_marked_denied() {
    let events = replay("edit-declined");
    let edit = tools(&events)
        .into_iter()
        .find(|tool| tool.0 == "Edit")
        .unwrap();
    assert_eq!((edit.2, edit.3), (None, ToolStatus::Denied));
}

#[test]
fn an_interrupted_chat_carries_on() {
    assert_eq!(
        outcomes(&replay("interrupt")),
        [&TurnOutcome::Interrupted, &TurnOutcome::Completed]
    );
}

#[test]
fn a_failure_gives_the_agents_reason() {
    let events = replay("failure");
    let [TurnOutcome::Failed { message }] = outcomes(&events)[..] else {
        panic!("expected one failed turn");
    };
    assert!(message.contains("The scripted model refused."), "{message}");
}

#[test]
fn attachments_and_the_chosen_model_reach_the_agent_as_recorded() {
    replay("attachments");
    replay("switch-model");
}

#[test]
fn a_chat_is_resumed_by_its_session() {
    assert_eq!(outcomes(&replay("resume")), [&TurnOutcome::Completed]);
}

#[test]
fn the_browser_tools_are_known_as_such() {
    let events = replay("browser-tool");
    let (name, _, output, _) = tools(&events)[0];
    assert_eq!(name, "polar_browser_snapshot");
    assert_eq!(tool_kind(name), ToolKind::Web);
    assert!(output.unwrap().contains("Example Domain"));
}

fn answer(id: u64, result: Value) -> Incoming {
    Incoming::parse(&json!({ "id": id, "result": result }).to_string()).unwrap()
}

fn refusal(id: u64, error: Value) -> Incoming {
    Incoming::parse(&json!({ "id": id, "error": error }).to_string()).unwrap()
}

fn opened(agent: Value) -> Acp {
    let mut acp = Acp::new("Agent", options());
    acp.open();
    acp.receive(answer(1, agent));
    acp.receive(answer(2, json!({ "sessionId": "s" })));
    acp
}

fn update(update: Value) -> Incoming {
    let line = json!({
        "method": "session/update",
        "params": { "sessionId": "s", "update": update },
    });
    Incoming::parse(&line.to_string()).unwrap()
}

#[test]
fn an_agent_that_needs_a_sign_in_says_how() {
    let mut acp = Acp::new("Agent", options());
    acp.open();
    acp.send(&"hi".into());
    acp.receive(answer(
        1,
        json!({
            "protocolVersion": 1,
            "authMethods": [{ "id": "a", "name": "Login", "description": "Run `agent login`" }],
        }),
    ));
    let output = acp.receive(refusal(
        2,
        json!({ "code": -32000, "message": "Authentication required" }),
    ));
    let failed = TurnOutcome::Failed {
        message: "Agent needs you to sign in: Run `agent login`.".into(),
    };
    assert_eq!(outcomes(&output.events), [&failed]);
    assert_eq!(outcomes(&acp.send(&"hi".into()).events), [&failed]);
}

#[test]
fn an_agent_of_another_protocol_version_is_refused() {
    let mut acp = Acp::new("Agent", options());
    acp.open();
    acp.send(&"hi".into());
    let output = acp.receive(answer(1, json!({ "protocolVersion": 2 })));
    assert!(matches!(
        outcomes(&output.events)[..],
        [TurnOutcome::Failed { .. }]
    ));
}

#[test]
fn an_agent_that_cannot_resume_loads_and_the_replayed_history_is_not_shown_again() {
    let mut acp = Acp::new(
        "Agent",
        SessionOptions {
            resume: Some(SessionRef {
                native_id: "s".into(),
                resume_cursor: None,
            }),
            ..options()
        },
    );
    acp.open();
    acp.send(&"hi".into());
    let load = acp.receive(answer(
        1,
        json!({ "protocolVersion": 1, "agentCapabilities": { "loadSession": true } }),
    ));
    assert_eq!(load.messages[0]["method"], "session/load");
    let history = acp.receive(update(json!({
        "sessionUpdate": "agent_message_chunk",
        "content": { "type": "text", "text": "Earlier" },
    })));
    assert_eq!(history, Output::default());
    let ready = acp.receive(answer(2, json!({})));
    assert_eq!(ready.messages[0]["method"], "session/prompt");
}

#[test]
fn an_earlier_conversation_comes_before_the_message() {
    let message = Message {
        text: "Go on".into(),
        history: Some("What was said".into()),
        ..Message::default()
    };
    let sent = opened(json!({ "protocolVersion": 1 })).send(&message);
    let prompt = sent.messages[0]["params"]["prompt"].as_array().unwrap();
    let texts: Vec<&Value> = prompt.iter().map(|part| &part["text"]).collect();
    assert_eq!(texts, ["What was said", "Go on"]);
}

#[test]
fn an_agent_without_images_gets_the_file_or_says_no() {
    let mut acp = opened(json!({ "protocolVersion": 1 }));
    let pasted = Message {
        text: "look".into(),
        uploads: Upload::from_image("pixel.png", PIXEL.to_vec())
            .into_iter()
            .collect(),
        ..Message::default()
    };
    let output = acp.send(&pasted);
    assert_eq!(
        outcomes(&output.events),
        [&TurnOutcome::Failed {
            message: "Agent does not take images.".into()
        }]
    );

    let mut dropped = pasted;
    if let Some(Upload::Image(image)) = dropped.uploads.first_mut() {
        image.original = Some("/work/my pixel.png".into());
    }
    let output = acp.send(&dropped);
    assert_eq!(
        output.messages[0]["params"]["prompt"][0],
        json!({
            "type": "resource_link",
            "uri": "file:///work/my%20pixel.png",
            "name": "my pixel.png",
        })
    );
}

#[test]
fn stopping_a_turn_withdraws_what_it_asked() {
    let mut acp = opened(json!({ "protocolVersion": 1 }));
    acp.send(&"hi".into());
    let ask = json!({
        "id": 9,
        "method": "session/request_permission",
        "params": {
            "sessionId": "s",
            "toolCall": { "toolCallId": "t", "title": "rm", "kind": "execute" },
            "options": [{ "optionId": "yes", "name": "Yes", "kind": "allow_once" }],
        },
    });
    let ask = Incoming::parse(&ask.to_string()).unwrap();
    let asked = acp.receive(ask.clone());
    assert_eq!(
        approvals(&asked.events)[0].2,
        [Decision::Accept, Decision::Decline],
        "there is always a way to say no"
    );
    let stopped = acp.interrupt();
    assert_eq!(stopped.messages[0]["method"], "session/cancel");
    assert_eq!(
        stopped.messages[1]["result"]["outcome"]["outcome"],
        "cancelled"
    );
    let late = acp.receive(ask);
    assert_eq!(late.events, [], "a question after stopping is not shown");
    assert_eq!(
        late.messages[0]["result"]["outcome"]["outcome"],
        "cancelled"
    );
}

#[test]
fn a_model_picked_mid_turn_waits_for_the_turn_to_end() {
    let mut acp = Acp::new("Agent", options());
    acp.open();
    acp.receive(answer(1, json!({ "protocolVersion": 1 })));
    let options = json!([{
        "id": "m",
        "category": "model",
        "type": "select",
        "currentValue": "a",
        "options": [{ "group": "g", "name": "G", "options": [
            { "value": "a", "name": "A" },
            { "value": "b", "name": "B" },
        ] }],
    }]);
    assert_eq!(models(&options).len(), 2, "grouped choices are flattened");
    acp.receive(answer(
        2,
        json!({ "sessionId": "s", "configOptions": options }),
    ));
    acp.send(&"hi".into());
    let switched = acp.switch_model(&RunSettings {
        model: Some("b".into()),
        ..RunSettings::default()
    });
    assert_eq!(switched, Output::default());
    let ended = acp.receive(answer(3, json!({ "stopReason": "end_turn" })));
    assert_eq!(outcomes(&ended.events), [&TurnOutcome::Completed]);
    assert_eq!(ended.messages[0]["params"]["configId"], "m");
    assert_eq!(ended.messages[0]["params"]["value"], "b");

    acp.send(&"next".into());
    let refused = acp.receive(refusal(4, json!({ "message": "No such model" })));
    let [TurnOutcome::Failed { message }] = outcomes(&refused.events)[..] else {
        panic!("a refused model is reported");
    };
    assert!(message.contains("No such model"));
}

#[test]
fn a_level_that_is_no_longer_wanted_goes_back_to_the_agents_own() {
    let recorded = fixture("models");
    let listed = recorded
        .iter()
        .find_map(|(_, line)| line["result"]["configOptions"].as_array())
        .unwrap();
    let with_level = |level: &str| {
        let mut options = Value::Array(listed.clone());
        options[1]["currentValue"] = json!(level);
        options
    };
    assert_eq!(listed[1]["currentValue"], "default");

    let mut acp = Acp::new(
        "Agent",
        SessionOptions {
            effort: Some(Effort::High),
            ..options()
        },
    );
    acp.open();
    acp.receive(answer(1, json!({ "protocolVersion": 1 })));
    let opened = json!({ "sessionId": "s", "configOptions": listed });
    let raised = acp.receive(answer(2, opened.clone()));
    assert_eq!(raised.messages[0]["params"]["configId"], "effort");
    assert_eq!(raised.messages[0]["params"]["value"], "high");
    acp.receive(answer(3, json!({ "configOptions": with_level("high") })));

    let lowered = acp.switch_model(&RunSettings::default());
    assert_eq!(lowered.messages[0]["params"]["configId"], "effort");
    assert_eq!(lowered.messages[0]["params"]["value"], "default");
    acp.receive(answer(4, json!({ "configOptions": with_level("default") })));
    assert_eq!(
        acp.switch_model(&RunSettings::default()),
        Output::default(),
        "it is already there"
    );

    let mut plain = Acp::new("Agent", options());
    plain.open();
    plain.receive(answer(1, json!({ "protocolVersion": 1 })));
    let quiet = plain.receive(answer(2, opened));
    assert!(quiet.messages.is_empty(), "a new session is left as it is");
}

#[test]
fn a_path_becomes_a_uri() {
    assert_eq!(
        file_uri(Path::new("/a b/c#d/é.txt")),
        "file:///a%20b/c%23d/%C3%A9.txt"
    );
}
