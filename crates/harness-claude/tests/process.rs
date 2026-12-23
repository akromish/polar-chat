use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use polar_core::{
    APP_TOOL_SERVER, Decision, Effort, Harness, HarnessEvent, ItemKind, Message, ModelChoice,
    PermissionMode, Prompt, RequestKind, Response, RunSettings, SessionHandle, SessionOptions,
    SessionRef, ToolServer, ToolStatus, TurnOutcome, Upload,
};
use polar_harness_claude::ClaudeHarness;
use polar_harness_testkit::{PIXEL, assert_harness_contract};

struct Fake {
    dir: tempfile::TempDir,
    harness: ClaudeHarness,
}

fn fake(fixture: &str, settings: &[(&str, &str)]) -> Fake {
    let dir = tempfile::tempdir().unwrap();
    let transcript = format!(
        "{}/tests/fixtures/{fixture}.jsonl",
        env!("CARGO_MANIFEST_DIR")
    );
    let mut script = String::from("#!/bin/sh\n");
    script.push_str(&format!("export FAKE_CLAUDE_TRANSCRIPT='{transcript}'\n"));
    script.push_str(&format!(
        "export FAKE_CLAUDE_ARGS_FILE='{}'\n",
        dir.path().join("args").display()
    ));
    for (name, value) in settings {
        script.push_str(&format!("export {name}='{value}'\n"));
    }
    script.push_str(&format!(
        "exec '{}' \"$@\"\n",
        env!("CARGO_BIN_EXE_fake-claude")
    ));

    let launcher = dir.path().join("claude");
    fs::write(&launcher, script).unwrap();
    fs::set_permissions(&launcher, fs::Permissions::from_mode(0o755)).unwrap();
    Fake {
        harness: ClaudeHarness::new(Some(launcher)),
        dir,
    }
}

impl Fake {
    fn options(&self) -> SessionOptions {
        let working_dir = self.dir.path().join("work");
        fs::create_dir_all(&working_dir).unwrap();
        SessionOptions {
            working_dir,
            model: None,
            effort: None,
            toggles: Vec::new(),
            resume: None,
            permission_mode: PermissionMode::Ask,
            tools: None,
            rewind: false,
        }
    }

    fn start(&self) -> SessionHandle {
        self.harness.start(self.options()).unwrap()
    }

