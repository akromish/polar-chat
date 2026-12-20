//! ThreadRuntime driven end to end against the replay harness, with no UI.

use std::fs;
use std::sync::Arc;
use std::time::Duration;

use polar_core::runtime::SessionEvents;
use polar_core::{
    DEFAULT_TITLE, Decision, Harness, HarnessEvent, HarnessId, ItemKind, Response, SessionRef,
    ThreadId, ThreadMeta, ThreadRuntime, ThreadStore, ToolStatus, TurnOutcome,
};
use polar_harness_replay::ReplayHarness;

struct Fixture {
    dir: tempfile::TempDir,
    store: ThreadStore,
    meta: ThreadMeta,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let store = ThreadStore::open(dir.path()).unwrap();
    let id = ThreadId::generate();
    let working_dir = dir.path().join("scratch").join(id.as_str());
    let meta = ThreadMeta::new(id, DEFAULT_TITLE, HarnessId::new("replay"), working_dir);
    Fixture { dir, store, meta }
}

fn replay(delay: Duration) -> Option<Arc<dyn Harness>> {
    Some(Arc::new(ReplayHarness::demo(delay)))
}

fn open(fixture: &Fixture, harness: Option<Arc<dyn Harness>>) -> ThreadRuntime {
    ThreadRuntime::open(fixture.meta.clone(), fixture.store.clone(), harness).unwrap()
}

/// Feeds events to the runtime until the turn ends, answering requests.
fn pump(runtime: &mut ThreadRuntime, events: &SessionEvents, answer: Decision) -> TurnOutcome {
    loop {
        let event = events.receiver.recv_blocking().expect("session is alive");
        let request_id = match &event {
            HarnessEvent::RequestOpened { request } => Some(request.id.clone()),
            _ => None,
        };
        let outcome = match &event {
            HarnessEvent::TurnEnded { outcome } => Some(outcome.clone()),
            _ => None,
        };
        let update = runtime.handle_event(events.generation, event);
        assert!(update.save_error.is_none(), "{:?}", update.save_error);
        if let Some(request_id) = request_id {
            runtime
                .respond(&request_id, Response::Decision(answer))
                .unwrap();
        }
        if let Some(outcome) = outcome {
            return outcome;
        }
    }
}

#[test]
fn a_full_turn_is_saved_and_can_be_reopened() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::ZERO));
    assert!(
        fixture.store.list().unwrap().is_empty(),
        "nothing saved yet"
    );

    let sent = runtime.send("Show me the demo\nplease").unwrap();
    assert!(sent.update.meta_changed);
    assert_eq!(sent.update.change.len_before, 0);
    assert_eq!(runtime.meta().title, "Show me the demo");
    assert!(runtime.transcript().is_turn_active());
    assert!(
        runtime.meta().working_dir.is_dir(),
        "working folder is created"
    );

    let events = sent.events.expect("the first message starts a session");
    assert_eq!(
        pump(&mut runtime, &events, Decision::Accept),
        TurnOutcome::Completed
    );

    assert!(!runtime.transcript().is_turn_active());
    assert_eq!(runtime.transcript().items().len(), 4);
    assert_eq!(
        runtime.meta().session,
        Some(SessionRef {
            native_id: "replay-session".into(),
            resume_cursor: None
        })
    );

    // Everything on screen is on disk, and a fresh runtime loads the same.
    let saved = fixture.store.list().unwrap();
    assert_eq!(saved, [runtime.meta().clone()]);
    let reopened = ThreadRuntime::open(saved[0].clone(), fixture.store.clone(), None).unwrap();
    assert_eq!(reopened.transcript().items(), runtime.transcript().items());
    assert!(!reopened.transcript().is_turn_active());
}

#[test]
fn a_second_message_reuses_the_session() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::ZERO));
    let events = runtime.send("one").unwrap().events.unwrap();
    pump(&mut runtime, &events, Decision::Accept);

    let sent = runtime.send("two").unwrap();
    assert!(
        sent.events.is_none(),
        "no new session for the second message"
    );
    assert_eq!(sent.update.change.len_before, 4);
    pump(&mut runtime, &events, Decision::Accept);

    assert_eq!(runtime.transcript().items().len(), 8);
    assert_eq!(
        runtime.meta().title,
        "one",
        "the title comes from the first message"
    );
    assert_eq!(fixture.store.load_items(&fixture.meta.id).unwrap().len(), 8);
}

#[test]
fn sending_during_a_turn_is_refused() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::from_millis(20)));
    runtime.send("one").unwrap();

    let error = runtime.send("two").unwrap_err();
    assert!(error.to_string().contains("already in progress"), "{error}");
    assert_eq!(
        runtime.transcript().items().len(),
        1,
        "the second message was not added"
    );
}

