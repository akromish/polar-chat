use polar_core::{
    BackgroundOutcome, Capabilities, Decision, Effort, FileChange, HarnessEvent, Image,
    ImageUpload, Item, ItemKind, Message, Model, PermissionMode, PlanStatus, RequestKind, Response,
    RunSettings, SessionRef, ToolStatus, TurnOutcome, Upload,
};
use polar_harness_claude::translate::{
    Aside, PERMISSION_MODES, Translator, cli_effort, completion, listed_model_ids, models,
    settings_flag, usage_limits,
};
use polar_harness_testkit::{PIXEL, validate};
use serde_json::{Value, json};

const CAPABILITIES: Capabilities = Capabilities {
    resume: true,
    interrupt: true,
    switch_model: true,
    permission_modes: &PERMISSION_MODES,
    app_tools: false,
    rewind: false,
    usage: false,
    steer: true,
    background: true,
    plan: true,
};

fn fixture(name: &str) -> String {
    let path = format!("{}/tests/fixtures/{name}.jsonl", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(path).unwrap()
}

fn replay(name: &str) -> Vec<HarnessEvent> {
    replay_with(name, CAPABILITIES)
}

fn replay_with(name: &str, capabilities: Capabilities) -> Vec<HarnessEvent> {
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
            ("in", Some("user")) if line["uuid"].is_string() => {
                let text = line["message"]["content"].as_str().unwrap();
                let sent = translator
                    .steer(line["uuid"].as_str().unwrap(), &text.into())
                    .unwrap();
                assert_eq!(sent, *line);
            }
            ("in", Some("user")) => events.extend(translator.begin_turn()),
            ("in", Some("control_response"))
                if line["response"]["response"]["updatedInput"]["answers"].is_object() =>
            {
                let (reply, resolved) = answer_as_recorded(&mut translator, line);
                assert_eq!(reply["response"], line["response"]);
                events.extend(resolved);
            }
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
            ("in", Some("control_request")) if line["request"]["subtype"] == "background_tasks" => {
                let aside = translator.move_aside();
                let sent: Vec<&Value> = aside.lines.iter().map(|line| &line["request"]).collect();
                assert_eq!(sent, [&line["request"]]);
                assert!(aside.goes_on, "the message is not read yet");
            }
            ("in", Some("control_request")) if line["request"]["subtype"] == "stop_task" => {
                let id = line["request"]["task_id"].as_str().unwrap();
                assert_eq!(Translator::stop_background(id)["request"], line["request"]);
            }
            ("in", Some("control_request")) if line["request"]["subtype"] == "interrupt" => {
                let lines = translator.interrupt();
                let recorded: Vec<Value> = fixture(name)
                    .lines()
                    .map(|raw| serde_json::from_str::<Value>(raw).unwrap())
                    .filter(|entry| {
                        entry["dir"] == "in" && entry["line"]["type"] == *"control_request"
                    })
                    .map(|mut entry| entry["line"]["request"].take())
                    .filter(|request| request["subtype"] != "initialize")
                    .collect();
                let sent: Vec<&Value> = lines.iter().map(|line| &line["request"]).collect();
                assert_eq!(sent, recorded.iter().collect::<Vec<_>>());
            }
            _ => {}
        }
    }
    if let Err(violation) = validate(&events, capabilities) {
        panic!("{name} does not translate to a valid stream: {violation}\n{events:#?}");
    }
    assert!(!translator.is_turn_active(), "{name} left a turn running");
    assert_eq!(
        translator.move_aside(),
        Aside::default(),
        "{name} leaves nothing to move aside"
    );
    events
}

fn answer_as_recorded(translator: &mut Translator, line: &Value) -> (Value, Vec<HarnessEvent>) {
    let control_id = line["response"]["request_id"].as_str().unwrap();
    let input = &line["response"]["response"]["updatedInput"];
    let mut events = Vec::new();
    let mut reply = None;
    for (index, question) in input["questions"].as_array().unwrap().iter().enumerate() {
        assert_eq!(reply, None, "the CLI is answered once, with everything");
        let answer = &input["answers"][question["question"].as_str().unwrap()];
        let answer = answer.as_str().unwrap().split(", ").map(str::to_owned);
        let (line, resolved) = translator
            .respond(
                &format!("{control_id}/{index}"),
                &Response::Answer(answer.collect()),
            )
            .unwrap();
        events.extend(resolved);
        reply = line;
    }
    (reply.expect("the last answer is sent on"), events)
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
            HarnessEvent::BackgroundChanged { tasks } => {
                let told = tasks.iter().map(|task| match &task.command {
                    Some(command) => format!("{}: {command}", task.label),
                    None => task.label.clone(),
                });
                Some(format!("background {:?}", told.collect::<Vec<_>>()))
            }
            HarnessEvent::BackgroundEnded { outcome, .. } => Some(format!("ended {outcome:?}")),
            HarnessEvent::TurnEnded { outcome } => Some(format!("{outcome:?}")),
            _ => None,
        })
        .collect()
}

