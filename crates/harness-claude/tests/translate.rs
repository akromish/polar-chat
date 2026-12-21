//! The translator, replayed against sessions recorded from the real CLI.

use polar_core::{
    Capabilities, Decision, FileChange, HarnessEvent, Image, Item, ItemKind, PermissionMode,
    RequestKind, Response, SessionRef, ToolStatus, TurnOutcome,
};
use polar_harness_claude::translate::{PERMISSION_MODES, Translator};
use polar_harness_testkit::validate;
use serde_json::{Value, json};

const CAPABILITIES: Capabilities = Capabilities {
    resume: true,
    interrupt: true,
    permission_modes: &PERMISSION_MODES,
};

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}.jsonl", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path).unwrap()
}

/// Feeds a recorded session through a translator, doing at each point what
/// the recording shows was done, and returns every event produced. The
/// events must form a valid stream.
fn replay(name: &str) -> Vec<HarnessEvent> {
    let mut translator = Translator::new("/work", PermissionMode::Ask);
    let mut events = Vec::new();
    for raw in fixture(name).lines() {
        let entry: Value = serde_json::from_str(raw).unwrap();
        let line = &entry["line"];
        match (entry["dir"].as_str().unwrap(), line["type"].as_str()) {
            ("out", _) => {
                let output = translator.handle_line(&line.to_string());
                assert_eq!(
                    output.replies,
                    Vec::<Value>::new(),
                    "unexpected reply to {line}"
                );
                events.extend(output.events);
            }
            ("in", Some("user")) => events.extend(translator.begin_turn()),
            ("in", Some("control_response")) => {
                let response = &line["response"];
                let decision = match response["response"]["behavior"].as_str() {
                    Some("allow") => Decision::Accept,
                    _ => Decision::Decline,
                };
                let request_id = response["request_id"].as_str().unwrap();
                let (_, resolved) = translator
                    .respond(request_id, &Response::Decision(decision))
                    .unwrap();
                events.extend(resolved);
            }
            ("in", Some("control_request")) if line["request"]["subtype"] == "interrupt" => {
                assert!(translator.interrupt().is_some());
            }
            _ => {}
        }
    }
    if let Err(violation) = validate(&events, CAPABILITIES) {
        panic!("{name} does not translate to a valid stream: {violation}\n{events:#?}");
    }
    assert!(!translator.is_turn_active(), "{name} left a turn running");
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

fn completed(events: &[HarnessEvent]) -> Vec<&Item> {
    events
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::ItemCompleted { item } => Some(item),
            _ => None,
        })
        .collect()
}