    fn args(&self) -> Vec<String> {
        let path = self.dir.path().join("args");
        wait_for(|| path.exists());
        fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

fn wait_for(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn read_until(
    handle: &SessionHandle,
    mut stop: impl FnMut(&HarnessEvent) -> bool,
) -> Vec<HarnessEvent> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut events = Vec::new();
    loop {
        match handle.events.try_recv() {
            Ok(event) => {
                let done = stop(&event);
                events.push(event);
                if done {
                    return events;
                }
            }
            Err(error) if error.is_closed() => panic!("the session closed early: {events:#?}"),
            Err(_) => {
                assert!(Instant::now() < deadline, "timed out after {events:#?}");
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
}

fn turn_ended(event: &HarnessEvent) -> bool {
    matches!(event, HarnessEvent::TurnEnded { .. })
}

fn outcome(events: &[HarnessEvent]) -> &TurnOutcome {
    match events.last() {
        Some(HarnessEvent::TurnEnded { outcome }) => outcome,
        other => panic!("expected the turn to have ended, got {other:?}"),
    }
}

fn tool_status(events: &[HarnessEvent]) -> Option<ToolStatus> {
    events.iter().find_map(|event| match event {
        HarnessEvent::ItemCompleted { item } => match item.kind {
            ItemKind::ToolCall { status, .. } => Some(status),
            _ => None,
        },
        _ => None,
    })
}

#[test]
fn follows_the_harness_contract() {
    let fake = fake("message-ids", &[("FAKE_CLAUDE_DELAY_MS", "3")]);
    assert_harness_contract(&fake.harness, fake.options());
}

#[test]
fn starts_the_cli_with_the_streaming_and_permission_options() {
    let fake = fake("text-two-turns", &[]);
    let _handle = fake
        .harness
        .start(SessionOptions {
            model: Some("opus".into()),
            effort: Some(Effort::ExtraHigh),
            toggles: Vec::new(),
            resume: Some(SessionRef {
                native_id: "earlier-session".into(),
                resume_cursor: None,
            }),
            permission_mode: PermissionMode::AcceptEdits,
            ..fake.options()
        })
        .unwrap();

    let args = fake.args().join(" ");
    for expected in [
        "--print",
        "--output-format stream-json",
        "--input-format stream-json",
        "--include-partial-messages",
        "--permission-prompt-tool stdio",
        "--permission-mode acceptEdits",
        "--model opus",
        "--effort xhigh",
        "--resume earlier-session",
    ] {
        assert!(args.contains(expected), "missing `{expected}` in `{args}`");
    }
}

#[test]
fn only_a_rewind_resumes_at_a_message_and_on_a_copy() {
    let session = SessionRef {
        native_id: "earlier-session".into(),
        resume_cursor: Some("message-uuid".into()),
    };
    for rewind in [true, false] {
        let fake = fake("text-two-turns", &[]);
        let _handle = fake
            .harness
            .start(SessionOptions {
                resume: Some(session.clone()),
                rewind,
                ..fake.options()
            })
            .unwrap();
        let args = fake.args().join(" ");
        assert!(args.contains("--resume earlier-session"), "{args}");
        let cut = "--resume-session-at message-uuid --fork-session";
        assert_eq!(args.contains(cut), rewind, "{args}");
        assert_eq!(args.contains("--fork-session"), rewind, "{args}");
    }
}

#[test]
fn the_apps_tools_are_offered_to_the_cli_as_an_mcp_server() {
    let fake = fake("text-two-turns", &[]);
    let _handle = fake
        .harness
        .start(SessionOptions {
            tools: Some(ToolServer {
                name: APP_TOOL_SERVER.into(),
                command: "/Applications/Polar Code".into(),
                args: vec!["mcp".into(), "--chat".into(), "c1".into()],
            }),
            ..fake.options()
        })
        .unwrap();
    let args = fake.args();
    let config = args
        .iter()
        .position(|arg| arg == "--mcp-config")
        .map(|index| &args[index + 1])
        .expect("the CLI is given an MCP config");
    let config: serde_json::Value = serde_json::from_str(config).unwrap();
    assert_eq!(
        config,
        serde_json::json!({"mcpServers": {"polar": {
            "type": "stdio",
            "command": "/Applications/Polar Code",
            "args": ["mcp", "--chat", "c1"],
        }}})
    );
    let allowed = args.iter().position(|arg| arg == "--allowedTools");
    assert_eq!(
        allowed.map(|index| &args[index + 1..]),
        Some(&["mcp__polar__plan_update".to_owned()][..]),
        "only the plan is shown without asking"
    );
}

#[test]
fn without_a_model_or_effort_the_cli_is_left_to_choose() {
    let fake = fake("text-two-turns", &[]);
    let _handle = fake.start();
    let args = fake.args().join(" ");
    assert!(
        !args.contains("--model")
            && !args.contains("--effort")
            && !args.contains("--settings")
            && !args.contains("--mcp-config")
            && !args.contains("--allowedTools"),
        "{args}"
    );
}

#[test]
fn asks_the_cli_which_models_it_has_and_what_each_defaults_to() {
    let fake = fake("models", &[]);
    let models = fake.harness.models().unwrap();
    let summary: Vec<(&str, &str, bool, Option<Effort>)> = models
        .iter()
        .map(|model| {
            (
                model.id.as_str(),
                model.name.as_str(),
                model.is_default,
                model.default_effort,
            )
        })
        .collect();
    assert_eq!(
        summary,
        [
            ("opus", "Opus 5.5", true, Some(Effort::High)),
            ("fable", "Fable 5.2", false, Some(Effort::Medium)),
            ("sonnet", "Sonnet 5.5", false, Some(Effort::Medium)),
            ("haiku", "Haiku 5.5", false, Some(Effort::Medium)),
        ]
    );

    let missing = ClaudeHarness::new(None);
    assert_eq!(missing.models().unwrap(), []);
}

#[test]
fn usage_is_read_without_the_users_hooks_or_mcp_servers() {
    let fake = fake("usage", &[]);
    let limits = fake.harness.usage().unwrap();
    let names: Vec<&str> = limits.iter().map(|limit| limit.name.as_str()).collect();
    assert_eq!(names, ["Session", "Weekly", "Fable"]);
    let args = fake.args().join(" ");
    for flag in [
        "--strict-mcp-config",
        "--no-session-persistence",
        r#"--settings {"disableAllHooks":true}"#,
    ] {
        assert!(args.contains(flag), "{args}");
    }
    assert!(ClaudeHarness::new(None).usage().is_err());
}

#[test]
fn switches_reach_the_cli_as_settings() {
    let fake = fake("text-two-turns", &[]);
    let _handle = fake
        .harness
        .start(SessionOptions {
            toggles: vec!["fast".into(), "ultracode".into(), "unknown".into()],
            ..fake.options()
        })
        .unwrap();
    let args = fake.args();
    let position = args.iter().position(|arg| arg == "--settings").unwrap();
    let settings: serde_json::Value = serde_json::from_str(&args[position + 1]).unwrap();
    assert_eq!(
        settings,
        serde_json::json!({ "fastMode": true, "ultracode": true })
    );
}

#[test]
fn allowing_a_request_lets_the_tool_run() {
    let fake = fake("write-allowed", &[]);
    let mut handle = fake.start();
    handle.session.send(&"write the file".into()).unwrap();

    let events = read_until(&handle, |event| {
        matches!(event, HarnessEvent::RequestOpened { .. })
    });
    let Some(HarnessEvent::RequestOpened { request }) = events.last() else {
        unreachable!();
    };
    assert!(matches!(&request.kind, RequestKind::Approval { title, .. } if title == "Write"));
    handle
        .session
        .respond(&request.id, Response::Decision(Decision::Accept))
        .unwrap();

    let rest = read_until(&handle, turn_ended);
    assert_eq!(outcome(&rest), &TurnOutcome::Completed);
    assert_eq!(tool_status(&rest), Some(ToolStatus::Succeeded));
    assert!(
        matches!(&rest[0], HarnessEvent::RequestResolved { request_id } if *request_id == request.id),
        "the request is resolved as soon as it is answered"
    );
}

#[test]
fn declining_a_request_denies_the_tool() {
    let fake = fake("write-denied", &[]);
    let mut handle = fake.start();
    handle.session.send(&"write the file".into()).unwrap();

    let events = read_until(&handle, |event| {
        matches!(event, HarnessEvent::RequestOpened { .. })
    });
    let Some(HarnessEvent::RequestOpened { request }) = events.last() else {
        unreachable!();
    };
    handle
        .session
        .respond(&request.id, Response::Decision(Decision::Decline))
        .unwrap();

    let rest = read_until(&handle, turn_ended);
    assert_eq!(outcome(&rest), &TurnOutcome::Completed);
    assert_eq!(tool_status(&rest), Some(ToolStatus::Denied));
}

#[test]
fn an_interrupted_turn_ends_and_the_session_carries_on() {
    let fake = fake("resume-interrupt-continue", &[]);
    let mut handle = fake.start();

    handle.session.send(&"count".into()).unwrap();
    read_until(&handle, |event| {
        matches!(event, HarnessEvent::TextDelta { .. })
    });
    handle.session.interrupt().unwrap();
    let first = read_until(&handle, turn_ended);
    assert_eq!(outcome(&first), &TurnOutcome::Interrupted);

    handle.session.send(&"carry on".into()).unwrap();
    let second = read_until(&handle, turn_ended);
    assert_eq!(outcome(&second), &TurnOutcome::Completed);
    assert!(second.iter().any(|event| matches!(
        event,
        HarnessEvent::ItemCompleted { item }
            if matches!(&item.kind, ItemKind::AssistantMessage { text } if text.starts_with("after interrupt."))
    )));
}

#[test]
fn a_cli_that_dies_mid_turn_fails_the_turn_and_closes_the_session() {
    let fake = fake("text-two-turns", &[("FAKE_CLAUDE_EXIT_AFTER_LINES", "5")]);
    let mut handle = fake.start();
    handle.session.send(&"hello".into()).unwrap();

    let events = read_until(&handle, turn_ended);
    let TurnOutcome::Failed { message } = outcome(&events) else {
        panic!("expected a failed turn, got {events:#?}");
    };
    assert!(message.contains("status 3"), "{message}");
    assert!(
        message.contains("simulated crash"),
        "the CLI's own error is included: {message}"
    );

    wait_for(|| handle.events.is_closed());
    assert!(
        handle.session.send(&"again".into()).is_err(),
        "a dead session refuses messages"
    );
}

#[test]
fn sending_a_large_image_does_not_wait_for_the_cli_to_read_it() {
    let dir = tempfile::tempdir().unwrap();
    let launcher = dir.path().join("claude");
    fs::write(&launcher, "#!/bin/sh\nexec sleep 20\n").unwrap();
    fs::set_permissions(&launcher, fs::Permissions::from_mode(0o755)).unwrap();
    let deaf = Fake {
        harness: ClaudeHarness::new(Some(launcher)),
        dir,
    };
    let mut handle = deaf.start();

    let mut image = PIXEL.to_vec();
    image.resize(4 * 1024 * 1024, 0);
    let message = Message {
        text: "look".into(),
        uploads: vec![Upload::from_image("large.png", image).unwrap()],
        ..Message::default()
    };
    let started = Instant::now();
    handle.session.send(&message).unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "sending waited for the CLI"
    );
}

#[test]
fn the_mode_can_be_changed_on_a_running_session() {
    let fake = fake("text-two-turns", &[]);
    let mut handle = fake.start();
    handle
        .session
        .set_permission_mode(PermissionMode::Auto)
        .unwrap();
    handle
        .session
        .set_permission_mode(PermissionMode::FullAccess)
        .unwrap();
    assert!(
        handle
            .session
            .set_permission_mode(PermissionMode::Plan)
            .is_err(),
        "plan mode is not offered"
    );

    handle.session.send(&"hello".into()).unwrap();
    assert_eq!(
        outcome(&read_until(&handle, turn_ended)),
        &TurnOutcome::Completed
    );
}

#[test]
fn a_missing_cli_is_explained() {
    let error = ClaudeHarness::new(None)
        .start(SessionOptions {
            working_dir: PathBuf::from("/tmp"),
            model: None,
            effort: None,
            toggles: Vec::new(),
            resume: None,
            permission_mode: PermissionMode::Ask,
            tools: None,
            rewind: false,
        })
        .err()
        .unwrap();
    assert!(error.to_string().contains("was not found"), "{error}");

    let error = ClaudeHarness::new(Some(Path::new("/nonexistent/claude").into()))
        .start(SessionOptions {
            working_dir: PathBuf::from("/tmp"),
            model: None,
            effort: None,
            toggles: Vec::new(),
            resume: None,
            permission_mode: PermissionMode::Ask,
            tools: None,
            rewind: false,
        })
        .err()
        .unwrap();
    assert!(
        format!("{error:#}").contains("/nonexistent/claude"),
        "{error:#}"
    );
}

#[test]
#[ignore = "calls the real Claude Code CLI and uses real quota"]
fn live_claude_follows_the_contract() {
    let harness = ClaudeHarness::discover(None);
    assert!(
        harness.binary().is_some(),
        "the claude CLI is not installed"
    );
    let dir = tempfile::tempdir().unwrap();
    assert_harness_contract(
        &harness,
        SessionOptions {
            working_dir: dir.path().to_owned(),
            model: Some("haiku".into()),
            effort: None,
            toggles: Vec::new(),
            resume: None,
            permission_mode: PermissionMode::Ask,
            tools: None,
            rewind: false,
        },
    );
}

#[test]
#[ignore = "runs the installed Claude Code CLI; no model is called"]
fn real_cli_lists_its_models() {
    let harness = ClaudeHarness::discover(None);
    assert!(harness.binary().is_some(), "Claude Code is not installed");
    let models = harness.models().unwrap();
    assert!(!models.is_empty());
    for model in &models {
        assert!(!model.id.is_empty() && !model.name.is_empty());
        println!(
            "{} | {} | {} | {:?}",
            model.id, model.name, model.description, model.efforts
        );
    }
}

#[test]
#[ignore = "runs the installed Claude Code CLI; no model is called"]
fn real_cli_reports_usage() {
    for limit in ClaudeHarness::discover(None).usage().unwrap() {
        println!("{limit:?}");
    }
}

#[test]
fn a_one_off_prompt_runs_with_no_tools_hooks_or_saved_session() {
    let fake = fake("title", &[]);
    let model = fake.harness.title_model().unwrap();
    assert_eq!(
        model,
        ModelChoice {
            model: "haiku".into(),
            effort: Some(Effort::Medium),
        }
    );
    let answer = fake
        .harness
        .complete(&Prompt {
            model,
            instructions: "Name this chat.".into(),
            text: "why is my build slow?".into(),
        })
        .unwrap();
    assert_eq!(answer, "Rust build slowdown after adding gpui");

    let args = fake.args();
    let after = |flag: &str| {
        let position = args.iter().position(|arg| arg == flag).unwrap();
        args[position + 1].as_str()
    };
    assert_eq!(after("--model"), "haiku");
    assert_eq!(after("--effort"), "medium");
    assert_eq!(after("--system-prompt"), "Name this chat.");
    assert_eq!(after("--tools"), "");
    assert_eq!(after("--settings"), r#"{"disableAllHooks":true}"#);
    for flag in [
        "--strict-mcp-config",
        "--no-session-persistence",
        "--disable-slash-commands",
    ] {
        assert!(args.iter().any(|arg| arg == flag), "missing {flag}");
    }
    assert!(
        !args.iter().any(|arg| arg.contains("permission")),
        "{args:?}"
    );
}

#[test]
fn a_one_off_prompt_to_a_cli_that_dies_is_an_error() {
    let fake = fake("title", &[("FAKE_CLAUDE_EXIT_AFTER_LINES", "1")]);
    let error = fake
        .harness
        .complete(&Prompt {
            model: fake.harness.title_model().unwrap(),
            instructions: "Name this chat.".into(),
            text: "hi".into(),
        })
        .unwrap_err();
    assert!(
        error.to_string().contains("stopped before answering"),
        "{error}"
    );
}

#[test]
fn a_missing_cli_cannot_name_chats() {
    let harness = ClaudeHarness::new(None);
    let prompt = Prompt {
        model: harness.title_model().unwrap(),
        instructions: String::new(),
        text: "hi".into(),
    };
    assert!(harness.complete(&prompt).is_err());
}

#[test]
fn the_model_can_be_switched_on_a_running_session() {
    let fake = fake("text-two-turns", &[]);
    let mut handle = fake.start();
    handle
        .session
        .switch_model(&RunSettings {
            model: Some("sonnet".into()),
            effort: Some(Effort::Low),
            toggles: Vec::new(),
        })
        .unwrap();
    handle.session.send(&"hello".into()).unwrap();
    assert_eq!(
        outcome(&read_until(&handle, turn_ended)),
        &TurnOutcome::Completed
    );
}