const STEER: &str = "01900000-0000-7000-8000-000000000001";

#[test]
fn a_steer_is_read_after_the_tool_that_was_running() {
    assert_eq!(
        told(&replay("steer-tool")),
        [
            "tool Succeeded",
            &format!("took {STEER}"),
            "said Reply 2.",
            "Completed"
        ]
    );
}

#[test]
fn a_steer_moves_the_running_command_aside_and_is_read_in_the_same_turn() {
    assert_eq!(
        told(&replay("steer-aside")),
        [
            "background [\"Run it\"]",
            "tool Succeeded",
            "background [\"Run it: sleep 6; echo ok\"]",
            &format!("took {STEER}"),
            "said Reply 2.",
            "Completed",
            "ended Completed",
            "background []",
            "said Reply 3.",
            "Completed"
        ]
    );
}

#[test]
fn a_command_that_cannot_move_aside_is_asked_about_only_so_often() {
    let mut translator = Translator::new("/work", PermissionMode::Ask);
    assert_eq!(translator.move_aside(), Aside::default(), "nothing runs");
    let mut steered = false;
    for raw in fixture("steer-aside").lines() {
        let entry: Value = serde_json::from_str(raw).unwrap();
        let line = &entry["line"];
        match (entry["dir"].as_str().unwrap(), line["type"].as_str()) {
            ("out", Some("assistant")) => {
                translator.handle_line(&line.to_string());
                assert_eq!(
                    translator.move_aside(),
                    Aside::default(),
                    "a command is left alone until a message waits behind it"
                );
            }
            ("in", Some("user")) if line["uuid"].is_string() => {
                translator.steer(STEER, &"Also say done.".into()).unwrap();
                steered = true;
                break;
            }
            ("in", Some("user")) => drop(translator.begin_turn()),
            _ => {}
        }
    }
    assert!(steered);
    assert!(translator.begin_moving_aside());
    assert!(!translator.begin_moving_aside(), "one asks at a time");
    let asked: Vec<usize> = (0..20)
        .map(|_| translator.move_aside().lines.len())
        .collect();
    assert_eq!(asked.iter().sum::<usize>(), 15);
    assert!(
        translator.move_aside().goes_on,
        "it still waits for a command that starts later"
    );
    translator.interrupt();
    assert_eq!(translator.move_aside(), Aside::default());
    assert!(translator.begin_moving_aside(), "the next steer asks again");
}

#[test]
fn a_steer_that_misses_the_reply_still_belongs_to_the_turn() {
    assert_eq!(
        told(&replay("steer-text")),
        [
            "said Reply 1.",
            &format!("took {STEER}"),
            "said Reply 2.",
            "Completed"
        ]
    );
}

#[test]
fn background_work_outlives_its_turn_and_its_end_starts_another() {
    assert_eq!(
        told(&replay("background")),
        [
            r#"background ["Run it"]"#,
            "tool Succeeded",
            r#"background ["Run it: sleep 2; echo done"]"#,
            "said Reply 2.",
            "Completed",
            "ended Completed",
            "background []",
            "said Reply 3.",
            "Completed"
        ]
    );
}

#[test]
fn background_work_says_where_its_output_is_and_that_it_failed() {
    let events = replay("background-failed");
    let outputs: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::BackgroundChanged { tasks } => tasks.first()?.output.clone(),
            _ => None,
        })
        .collect();
    let [output] = outputs.as_slice() else {
        panic!("one report has the output, not {outputs:?}");
    };
    assert!(output.is_absolute() && output.extension().is_some_and(|end| end == "output"));
    assert!(events.iter().any(|event| matches!(
        event,
        HarnessEvent::BackgroundEnded {
            outcome: BackgroundOutcome::Failed,
            ..
        }
    )));
}