fn messages(events: &[HarnessEvent]) -> Vec<&str> {
    completed(events)
        .into_iter()
        .filter_map(|item| match &item.kind {
            ItemKind::AssistantMessage { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn streamed(events: &[HarnessEvent], item_id: &str) -> String {
    events
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::TextDelta { item_id: id, delta } if id == item_id => Some(delta.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn two_text_turns() {
    let events = replay("text-two-turns");

    assert_eq!(
        outcomes(&events),
        [&TurnOutcome::Completed, &TurnOutcome::Completed]
    );
    assert_eq!(messages(&events), ["Hello from Claude.", "Second turn."]);
    // The session is reported before anything else in the turn.
    assert_eq!(events[0], HarnessEvent::TurnStarted);
    assert_eq!(
        events[1],
        HarnessEvent::SessionUpdated {
            session: SessionRef {
                native_id: "00000000-0000-4000-8000-000000000001".into(),
                resume_cursor: None,
            }
        }
    );
    // The text streamed before it completed.
    let first = completed(&events)[0];
    assert_eq!(streamed(&events, &first.id), "Hello from Claude.");
}

#[test]
fn a_tool_that_needs_no_permission() {
    let events = replay("tool-without-prompt");

    assert_eq!(outcomes(&events), [&TurnOutcome::Completed]);
    let tool = completed(&events)[0];
    assert_eq!(
        tool.kind,
        ItemKind::ToolCall {
            name: "Bash".into(),
            input: "echo polar-chat-test".into(),
            output: Some("polar-chat-test".into()),
            status: ToolStatus::Succeeded,
            changes: Vec::new(),
            images: Vec::new(),
        }
    );
    // The call was announced as running, with its input, before it finished.
    assert!(events.iter().any(|event| matches!(
        event,
        HarnessEvent::ItemStarted { item }
            if item.id == tool.id
                && matches!(&item.kind, ItemKind::ToolCall { status: ToolStatus::Running, input, .. } if input == "echo polar-chat-test")
    )));
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, HarnessEvent::RequestOpened { .. })),
        "nothing asked for permission"
    );
}

#[test]
fn a_write_that_is_allowed() {
    let events = replay("write-allowed");

    assert_eq!(outcomes(&events), [&TurnOutcome::Completed]);
    let request = events
        .iter()
        .find_map(|event| match event {
            HarnessEvent::RequestOpened { request } => Some(request),
            _ => None,
        })
        .expect("the write asks for permission");
    let tool = completed(&events)[0];
    assert_eq!(request.item_id.as_deref(), Some(tool.id.as_str()));
    assert_eq!(
        request.kind,
        RequestKind::Approval {
            title: "Write".into(),
            // Paths inside the working folder are shown relative to it.
            detail: "hello.txt".into(),
            // The CLI offered a session-wide rule, so that option is given.
            options: vec![
                Decision::Accept,
                Decision::AcceptForSession,
                Decision::Decline
            ],
        }
    );
    assert!(matches!(
        &tool.kind,
        ItemKind::ToolCall { status: ToolStatus::Succeeded, output: Some(output), .. }
            if output.starts_with("File created successfully")
    ));
}

#[test]
fn an_image_from_a_tool_and_an_edit() {
    let events = replay("image-and-edit");
    assert_eq!(outcomes(&events), [&TurnOutcome::Completed]);
    let tools: Vec<&Item> = completed(&events)
        .into_iter()
        .filter(|item| matches!(item.kind, ItemKind::ToolCall { .. }))
        .collect();
    let [read, edit] = tools.as_slice() else {
        panic!("expected two tool calls, got {tools:?}");
    };

    // Reading an image returns the image and no text.
    let ItemKind::ToolCall {
        name,
        output,
        images,
        changes,
        ..
    } = &read.kind
    else {
        unreachable!()
    };
    assert_eq!((name.as_str(), output), ("Read", &None));
    assert!(changes.is_empty());
    assert!(matches!(
        images.as_slice(),
        [Image::Inline { media_type, data }]
            if media_type == "image/png" && data.starts_with("iVBORw0KGgo")
    ));

    // The edit is announced with what it was asked to change, which is all
    // that is known while it waits for approval.
    let announced = events
        .iter()
        .find_map(|event| match event {
            HarnessEvent::ItemStarted { item } if item.id == edit.id => Some(&item.kind),
            _ => None,
        })
        .expect("the edit is announced before it runs");
    assert!(matches!(
        announced,
        ItemKind::ToolCall { changes, .. }
            if changes == &[FileChange { path: "notes.txt".into(), diff: "-two\n+TWO".into() }]
    ));
    // Once applied, it carries the real patch: line numbers and context.
    assert!(matches!(
        &edit.kind,
        ItemKind::ToolCall { status: ToolStatus::Succeeded, changes, images, .. }
            if images.is_empty() && changes == &[FileChange {
                path: "notes.txt".into(),
                diff: "@@ -1,3 +1,3 @@\n one\n-two\n+TWO\n three".into(),
            }]
    ));
}

#[test]
fn a_write_that_is_declined() {
    let events = replay("write-denied");

    assert_eq!(outcomes(&events), [&TurnOutcome::Completed]);
    let tool = completed(&events)[0];
    assert_eq!(
        tool.kind,
        ItemKind::ToolCall {
            name: "Write".into(),
            input: "hello.txt".into(),
            output: None,
            status: ToolStatus::Denied,
            // What was declined stays on show.
            changes: vec![FileChange {
                path: "hello.txt".into(),
                diff: "+hi".into(),
            }],
            images: Vec::new(),
        }
    );
    // This session included a thinking block whose text the CLI withheld.
    // It must not show up as an empty item.
    assert!(
        !events.iter().any(|event| matches!(
            event,
            HarnessEvent::ItemStarted { item } | HarnessEvent::ItemCompleted { item }
                if matches!(item.kind, ItemKind::Reasoning { .. })
        )),
        "withheld thinking is not shown"
    );
    assert_eq!(messages(&events).len(), 1);
}

#[test]
fn an_interrupted_turn() {
    let events = replay("interrupt");

    assert_eq!(outcomes(&events), [&TurnOutcome::Interrupted]);
    assert_eq!(messages(&events), ["1"], "what had streamed is kept");
}

#[test]
fn a_session_carries_on_after_an_interrupt() {
    let events = replay("resume-interrupt-continue");

    assert_eq!(
        outcomes(&events),
        [&TurnOutcome::Interrupted, &TurnOutcome::Completed]
    );
    let texts = messages(&events);
    assert!(texts[0].starts_with("1\n2\n3") && texts[0].ends_with("28"));
    assert_eq!(texts[1], "after interrupt.\nHello from Claude.");
    // Text that arrived after the interrupt was requested still counts.
    let first = completed(&events)[0];
    assert_eq!(streamed(&events, &first.id), texts[0]);
}

fn line(value: Value) -> String {
    value.to_string()
}

#[test]
fn commands_produce_the_lines_the_cli_expects() {
    assert_eq!(
        Translator::user_message("hi"),
        json!({
            "type": "user",
            "message": { "role": "user", "content": "hi" },
            "parent_tool_use_id": null,
            "session_id": "",
        })
    );

    let mut translator = Translator::new("/work", PermissionMode::Ask);
    assert_eq!(
        translator.interrupt(),
        None,
        "nothing to interrupt before a turn"
    );
    translator.begin_turn();
    assert_eq!(
        translator.interrupt().unwrap()["request"],
        json!({ "subtype": "interrupt" })
    );
}

#[test]
fn approval_answers_map_to_cli_permission_results() {
    let ask = |translator: &mut Translator, request_id: &str| {
        translator.begin_turn();
        translator.handle_line(&line(json!({
            "type": "control_request",
            "request_id": request_id,
            "request": {
                "subtype": "can_use_tool",
                "tool_name": "Bash",
                "input": { "command": "ls" },
                "tool_use_id": "toolu_1",
                "permission_suggestions": [{ "type": "setMode", "mode": "acceptEdits" }],
            },
        })))
    };

    let mut translator = Translator::new("/work", PermissionMode::Ask);
    let opened = ask(&mut translator, "r1");
    // The tool call was never announced, so the request stands alone.
    assert!(matches!(
        &opened.events[..],
        [HarnessEvent::RequestOpened { request }] if request.item_id.is_none()
    ));

    let (allow, events) = translator
        .respond("r1", &Response::Decision(Decision::Accept))
        .unwrap();
    assert_eq!(
        allow["response"],
        json!({
            "subtype": "success",
            "request_id": "r1",
            "response": { "behavior": "allow", "updatedInput": { "command": "ls" } },
        })
    );
    assert_eq!(
        events,
        [HarnessEvent::RequestResolved {
            request_id: "r1".into()
        }]
    );
    assert!(
        translator
            .respond("r1", &Response::Decision(Decision::Accept))
            .is_err(),
        "a request can only be answered once"
    );

    ask(&mut translator, "r2");
    let (for_session, _) = translator
        .respond("r2", &Response::Decision(Decision::AcceptForSession))
        .unwrap();
    assert_eq!(
        for_session["response"]["response"]["updatedPermissions"],
        json!([{ "type": "setMode", "mode": "acceptEdits" }]),
        "the CLI's own suggestion is what makes it stick"
    );

    ask(&mut translator, "r3");
    let (deny, _) = translator
        .respond("r3", &Response::Decision(Decision::Decline))
        .unwrap();
    assert_eq!(deny["response"]["response"]["behavior"], "deny");

    ask(&mut translator, "r4");
    assert!(
        translator
            .respond("r4", &Response::Answer("yes".into()))
            .is_err(),
        "an approval cannot be answered with text"
    );
}

#[test]
fn a_request_the_adapter_cannot_handle_is_refused_not_ignored() {
    let mut translator = Translator::new("/work", PermissionMode::Ask);
    let output = translator.handle_line(&line(json!({
        "type": "control_request",
        "request_id": "r9",
        "request": { "subtype": "elicitation", "message": "Sign in" },
    })));

    assert!(output.events.is_empty());
    assert_eq!(
        output.replies.len(),
        1,
        "an unanswered request would hang the CLI"
    );
    assert_eq!(output.replies[0]["response"]["subtype"], "error");
    assert_eq!(output.replies[0]["response"]["request_id"], "r9");
}

#[test]
fn a_cancelled_request_is_resolved() {
    let mut translator = Translator::new("/work", PermissionMode::Ask);
    translator.begin_turn();
    translator.handle_line(&line(json!({
        "type": "control_request",
        "request_id": "r1",
        "request": { "subtype": "can_use_tool", "tool_name": "Bash", "input": {}, "tool_use_id": "t" },
    })));
    let output = translator.handle_line(&line(json!({
        "type": "control_cancel_request",
        "request_id": "r1",
    })));
    assert_eq!(
        output.events,
        [HarnessEvent::RequestResolved {
            request_id: "r1".into()
        }]
    );
}

#[test]
fn failures_and_noise() {
    let mut translator = Translator::new("/work", PermissionMode::Ask);
    // Lines that are not JSON, or not a known kind, are ignored.
    assert_eq!(translator.handle_line("not json").events, []);
    assert_eq!(
        translator
            .handle_line(r#"{"type":"rate_limit_event"}"#)
            .events,
        []
    );
    // A result with no turn running is ignored.
    assert_eq!(
        translator
            .handle_line(r#"{"type":"result","subtype":"success","is_error":false}"#)
            .events,
        []
    );

    // An error result fails the turn with the CLI's own explanation.
    translator.begin_turn();
    let failed = translator.handle_line(&line(json!({
        "type": "result",
        "subtype": "success",
        "is_error": true,
        "result": "Credit balance is too low",
    })));
    assert_eq!(
        failed.events,
        [HarnessEvent::TurnEnded {
            outcome: TurnOutcome::Failed {
                message: "Credit balance is too low".into()
            }
        }]
    );

    // The process dying mid-turn fails the turn; dying between turns is quiet.
    translator.begin_turn();
    assert_eq!(
        translator.process_exited("Claude Code exited with status 1."),
        [HarnessEvent::TurnEnded {
            outcome: TurnOutcome::Failed {
                message: "Claude Code exited with status 1.".into()
            }
        }]
    );
    assert_eq!(translator.process_exited("again"), []);
}

#[test]
fn a_turn_the_cli_starts_by_itself_is_still_a_turn() {
    let mut translator = Translator::new("/work", PermissionMode::Ask);
    let started = translator.handle_line(&line(json!({
        "type": "stream_event",
        "event": { "type": "message_start", "message": { "id": "msg_1" } },
        "parent_tool_use_id": null,
    })));
    assert_eq!(started.events, [HarnessEvent::TurnStarted]);
}

#[test]
fn subagent_messages_are_left_out() {
    let mut translator = Translator::new("/work", PermissionMode::Ask);
    translator.begin_turn();
    let output = translator.handle_line(&line(json!({
        "type": "assistant",
        "message": { "id": "msg_sub", "content": [{ "type": "text", "text": "inner" }] },
        "parent_tool_use_id": "toolu_task",
    })));
    assert_eq!(output.events, []);
}

#[test]
fn a_completed_turn_closes_what_the_cli_left_open() {
    let mut translator = Translator::new("/work", PermissionMode::Ask);
    translator.begin_turn();
    translator.handle_line(&line(json!({
        "type": "assistant",
        "message": {
            "id": "msg_1",
            "content": [{ "type": "tool_use", "id": "toolu_1", "name": "Bash", "input": { "command": "sleep 9" } }],
        },
        "parent_tool_use_id": null,
    })));
    let ended = translator.handle_line(r#"{"type":"result","subtype":"success","is_error":false}"#);

    assert!(matches!(
        &ended.events[..],
        [
            HarnessEvent::ItemCompleted { item },
            HarnessEvent::TurnEnded { outcome: TurnOutcome::Completed },
        ] if matches!(item.kind, ItemKind::ToolCall { status: ToolStatus::Cancelled, .. })
    ));
}

fn init(mode: &str) -> String {
    line(json!({
        "type": "system",
        "subtype": "init",
        "session_id": "s1",
        "permissionMode": mode,
    }))
}

fn mode_changes(events: &[HarnessEvent]) -> Vec<PermissionMode> {
    events
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::PermissionModeChanged { mode } => Some(*mode),
            _ => None,
        })
        .collect()
}

#[test]
fn a_mode_the_cli_moves_to_by_itself_is_reported_once() {
    let mut translator = Translator::new("/work", PermissionMode::Ask);
    translator.begin_turn();

    // Nothing to report while the CLI agrees, under either of its names.
    assert_eq!(
        mode_changes(&translator.handle_line(&init("default")).events),
        []
    );
    assert_eq!(
        mode_changes(&translator.handle_line(&init("manual")).events),
        []
    );

    // The user allowed edits for the session, and the CLI switched.
    assert_eq!(
        mode_changes(&translator.handle_line(&init("acceptEdits")).events),
        [PermissionMode::AcceptEdits]
    );
    assert_eq!(
        mode_changes(&translator.handle_line(&init("acceptEdits")).events),
        []
    );

    // A CLI mode this app has no word for is not reported as something else.
    assert_eq!(
        mode_changes(&translator.handle_line(&init("dontAsk")).events),
        []
    );
}

#[test]
fn changing_mode_sends_the_clis_name_for_it() {
    let mut translator = Translator::new("/work", PermissionMode::Ask);
    let request = translator
        .set_permission_mode(PermissionMode::Plan)
        .unwrap();
    assert_eq!(
        request["request"],
        json!({ "subtype": "set_permission_mode", "mode": "plan" })
    );
    // Having asked for plan, the CLI confirming it is not news.
    translator.begin_turn();
    assert_eq!(
        mode_changes(&translator.handle_line(&init("plan")).events),
        []
    );

    // If the CLI did not go along with it, what it says wins.
    assert_eq!(
        mode_changes(&translator.handle_line(&init("default")).events),
        [PermissionMode::Ask]
    );
}

#[test]
fn full_access_cannot_be_switched_to_mid_session() {
    let mut translator = Translator::new("/work", PermissionMode::Ask);
    let error = translator
        .set_permission_mode(PermissionMode::FullAccess)
        .unwrap_err();
    assert!(
        error.to_string().contains("when a chat's session starts"),
        "{error}"
    );

    // It can be left, though.
    let mut translator = Translator::new("/work", PermissionMode::FullAccess);
    assert!(translator.set_permission_mode(PermissionMode::Ask).is_ok());
}

#[test]
fn a_plan_awaiting_approval_shows_the_plan() {
    let mut translator = Translator::new("/work", PermissionMode::Plan);
    translator.begin_turn();
    let output = translator.handle_line(&line(json!({
        "type": "control_request",
        "request_id": "r1",
        "request": {
            "subtype": "can_use_tool",
            "tool_name": "ExitPlanMode",
            "input": { "plan": "1. Read the code\n2. Fix the bug" },
            "tool_use_id": "toolu_1",
        },
    })));
    assert!(matches!(
        &output.events[..],
        [HarnessEvent::RequestOpened { request }]
            if matches!(&request.kind, RequestKind::Approval { detail, .. } if detail.starts_with("1. Read the code"))
    ));
}