#[test]
fn a_declined_tool_call_is_saved_as_denied() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::ZERO));
    let events = runtime.send("go").unwrap().events.unwrap();
    pump(&mut runtime, &events, Decision::Decline);

    let saved = fixture.store.load_items(&fixture.meta.id).unwrap();
    assert!(saved.iter().any(|item| matches!(
        item.kind,
        ItemKind::ToolCall {
            status: ToolStatus::Denied,
            ..
        }
    )));
}

#[test]
fn interrupting_saves_what_was_streamed() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::from_millis(5)));
    let events = runtime.send("go").unwrap().events.unwrap();

    // Let some text stream, then stop.
    loop {
        let event = events.receiver.recv_blocking().unwrap();
        let is_delta = matches!(event, HarnessEvent::TextDelta { .. });
        runtime.handle_event(events.generation, event);
        if is_delta {
            break;
        }
    }
    runtime.interrupt().unwrap();
    assert_eq!(
        pump(&mut runtime, &events, Decision::Accept),
        TurnOutcome::Interrupted
    );

    let saved = fixture.store.load_items(&fixture.meta.id).unwrap();
    assert_eq!(saved, runtime.transcript().items());
    let ItemKind::AssistantMessage { text } = &saved[1].kind else {
        panic!("expected the partial message, got {:?}", saved[1]);
    };
    assert!(
        !text.is_empty() && text.len() < 100,
        "partial text: {text:?}"
    );
}

#[test]
fn a_session_that_dies_mid_turn_fails_the_turn_and_the_next_message_resumes() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::from_millis(20)));
    let first = runtime.send("one").unwrap().events.unwrap();
    // The session reference arrives first.
    let event = first.receiver.recv_blocking().unwrap();
    runtime.handle_event(first.generation, event);

    let update = runtime.session_closed(first.generation);

    assert!(!runtime.transcript().is_turn_active());
    assert!(update.meta_changed);
    let last = runtime.transcript().items().last().unwrap();
    assert!(matches!(last.kind, ItemKind::Error { .. }), "{last:?}");

    // Anything still arriving from the dead session is ignored.
    let stale = runtime.handle_event(first.generation, HarnessEvent::TurnStarted);
    assert!(!stale.meta_changed && !runtime.transcript().is_turn_active());

    // The next message starts a new session, continuing the old reference.
    let second = runtime.send("two").unwrap().events.expect("a new session");
    assert_ne!(second.generation, first.generation);
    assert_eq!(
        second.receiver.recv_blocking().unwrap(),
        HarnessEvent::SessionUpdated {
            session: SessionRef {
                native_id: "replay-session".into(),
                resume_cursor: None
            }
        }
    );
    // A late close from the first session must not end the second.
    runtime.session_closed(first.generation);
    assert!(runtime.transcript().is_turn_active());
}

#[test]
fn a_thread_whose_harness_is_missing_cannot_send_and_saves_nothing() {
    let fixture = fixture();
    let mut runtime = open(&fixture, None);

    let error = runtime.send("hello").unwrap_err();

    assert!(error.to_string().contains("does not include"), "{error}");
    assert!(runtime.transcript().items().is_empty());
    assert!(fixture.store.list().unwrap().is_empty());
    assert_eq!(runtime.harness_name(), "replay (not available)");
    assert!(!runtime.capabilities().interrupt);
}

#[test]
fn a_failed_save_is_reported_without_losing_the_message() {
    let fixture = fixture();
    // A file where the thread's folder should go makes saving fail.
    let blocked = fixture
        .dir
        .path()
        .join("threads")
        .join(fixture.meta.id.as_str());
    fs::write(&blocked, "in the way").unwrap();
    let mut runtime = open(&fixture, replay(Duration::from_millis(20)));

    let sent = runtime.send("hello").unwrap();

    assert!(sent.update.save_error.is_some());
    assert_eq!(runtime.transcript().items().len(), 1);
    assert!(runtime.transcript().is_turn_active());
}

#[test]
fn a_damaged_transcript_is_not_opened() {
    let fixture = fixture();
    fixture.store.save_meta(&fixture.meta).unwrap();
    let log = fixture
        .dir
        .path()
        .join("threads")
        .join(fixture.meta.id.as_str())
        .join("log.jsonl");
    fs::write(
        &log,
        "not json\n{\"id\":\"a\",\"kind\":\"user_message\",\"text\":\"x\"}\n",
    )
    .unwrap();

    assert!(ThreadRuntime::open(fixture.meta.clone(), fixture.store.clone(), None).is_err());
}