#[test]
fn stopped_background_work_starts_no_turn() {
    assert_eq!(
        told(&replay("background-stopped")),
        [
            r#"background ["Run it"]"#,
            "tool Succeeded",
            r#"background ["Run it: sleep 30; echo done"]"#,
            "said Reply 2.",
            "Completed",
            "ended Stopped",
            "background []"
        ]
    );
}

#[test]
fn stopping_takes_an_unread_steer_back() {
    assert_eq!(
        told(&replay("steer-stopped")),
        ["tool Failed", "Interrupted", "said Reply 2.", "Completed"]
    );
}

#[test]
fn a_cli_that_does_not_report_steers_does_not_hold_the_turn_open() {
    let mut translator = Translator::new("/work", PermissionMode::Ask);
    assert!(translator.steer(STEER, &"early".into()).is_err());
    let mut events = translator.begin_turn();
    translator.steer(STEER, &"and this".into()).unwrap();
    let mut asked = Vec::new();
    for raw in fixture("steer-text").lines() {
        let entry: Value = serde_json::from_str(raw).unwrap();
        if entry["dir"] == "out" && entry["line"]["type"] != "command_lifecycle" {
            let output = translator.handle_line(&entry["line"].to_string());
            events.extend(output.events);
            asked.extend(output.replies);
        }
        if entry["line"]["type"] == "result" {
            break;
        }
    }
    assert!(translator.is_turn_active());
    let [question] = asked.as_slice() else {
        panic!("expected one question, got {asked:?}");
    };
    let answer = json!({
        "type": "control_response",
        "response": { "subtype": "success", "request_id": question["request_id"], "response": {} },
    });
    events.extend(translator.handle_line(&answer.to_string()).events);
    assert_eq!(
        told(&events),
        ["said Reply 1.", &format!("took {STEER}"), "Completed"]
    );
    assert_eq!(validate(&events, CAPABILITIES), Ok(()));
}

#[test]
fn two_text_turns() {
    let events = replay("text-two-turns");

    assert_eq!(
        outcomes(&events),
        [&TurnOutcome::Completed, &TurnOutcome::Completed]
    );
    assert_eq!(messages(&events), ["Hello from Claude.", "Second turn."]);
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
    let first = completed(&events)[0];
    assert_eq!(streamed(&events, &first.id), "Hello from Claude.");
}

#[test]
fn each_turn_reports_the_message_it_ended_on() {
    let events = replay_with(
        "message-ids",
        Capabilities {
            rewind: true,
            ..CAPABILITIES
        },
    );
    let ids: Vec<Value> = fixture("message-ids")
        .lines()
        .map(|raw| serde_json::from_str::<Value>(raw).unwrap()["line"]["uuid"].take())
        .filter(|id| !id.is_null())
        .collect();
    assert_eq!(ids.len(), 2);

    let before_the_end: Vec<Option<String>> = events
        .windows(2)
        .filter(|pair| matches!(pair[1], HarnessEvent::TurnEnded { .. }))
        .map(|pair| match &pair[0] {
            HarnessEvent::SessionUpdated { session } => session.resume_cursor.clone(),
            other => panic!("expected the session, got {other:?}"),
        })
        .collect();
    assert_eq!(
        before_the_end,
        [ids[0].as_str(), ids[1].as_str()].map(|id| id.map(str::to_owned))
    );
}

