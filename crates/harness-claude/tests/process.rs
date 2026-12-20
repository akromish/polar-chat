//! The adapter end to end against a real child process: the fake CLI,
//! replaying sessions recorded from the real one.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use polar_core::{
    Decision, Harness, HarnessEvent, ItemKind, PermissionMode, RequestKind, Response,
    SessionHandle, SessionOptions, SessionRef, ToolStatus, TurnOutcome,
};
use polar_harness_claude::ClaudeHarness;
use polar_harness_testkit::assert_harness_contract;

struct Fake {
    dir: tempfile::TempDir,
    harness: ClaudeHarness,
}

/// A harness whose "CLI" is the fake, replaying `fixture`. The settings are
/// passed through a small launcher script, since the adapter itself decides
/// the arguments.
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
            resume: None,
            permission_mode: PermissionMode::Ask,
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

/// Reads events until `stop` accepts one, and returns everything read.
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
    // The pause lets the contract's interrupt land while the turn is playing.
    let fake = fake("text-two-turns", &[("FAKE_CLAUDE_DELAY_MS", "3")]);
    assert_harness_contract(&fake.harness, fake.options());
}

#[test]
fn starts_the_cli_with_the_streaming_and_permission_options() {
    let fake = fake("text-two-turns", &[]);
    let _handle = fake
        .harness
        .start(SessionOptions {
            model: Some("opus".into()),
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
        "--resume earlier-session",
    ] {
        assert!(args.contains(expected), "missing `{expected}` in `{args}`");
    }
}

#[test]
fn allowing_a_request_lets_the_tool_run() {
    let fake = fake("write-allowed", &[]);
    let mut handle = fake.start();
    handle.session.send("write the file").unwrap();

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
    handle.session.send("write the file").unwrap();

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

    handle.session.send("count").unwrap();
    read_until(&handle, |event| {
        matches!(event, HarnessEvent::TextDelta { .. })
    });
    handle.session.interrupt().unwrap();
    let first = read_until(&handle, turn_ended);
    assert_eq!(outcome(&first), &TurnOutcome::Interrupted);

    handle.session.send("carry on").unwrap();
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
    handle.session.send("hello").unwrap();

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
        handle.session.send("again").is_err(),
        "a dead session refuses messages"
    );
}

#[test]
fn the_mode_can_be_changed_on_a_running_session() {
    let fake = fake("text-two-turns", &[]);
    let mut handle = fake.start();
    handle
        .session
        .set_permission_mode(PermissionMode::Plan)
        .unwrap();
    assert!(
        handle
            .session
            .set_permission_mode(PermissionMode::FullAccess)
            .is_err(),
        "full access needs a new session"
    );

    // The session still works afterwards.
    handle.session.send("hello").unwrap();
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
            resume: None,
            permission_mode: PermissionMode::Ask,
        })
        .err()
        .unwrap();
    assert!(error.to_string().contains("was not found"), "{error}");

    let error = ClaudeHarness::new(Some(Path::new("/nonexistent/claude").into()))
        .start(SessionOptions {
            working_dir: PathBuf::from("/tmp"),
            model: None,
            resume: None,
            permission_mode: PermissionMode::Ask,
        })
        .err()
        .unwrap();
    assert!(
        format!("{error:#}").contains("/nonexistent/claude"),
        "{error:#}"
    );
}

/// Runs the contract against the real CLI. It calls a real model, so it only
/// runs when asked for:
///
///     cargo test -p polar-harness-claude -- --ignored live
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
            // The smallest model keeps this cheap.
            model: Some("haiku".into()),
            resume: None,
            permission_mode: PermissionMode::Ask,
        },
    );
}