#[test]
fn a_subagents_messages_do_not_move_where_the_session_is() {
    let resumed = SessionRef {
        native_id: "s".into(),
        resume_cursor: Some("mine".into()),
    };
    let mut translator =
        Translator::new("/work", PermissionMode::Ask).resuming(Some(resumed.clone()));
    let line = json!({
        "type": "assistant", "uuid": "theirs", "parent_tool_use_id": "toolu_1",
        "message": { "id": "msg_1", "content": [] },
    });
    translator.handle_line(&line.to_string());
    let init = json!({ "type": "system", "subtype": "init", "session_id": "s" });
    assert_eq!(
        translator.handle_line(&init.to_string()).events,
        [HarnessEvent::SessionUpdated { session: resumed }]
    );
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
            input: "echo polar-code-test".into(),
            description: Some("Echo the test string".into()),
            output: Some("polar-code-test".into()),
            status: ToolStatus::Succeeded,
            changes: Vec::new(),
            images: Vec::new(),
        }
    );
    assert!(events.iter().any(|event| matches!(
        event,
        HarnessEvent::ItemStarted { item }
            if item.id == tool.id
                && matches!(&item.kind, ItemKind::ToolCall { status: ToolStatus::Running, input, .. } if input == "echo polar-code-test")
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
            detail: "hello.txt".into(),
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

fn recorded_answers(name: &str) -> Vec<Value> {
    fixture(name)
        .lines()
        .map(|raw| serde_json::from_str::<Value>(raw).unwrap())
        .filter(|entry| entry["dir"] == "out")
        .map(|entry| entry["line"]["response"]["response"].clone())
        .collect()
}

#[test]
fn the_cli_says_which_models_it_has_and_what_each_defaults_to() {
    let answers = recorded_answers("models");
    let (initialize, settings) = (&answers[0], &answers[1]);
    let per_model: Vec<Value> = answers[2..].iter().skip(1).step_by(2).cloned().collect();
    assert_eq!(
        listed_model_ids(initialize),
        ["opus", "fable", "sonnet", "haiku"],
        "the entry that only names the default is left out"
    );

    let listed = models(initialize, settings, &per_model);
    let all_levels = vec![
        Effort::Low,
        Effort::Medium,
        Effort::High,
        Effort::ExtraHigh,
        Effort::Max,
    ];
    let toggle_ids = |model: &Model| -> Vec<String> {
        model
            .toggles
            .iter()
            .map(|toggle| toggle.id.clone())
            .collect()
    };
    assert_eq!(listed.len(), 4);
    assert_eq!(listed[0].id, "opus");
    assert_eq!(listed[0].name, "Opus 5.5");
    assert_eq!(listed[0].description, "For complex work and everyday tasks");
    assert_eq!(listed[0].efforts, all_levels);
    assert_eq!(listed[0].default_effort, Some(Effort::High));
    assert_eq!(toggle_ids(&listed[0]), ["ultracode", "fast"]);
    assert_eq!(listed[1].name, "Fable 5.2");
    assert_eq!(listed[1].default_effort, Some(Effort::Medium));
    assert_eq!(
        toggle_ids(&listed[3]),
        ["ultracode"],
        "haiku has no fast mode"
    );
    let defaults: Vec<bool> = listed.iter().map(|model| model.is_default).collect();
    assert_eq!(defaults, [true, false, false, false]);
    assert_eq!(cli_effort(Effort::ExtraHigh), "xhigh");
}

#[test]
fn the_cli_reports_how_much_of_each_limit_is_used() {
    const HOUR: u64 = 3_600_000;
    let limits = usage_limits(&recorded_answers("usage")[0]);
    let summary: Vec<(&str, Option<u64>)> = limits
        .iter()
        .map(|limit| (limit.name.as_str(), limit.window_millis))
        .collect();
    assert_eq!(
        summary,
        [
            ("Session", Some(5 * HOUR)),
            ("Weekly", Some(7 * 24 * HOUR)),
            ("Fable", Some(7 * 24 * HOUR)),
        ]
    );
    for limit in &limits {
        assert!((0. ..=100.).contains(&limit.used_percent), "{limit:?}");
        assert!(limit.resets_at.is_some(), "{limit:?}");
    }
}

#[test]
fn an_account_without_a_plan_has_no_limits() {
    let answer = recorded_answers("usage-without-plan");
    assert_eq!(answer[0]["rate_limits_available"], false);
    assert_eq!(usage_limits(&answer[0]), []);
}

#[test]
fn a_model_list_with_gaps_is_still_read() {
    let empty = serde_json::json!({});
    assert_eq!(models(&empty, &empty, &[]), []);

    let odd = serde_json::json!({ "models": [
        { "displayName": "No value" },
        { "value": "bare", "supportedEffortLevels": ["high", "turbo"] },
    ]});
    assert_eq!(
        models(&odd, &empty, &[]),
        [Model {
            id: "bare".into(),
            name: "bare".into(),
            description: String::new(),
            is_default: false,
            efforts: vec![Effort::High],
            default_effort: None,
            toggles: Vec::new(),
        }]
    );
    let unsupported = serde_json::json!({ "applied": { "effort": "max" } });
    assert_eq!(models(&odd, &empty, &[unsupported])[0].default_effort, None);
}

#[test]
fn switches_become_one_settings_argument() {
    assert_eq!(settings_flag(&[]), None);
    assert_eq!(settings_flag(&["unknown".into()]), None);
    let both: Value =
        serde_json::from_str(&settings_flag(&["fast".into(), "ultracode".into()]).unwrap())
            .unwrap();
    assert_eq!(
        both,
        serde_json::json!({ "fastMode": true, "ultracode": true })
    );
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
            description: None,
            output: None,
            status: ToolStatus::Denied,
            changes: vec![FileChange {
                path: "hello.txt".into(),
                diff: "+hi".into(),
            }],
            images: Vec::new(),
        }
    );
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
    let first = completed(&events)[0];
    assert_eq!(streamed(&events, &first.id), texts[0]);
}

fn pixel(original: Option<&str>) -> Upload {
    Upload::Image(ImageUpload {
        name: "pixel.png".into(),
        media_type: "image/png",
        bytes: PIXEL.into(),
        original: original.map(Into::into),
    })
}

fn file(path: &str) -> Upload {
    Upload::File { path: path.into() }
}

fn sent_text(message: &Message) -> String {
    let line = Translator::user_message(message);
    match &line["message"]["content"] {
        Value::Array(blocks) => blocks.last().unwrap()["text"].as_str().unwrap().to_owned(),
        text => text.as_str().unwrap().to_owned(),
    }
}

#[test]
fn an_image_and_a_file_reach_the_model_with_the_message() {
    let recorded = fixture("attachments")
        .lines()
        .map(|raw| serde_json::from_str::<Value>(raw).unwrap())
        .find(|entry| entry["dir"] == "in" && entry["line"]["type"] == "user")
        .unwrap();
    let message = Message {
        text: "Reply with the image's color and the secret word from the notes, and nothing else."
            .into(),
        uploads: vec![pixel(Some("/work/pixel.png")), file("/work/notes.txt")],
        ..Message::default()
    };
    assert_eq!(Translator::user_message(&message), recorded["line"]);

    let events = replay("attachments");
    assert_eq!(outcomes(&events), [&TurnOutcome::Completed]);
    assert_eq!(messages(&events), ["Blue, aurora"]);
}

#[test]
fn an_earlier_conversation_goes_in_a_block_before_the_message() {
    let recorded = fixture("history")
        .lines()
        .map(|raw| serde_json::from_str::<Value>(raw).unwrap())
        .find(|entry| entry["dir"] == "in" && entry["line"]["type"] == "user")
        .unwrap();
    let history =
        "<earlier_conversation>\n[user]\nLook at @\"/work/notes.txt\"\n</earlier_conversation>";
    let message = Message {
        text: "Go on".into(),
        history: Some(history.into()),
        ..Message::default()
    };
    assert_eq!(Translator::user_message(&message), recorded["line"]);

    let events = replay("history");
    assert_eq!(messages(&events), ["Reply 1.", "Reply 2."]);
}

#[test]
fn attachments_are_named_after_the_text_and_the_text_stays_last() {
    let message = |text: &str, uploads| Message {
        text: text.into(),
        uploads,
        ..Message::default()
    };
    let files = message("Compare", vec![file("/a b/one.txt"), file("/two")]);
    assert_eq!(sent_text(&files), "Compare\n\n@\"/a b/one.txt\"\n@\"/two\"");
    assert_eq!(sent_text(&message(" ", vec![file("/two")])), "@\"/two\"");

    let mixed = message(
        "Look",
        vec![file("/two"), pixel(None), pixel(Some("/hero.png"))],
    );
    assert_eq!(
        sent_text(&mixed),
        "Look\n\nAttached image 2 is /hero.png\n@\"/two\""
    );

    let pasted = Translator::user_message(&message("", vec![pixel(None)]));
    let blocks = pasted["message"]["content"].as_array().unwrap();
    assert_eq!(blocks.len(), 1, "an image alone needs no text block");
    assert_eq!(blocks[0]["type"], "image");
}

fn line(value: Value) -> String {
    value.to_string()
}

#[test]
fn commands_produce_the_lines_the_cli_expects() {
    assert_eq!(
        Translator::user_message(&"hi".into()),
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
        Vec::<Value>::new(),
        "nothing to interrupt before a turn"
    );
    translator.begin_turn();
    assert_eq!(
        translator.interrupt()[0]["request"],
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
    assert!(matches!(
        &opened.events[..],
        [HarnessEvent::RequestOpened { request }] if request.item_id.is_none()
    ));

    let (Some(allow), events) = translator
        .respond("r1", &Response::Decision(Decision::Accept))
        .unwrap()
    else {
        panic!("a decision is sent to the CLI");
    };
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
        for_session.unwrap()["response"]["response"]["updatedPermissions"],
        json!([{ "type": "setMode", "mode": "acceptEdits" }]),
        "the CLI's own suggestion is what makes it stick"
    );

    ask(&mut translator, "r3");
    let (deny, _) = translator
        .respond("r3", &Response::Decision(Decision::Decline))
        .unwrap();
    assert_eq!(deny.unwrap()["response"]["response"]["behavior"], "deny");

    ask(&mut translator, "r4");
    assert!(
        translator
            .respond("r4", &Response::Answer(vec!["yes".into()]))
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
    assert_eq!(translator.handle_line("not json").events, []);
    assert_eq!(
        translator
            .handle_line(r#"{"type":"rate_limit_event"}"#)
            .events,
        []
    );
    assert_eq!(
        translator
            .handle_line(r#"{"type":"result","subtype":"success","is_error":false}"#)
            .events,
        []
    );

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

    assert_eq!(
        mode_changes(&translator.handle_line(&init("default")).events),
        []
    );
    assert_eq!(
        mode_changes(&translator.handle_line(&init("manual")).events),
        []
    );

    assert_eq!(
        mode_changes(&translator.handle_line(&init("acceptEdits")).events),
        [PermissionMode::AcceptEdits]
    );
    assert_eq!(
        mode_changes(&translator.handle_line(&init("acceptEdits")).events),
        []
    );

    assert_eq!(
        mode_changes(&translator.handle_line(&init("dontAsk")).events),
        []
    );
}

#[test]
fn full_access_that_the_cli_refuses_is_reported_at_the_start_and_when_switched_to() {
    let mut translator = Translator::new("/work", PermissionMode::FullAccess);
    translator.begin_turn();
    let mut told = Vec::new();
    for raw in fixture("full-access-refused").lines() {
        let entry: Value = serde_json::from_str(raw).unwrap();
        match (entry["dir"].as_str().unwrap(), &entry["line"]["request_id"]) {
            ("in", id) if id == "polar-mode-1" => {
                let asked = translator.set_permission_mode(PermissionMode::FullAccess);
                assert_eq!(asked.unwrap(), entry["line"]);
            }
            ("out", _) => {
                let output = translator.handle_line(&entry["line"].to_string());
                told.push(mode_changes(&output.events));
            }
            _ => {}
        }
    }
    told.retain(|modes| !modes.is_empty());
    assert_eq!(told, [[PermissionMode::Ask], [PermissionMode::Ask]]);
}

#[test]
fn changing_mode_sends_the_clis_name_for_it() {
    let mut translator = Translator::new("/work", PermissionMode::Ask);
    let request = translator
        .set_permission_mode(PermissionMode::Auto)
        .unwrap();
    assert_eq!(
        request["request"],
        json!({ "subtype": "set_permission_mode", "mode": "auto" })
    );
    translator.begin_turn();
    assert_eq!(
        mode_changes(&translator.handle_line(&init("auto")).events),
        []
    );
    assert_eq!(
        mode_changes(&translator.handle_line(&init("plan")).events),
        [],
        "a mode the adapter does not declare is not reported"
    );

    assert_eq!(
        mode_changes(&translator.handle_line(&init("default")).events),
        [PermissionMode::Ask]
    );
}

#[test]
fn full_access_can_be_switched_to_and_from_mid_session() {
    let mut translator = Translator::new("/work", PermissionMode::Ask);
    let request = translator
        .set_permission_mode(PermissionMode::FullAccess)
        .unwrap();
    assert_eq!(request["request"]["mode"], "bypassPermissions");
    assert!(translator.set_permission_mode(PermissionMode::Ask).is_ok());
}

#[test]
fn a_mode_that_is_not_declared_is_refused() {
    let mut translator = Translator::new("/work", PermissionMode::Ask);
    assert!(
        translator
            .set_permission_mode(PermissionMode::Plan)
            .is_err()
    );
}

#[test]
fn tools_are_sorted_into_kinds_for_the_work_summary() {
    use polar_core::ToolKind;
    use polar_harness_claude::translate::tool_kind;
    assert_eq!(tool_kind("Bash"), ToolKind::Command);
    assert_eq!(tool_kind("Read"), ToolKind::Read);
    assert_eq!(tool_kind("Write"), ToolKind::Edit);
    assert_eq!(tool_kind("Grep"), ToolKind::Search);
    assert_eq!(tool_kind("WebFetch"), ToolKind::Web);
    assert_eq!(tool_kind("mcp__some__tool"), ToolKind::Other);
    assert_eq!(tool_kind("mcp__polar__browser_click"), ToolKind::Web);
    assert_eq!(tool_kind("mcp__polarx__browser_click"), ToolKind::Other);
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

fn recorded_result(name: &str) -> String {
    fixture(name)
        .lines()
        .map(|raw| serde_json::from_str::<Value>(raw).unwrap())
        .find(|entry| entry["dir"] == "out" && entry["line"]["type"] == "result")
        .map(|entry| entry["line"].to_string())
        .unwrap()
}

#[test]
fn a_one_off_answer_is_the_result_line() {
    assert_eq!(
        completion(&recorded_result("title")).unwrap().unwrap(),
        "Rust build slowdown after adding gpui"
    );
    assert!(completion(r#"{"type":"assistant"}"#).is_none());
    assert!(completion("not json").is_none());
}

#[test]
fn a_failed_one_off_answer_says_why() {
    let error = completion(&recorded_result("interrupt"))
        .unwrap()
        .unwrap_err();
    assert!(
        error
            .to_string()
            .starts_with("Claude Code could not answer: "),
        "{error}"
    );
}

#[test]
fn switching_model_sets_the_model_then_the_level_and_every_switch() {
    let mut translator = Translator::new("/work", PermissionMode::Ask);
    let lines = translator.switch_model(&RunSettings {
        model: Some("sonnet".into()),
        effort: Some(Effort::Low),
        toggles: vec!["fast".into()],
    });
    let requests: Vec<&Value> = lines.iter().map(|line| &line["request"]).collect();
    assert_eq!(
        requests,
        [
            &json!({ "subtype": "set_model", "model": "sonnet" }),
            &json!({
                "subtype": "apply_flag_settings",
                "settings": { "effortLevel": "low", "fastMode": true, "ultracode": false },
            }),
        ]
    );

    let lines = translator.switch_model(&RunSettings::default());
    assert_eq!(lines.len(), 1, "no model means only the flags are sent");
    assert_eq!(
        lines[0]["request"]["settings"],
        json!({ "effortLevel": null, "fastMode": false, "ultracode": false }),
        "no level puts the model back on its own default"
    );
    assert_eq!(lines[0]["request_id"], "polar-flags-2");
}

#[test]
fn the_apps_browser_tools_are_asked_about_and_their_answers_read() {
    use polar_core::ToolKind;
    use polar_harness_claude::translate::tool_kind;

    let events = replay("browser-tool");
    assert_eq!(outcomes(&events), [&TurnOutcome::Completed]);
    let navigate = completed(&events)
        .into_iter()
        .find(|item| {
            matches!(&item.kind, ItemKind::ToolCall { name, .. } if name == "mcp__polar__browser_navigate")
        })
        .expect("the model opens the page with the app's tool");
    let ItemKind::ToolCall {
        name,
        input,
        status,
        output,
        ..
    } = &navigate.kind
    else {
        unreachable!();
    };
    assert_eq!(tool_kind(name), ToolKind::Web);
    assert!(input.contains("example.com"), "{input}");
    assert_eq!(*status, ToolStatus::Succeeded);
    assert!(
        output
            .as_deref()
            .is_some_and(|output| output.starts_with("Page: Example Domain")),
        "{output:?}"
    );
    let request = events
        .iter()
        .find_map(|event| match event {
            HarnessEvent::RequestOpened { request } => Some(request),
            _ => None,
        })
        .expect("the app's tool asks for permission like any other");
    assert_eq!(request.item_id.as_deref(), Some(navigate.id.as_str()));
    assert_eq!(
        request.kind,
        RequestKind::Approval {
            title: "Browser Navigate".into(),
            detail: "https://example.com".into(),
            options: vec![
                Decision::Accept,
                Decision::AcceptForSession,
                Decision::Decline
            ],
        }
    );
}

fn plans(events: &[HarnessEvent]) -> Vec<Vec<PlanStatus>> {
    events
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::PlanChanged { steps } => {
                Some(steps.iter().map(|step| step.status).collect())
            }
            _ => None,
        })
        .collect()
}

#[test]
fn a_plan_is_reported_and_is_not_a_step_of_the_work() {
    use PlanStatus::{Done, Pending, Working};

    let events = replay("plan");
    assert_eq!(outcomes(&events), [&TurnOutcome::Completed]);
    assert_eq!(
        plans(&events),
        [[Working, Pending, Pending], [Done, Working, Pending]],
        "a plan that makes no sense changes nothing"
    );
    let tools: Vec<&str> = completed(&events)
        .into_iter()
        .filter_map(|item| match &item.kind {
            ItemKind::ToolCall { name, .. } => Some(name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(tools, ["Bash"]);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, HarnessEvent::RequestOpened { .. })),
        "the user is never asked whether they may see a list"
    );
}

#[test]
fn a_subagents_plan_does_not_replace_the_one_of_its_chat() {
    let call = fixture("plan")
        .lines()
        .map(|raw| serde_json::from_str::<Value>(raw).unwrap()["line"].take())
        .find(|line| line["type"] == "assistant")
        .unwrap();
    let mut translator = Translator::new("/work", PermissionMode::Ask);
    translator.begin_turn();
    let own = translator.handle_line(&call.to_string());
    assert_eq!(plans(&own.events).len(), 1);

    let mut from_subagent = call;
    from_subagent["parent_tool_use_id"] = "toolu_1".into();
    let output = translator.handle_line(&from_subagent.to_string());
    assert_eq!(output, Default::default());
}

#[test]
fn questions_are_asked_one_by_one_and_answered_together() {
    let events = replay("questions");
    let asked: Vec<&RequestKind> = events
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::RequestOpened { request } => {
                assert!(request.item_id.is_some(), "it belongs to the tool call");
                Some(&request.kind)
            }
            _ => None,
        })
        .collect();
    let labels = |kind: &RequestKind| match kind {
        RequestKind::Question {
            prompt,
            choices,
            several,
            typed,
        } => (
            prompt.clone(),
            choices.iter().map(|choice| choice.label.clone()).collect(),
            *several,
            *typed,
        ),
        other => panic!("expected a question, got {other:?}"),
    };
    let words = |words: &[&str]| -> Vec<String> { words.iter().map(|w| w.to_string()).collect() };
    assert_eq!(
        asked.into_iter().map(labels).collect::<Vec<_>>(),
        [
            ("Which colour?".into(), words(&["Red", "Blue"]), false, true),
            (
                "Which sizes?".into(),
                words(&["Small", "Medium", "Large"]),
                true,
                true
            ),
        ]
    );
    assert_eq!(outcomes(&events), [&TurnOutcome::Completed]);
}

#[test]
fn thinking_is_shown_when_the_cli_sends_its_text() {
    let events = replay("questions");
    assert!(events.iter().any(|event| matches!(
        event,
        HarnessEvent::ItemCompleted { item }
            if matches!(&item.kind, ItemKind::Reasoning { text } if !text.trim().is_empty())
    )));
}

#[test]
fn a_question_that_goes_away_closes_every_card_it_opened() {
    let mut translator = Translator::new("/work", PermissionMode::Ask);
    translator.begin_turn();
    let question = |text: &str| json!({ "question": text, "options": [] });
    translator.handle_line(&line(json!({
        "type": "control_request",
        "request_id": "r1",
        "request": {
            "subtype": "can_use_tool",
            "tool_name": "AskUserQuestion",
            "input": { "questions": [question("One?"), question("Two?")] },
            "tool_use_id": "toolu_1",
        },
    })));
    assert!(
        translator
            .respond("r1/0", &Response::Decision(Decision::Accept))
            .is_err(),
        "a question is not a decision"
    );
    let (reply, _) = translator
        .respond("r1/0", &Response::Answer(vec!["yes".into()]))
        .unwrap();
    assert_eq!(reply, None, "one answer is still missing");
    assert!(
        translator
            .respond("r1/0", &Response::Answer(vec!["no".into()]))
            .is_err(),
        "a question can only be answered once"
    );
    let cancelled = translator.handle_line(&line(
        json!({ "type": "control_cancel_request", "request_id": "r1" }),
    ));
    assert_eq!(
        cancelled.events,
        [HarnessEvent::RequestResolved {
            request_id: "r1/1".into()
        }]
    );
}
