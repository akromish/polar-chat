use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use polar_core::runtime::SessionEvents;
use polar_core::{
    Activity, Attachment, BackgroundOutcome, BackgroundTask, Capabilities, Created, DEFAULT_TITLE,
    Decision, Effort, FollowUp, Harness, HarnessEvent, HarnessId, Image, Item, ItemKind, Message,
    PermissionMode, Preparing, Response, RunSettings, SessionHandle, SessionOptions, SessionRef,
    Snooze, ThreadId, ThreadMeta, ThreadRuntime, ThreadStore, ToolStatus, TurnOutcome, Unseen,
    Upload, Worktree, now_millis,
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
    assert_eq!(runtime.transcript().items().len(), 5);
    assert_eq!(
        runtime.meta().session,
        Some(SessionRef {
            native_id: "replay-session".into(),
            resume_cursor: Some("turn-1".into())
        })
    );

    let saved = fixture.store.list().unwrap();
    assert_eq!(saved, [runtime.meta().clone()]);
    let reopened = ThreadRuntime::open(saved[0].clone(), fixture.store.clone(), None).unwrap();
    assert_eq!(reopened.transcript().items(), runtime.transcript().items());
    assert!(!reopened.transcript().is_turn_active());
}

fn worktree_at(path: &Path) -> Worktree {
    Worktree {
        path: path.to_owned(),
        source: "/work/app".into(),
        branch: "polar/fix-it".into(),
        base: "abc".into(),
        left_at: None,
    }
}

#[test]
fn a_worktree_that_cannot_be_made_again_is_reported_and_nothing_takes_its_place() {
    let mut fixture = fixture();
    let path = fixture.dir.path().join("fix-it");
    fixture.meta.work_in(worktree_at(&path), path.join("src"));
    let mut runtime = open(&fixture, replay(Duration::ZERO));
    let order = runtime.send("Hello").unwrap().worktree.unwrap();
    let prepared = runtime.worktree_made(order.carry_out());
    let problem = prepared.problem.unwrap();
    assert!(problem.contains("could not be made again"), "{problem}");
    assert_eq!(prepared.returned, Some("Hello".into()));
    assert!(!path.exists());
}

#[test]
fn a_subagent_in_the_folder_of_its_parent_brings_that_worktree_back() {
    let fixture = fixture();
    let path = fixture.dir.path().join("fix-it");
    let mut parent = fixture.meta.clone();
    parent.work_in(worktree_at(&path), path.clone());
    fixture.store.save_meta(&parent).unwrap();

    let mut meta = fixture.meta.clone();
    meta.id = ThreadId::generate();
    meta.working_dir = path.join("src");
    let store = fixture.store.clone();
    let mut runtime = ThreadRuntime::open(meta, store, replay(Duration::ZERO)).unwrap();
    assert!(runtime.send("Hello").unwrap().worktree.is_some());

    fs::create_dir_all(path.join("src")).unwrap();
    let prepared = runtime.worktree_made(Ok(Created {
        worktree: worktree_at(&path),
        working_dir: path.join("src"),
        problems: Vec::new(),
        goes_with_chat: false,
    }));
    assert!(prepared.events.is_some());
    assert_eq!(runtime.meta().worktree, None, "it is still its parent's");
}

fn created(fixture: &Fixture) -> Created {
    let path = fixture.dir.path().join("fix-it");
    fs::create_dir_all(&path).unwrap();
    fs::write(path.join(".git"), "").unwrap();
    Created {
        worktree: worktree_at(&path),
        working_dir: path,
        problems: vec!["A submodule is missing.".into()],
        goes_with_chat: true,
    }
}

#[test]
fn a_message_waits_for_the_worktree_its_chat_wants() {
    let mut fixture = fixture();
    fixture.meta.wants_worktree = true;
    let mut runtime = open(&fixture, replay(Duration::ZERO));
    let sent = runtime.send("Fix it").unwrap();
    assert!(sent.worktree.is_some() && sent.events.is_none());
    assert_eq!(runtime.preparing(), Some(Preparing::Making));
    assert!(fixture.store.list().unwrap()[0].wants_worktree);

    runtime.follow_up("And this", FollowUp::Steer).unwrap();
    assert!(!runtime.can_steer());
    assert!(!runtime.queue()[0].steering);

    let made = created(&fixture);
    let prepared = runtime.worktree_made(Ok(made));
    assert_eq!(prepared.problem.as_deref(), Some("A submodule is missing."));
    assert_eq!(prepared.returned, None);
    assert_eq!(runtime.preparing(), None);
    let saved = &fixture.store.list().unwrap()[0];
    assert!(saved.worktree.is_some() && !saved.wants_worktree);
    let events = prepared.events.expect("the session starts now");
    assert_eq!(
        pump(&mut runtime, &events, Decision::Accept),
        TurnOutcome::Completed
    );
    assert!(runtime.send_next().unwrap().unwrap().worktree.is_none());
}

#[test]
fn a_message_comes_back_when_its_worktree_is_stopped_or_fails() {
    let mut fixture = fixture();
    fixture.meta.wants_worktree = true;
    let mut runtime = open(&fixture, replay(Duration::ZERO));

    runtime.send("Fix it").unwrap();
    runtime.interrupt().unwrap();
    assert_eq!(runtime.preparing(), Some(Preparing::Removing));
    let made = created(&fixture);
    let prepared = runtime.worktree_made(Ok(made));
    assert_eq!(prepared.returned, Some("Fix it".into()));
    assert_eq!(prepared.problem, None);
    assert!(prepared.left_over.is_some());
    assert!(!runtime.transcript().is_turn_active());
    assert_eq!(runtime.meta().unseen, None);

    runtime.send("Fix it").unwrap();
    runtime.set_snoozed(Some(Snooze::UntilWoken));
    let prepared = runtime.worktree_made(Err(anyhow::anyhow!("The disk is full.")));
    assert_eq!(prepared.returned, Some("Fix it".into()));
    assert_eq!(prepared.problem.as_deref(), Some("The disk is full."));
    assert_eq!(runtime.meta().unseen, Some(Unseen::Failure));
    assert_eq!(runtime.meta().snoozed, None, "a failure wakes the chat");

    let saved = fixture.store.list().unwrap().remove(0);
    assert!(saved.wants_worktree, "the next try makes one again");
    let reopened = ThreadRuntime::open(saved, fixture.store.clone(), None).unwrap();
    assert!(reopened.transcript().items().is_empty());

    runtime.send("Fix it").unwrap();
    runtime.delete().unwrap();
    let made = created(&fixture);
    assert!(runtime.worktree_made(Ok(made)).left_over.is_some());
    assert!(fixture.store.list().unwrap().is_empty());
}

#[test]
fn a_repo_that_is_gone_is_reported_and_not_created() {
    let mut fixture = fixture();
    let repo = fixture.dir.path().join("jobradar");
    fixture.meta.working_dir = repo.clone();
    fixture.meta.repo = Some("jobradar".into());
    let mut runtime = open(&fixture, replay(Duration::ZERO));

    let error = runtime.send("hi").unwrap_err().to_string();
    assert!(error.contains("jobradar"), "{error}");
    assert!(!repo.exists());
    assert!(runtime.transcript().items().is_empty());
    assert!(fixture.store.list().unwrap().is_empty());

    std::fs::create_dir(&repo).unwrap();
    runtime.send("hi").unwrap();
    assert_eq!(
        fixture.store.list().unwrap()[0].repo.as_deref(),
        Some("jobradar")
    );
}

#[test]
fn a_chat_with_no_repo_makes_a_folder_of_its_own_with_its_first_message() {
    let mut fixture = fixture();
    let folders = fixture.dir.path().join("polar-code");
    fixture.meta.working_dir = folders.clone();
    fixture.meta.wants_folder = true;

    let mut without_harness = open(&fixture, None);
    assert!(without_harness.send("Plan the trip").is_err());
    let meta = without_harness.meta();
    assert!(meta.wants_folder && !meta.own_folder);
    assert_eq!(meta.working_dir, folders);
    assert_eq!(
        fs::read_dir(&folders).unwrap().count(),
        0,
        "nothing is left"
    );

    let mut runtime = open(&fixture, replay(Duration::ZERO));
    let events = runtime.send("Plan the trip").unwrap().events.unwrap();
    let own = folders.join("plan-the-trip");
    let meta = runtime.meta().clone();
    assert_eq!(meta.working_dir, own);
    assert!(own.is_dir() && meta.own_folder && !meta.wants_folder);
    assert_eq!(fixture.store.list().unwrap(), [meta]);
    pump(&mut runtime, &events, Decision::Accept);

    runtime.send("And the way back").unwrap();
    assert_eq!(runtime.meta().working_dir, own, "it keeps the one it has");

    let mut second = fixture.meta.clone();
    second.id = ThreadId::generate();
    let mut second =
        ThreadRuntime::open(second, fixture.store.clone(), replay(Duration::ZERO)).unwrap();
    second.send("Plan the trip").unwrap();
    assert_eq!(second.meta().working_dir, folders.join("plan-the-trip-2"));

    fs::write(own.join("route.md"), "north").unwrap();
    runtime.delete().unwrap();
    second.delete().unwrap();
    assert!(own.join("route.md").is_file(), "what it holds is kept");
    assert!(!folders.join("plan-the-trip-2").exists());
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
    assert_eq!(sent.update.change.len_before, 5);
    pump(&mut runtime, &events, Decision::Accept);

    assert_eq!(runtime.transcript().items().len(), 10);
    assert_eq!(
        runtime.meta().title,
        "one",
        "the title comes from the first message"
    );
    assert_eq!(
        fixture.store.load_items(&fixture.meta.id).unwrap().len(),
        10
    );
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

fn image_script(data: &str) -> Option<Arc<dyn Harness>> {
    let tool = serde_json::json!({
        "type": "item_completed",
        "item": {
            "id": "shot", "kind": "tool_call", "name": "Screenshot", "input": "",
            "output": null, "status": "succeeded",
            "images": [{ "source": "inline", "media_type": "image/png", "data": data }],
        },
    });
    let script = format!(
        "{}\n{tool}\n{}\n",
        r#"{"type":"turn_started"}"#, r#"{"type":"turn_ended","outcome":{"status":"completed"}}"#,
    );
    Some(Arc::new(
        ReplayHarness::from_jsonl(&script, Duration::ZERO).unwrap(),
    ))
}

fn images(runtime: &ThreadRuntime) -> Vec<Image> {
    runtime
        .transcript()
        .items()
        .iter()
        .flat_map(|item| match &item.kind {
            ItemKind::ToolCall { images, .. } => images.clone(),
            _ => Vec::new(),
        })
        .collect()
}

#[test]
fn an_image_from_a_tool_is_kept_as_a_file() {
    let fixture = fixture();
    let mut runtime = open(&fixture, image_script("cG9sYXI="));
    let events = runtime.send("go").unwrap().events.unwrap();
    assert_eq!(
        pump(&mut runtime, &events, Decision::Accept),
        TurnOutcome::Completed
    );

    let kept = images(&runtime);
    let [Image::Saved { media_type, file }] = kept.as_slice() else {
        panic!("expected one saved image, got {kept:?}");
    };
    assert_eq!(media_type, "image/png");
    let path = runtime.image_path(file).unwrap();
    assert!(path.starts_with(fixture.dir.path()));
    assert_eq!(fs::read(path).unwrap(), b"polar");

    let log = fs::read_to_string(
        fixture
            .dir
            .path()
            .join("threads")
            .join(fixture.meta.id.as_str())
            .join("log.jsonl"),
    )
    .unwrap();
    assert!(log.contains(file.as_str()) && !log.contains("cG9sYXI="));

    let reopened = open(&fixture, None);
    assert_eq!(images(&reopened), images(&runtime));
}

#[test]
fn an_image_that_cannot_be_kept_is_reported_and_the_turn_goes_on() {
    let fixture = fixture();
    let mut runtime = open(&fixture, image_script("not base64!"));
    let events = runtime.send("go").unwrap().events.unwrap();

    let mut problems = Vec::new();
    loop {
        let event = events.receiver.recv_blocking().unwrap();
        let ended = matches!(event, HarnessEvent::TurnEnded { .. });
        let update = runtime.handle_event(events.generation, event);
        problems.extend(update.save_error.map(|error| format!("{error:#}")));
        if ended {
            break;
        }
    }
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("base64"), "{problems:?}");
    assert!(matches!(
        images(&runtime).as_slice(),
        [Image::Inline { .. }]
    ));
    assert!(!runtime.transcript().is_turn_active());
}

#[test]
fn interrupting_saves_what_was_streamed() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::from_millis(5)));
    let events = runtime.send("go").unwrap().events.unwrap();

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
fn background_work_is_listed_while_its_session_lives_and_its_turn_is_timed() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::ZERO));
    let events = runtime.send("one").unwrap().events.unwrap();
    pump(&mut runtime, &events, Decision::Accept);
    let task = BackgroundTask {
        id: "b1".into(),
        label: "Run the tests".into(),
        ..BackgroundTask::default()
    };
    let running = |runtime: &ThreadRuntime| -> Vec<BackgroundTask> {
        let running = runtime.background().running();
        running.map(|run| run.task.clone()).collect()
    };
    let listed = |tasks: &[BackgroundTask]| HarnessEvent::BackgroundChanged {
        tasks: tasks.to_vec(),
    };
    let generation = events.generation;

    runtime.handle_event(generation, listed(std::slice::from_ref(&task)));
    assert_eq!(running(&runtime), std::slice::from_ref(&task));
    assert!(!runtime.is_working(), "no turn runs");
    assert_eq!(runtime.activity(), Activity::Background);

    let before = runtime.transcript().items().len();
    let reply = Item {
        id: "unprompted".into(),
        kind: ItemKind::AssistantMessage {
            text: "The tests pass.".into(),
        },
    };
    for event in [
        HarnessEvent::BackgroundEnded {
            id: "b1".into(),
            outcome: BackgroundOutcome::Completed,
        },
        listed(&[]),
        HarnessEvent::TurnStarted,
        HarnessEvent::ItemCompleted { item: reply },
        HarnessEvent::TurnEnded {
            outcome: TurnOutcome::Completed,
        },
    ] {
        runtime.handle_event(generation, event);
    }
    assert!(runtime.background().is_idle());
    let [reply, time] = &runtime.transcript().items()[before..] else {
        panic!("expected the reply and its time");
    };
    assert_eq!(reply.id, "unprompted");
    let ended_at = time.made_at().expect("the turn's end has a time");
    assert!(ended_at.abs_diff(now_millis()) < 60_000);
    assert!(matches!(time.kind, ItemKind::TurnTime { .. }), "{time:?}");

    runtime.handle_event(generation, listed(&[task]));
    assert_eq!(runtime.activity(), Activity::Background);
    let closed = runtime.session_closed(generation);
    assert!(runtime.background().is_idle(), "it ended with the session");
    assert_eq!(runtime.activity(), Activity::Idle);
    assert!(closed.meta_changed, "the sidebar orders by when it ended");
    let outcomes: Vec<_> = runtime
        .background()
        .finished()
        .filter_map(|run| run.ended?.outcome)
        .collect();
    assert_eq!(outcomes.len(), 2);
    assert!(outcomes.contains(&BackgroundOutcome::Completed));
    assert!(outcomes.contains(&BackgroundOutcome::Stopped));
}

#[test]
fn the_time_of_a_running_turn_does_not_start_again_with_each_step() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::ZERO));
    assert_eq!(runtime.turn_for(), Duration::ZERO);
    let generation = runtime.send("one").unwrap().events.unwrap().generation;
    let mut before = Duration::ZERO;
    let said = |id: &str| HarnessEvent::ItemCompleted {
        item: Item {
            id: id.into(),
            kind: ItemKind::AssistantMessage { text: id.into() },
        },
    };
    for event in [HarnessEvent::TurnStarted, said("first"), said("second")] {
        std::thread::sleep(Duration::from_millis(2));
        runtime.handle_event(generation, event);
        let now = runtime.turn_for();
        assert!(now >= before + Duration::from_millis(2), "{now:?}");
        before = now;
    }
    runtime.handle_event(
        generation,
        HarnessEvent::TurnEnded {
            outcome: TurnOutcome::Completed,
        },
    );
    assert_eq!(runtime.turn_for(), Duration::ZERO);
}

#[test]
fn a_session_that_dies_mid_turn_fails_the_turn_and_the_next_message_resumes() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::from_millis(20)));
    let first = runtime.send("one").unwrap().events.unwrap();
    let event = first.receiver.recv_blocking().unwrap();
    runtime.handle_event(first.generation, event);

    let update = runtime.session_closed(first.generation);

    assert!(!runtime.transcript().is_turn_active());
    assert!(update.meta_changed);
    let [.., error, time] = runtime.transcript().items() else {
        panic!("expected the turn's error and its time");
    };
    assert!(matches!(error.kind, ItemKind::Error { .. }), "{error:?}");
    assert!(matches!(time.kind, ItemKind::TurnTime { .. }), "{time:?}");

    let stale = runtime.handle_event(first.generation, HarnessEvent::TurnStarted);
    assert!(!stale.meta_changed && !runtime.transcript().is_turn_active());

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
    runtime.session_closed(first.generation);
    assert!(runtime.transcript().is_turn_active());
}

#[test]
fn a_thread_whose_harness_is_missing_cannot_send_and_saves_nothing() {
    let fixture = fixture();
    let mut runtime = open(&fixture, None);

    let error = runtime.send("hello").unwrap_err();

    assert!(error.to_string().contains("was not found"), "{error}");
    assert!(runtime.transcript().items().is_empty());
    assert!(fixture.store.list().unwrap().is_empty());
    assert_eq!(runtime.harness_name(), "replay (not available)");
    assert!(!runtime.capabilities().interrupt);
}

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n and the rest";

fn with_uploads(text: &str, uploads: Vec<Upload>) -> Message {
    Message {
        text: text.into(),
        uploads,
        ..Message::default()
    }
}

#[test]
fn an_attached_image_is_copied_into_the_chat_and_a_file_is_kept_by_path() {
    let fixture = fixture();
    let shot = fixture.dir.path().join("shot.png");
    let log = fixture.dir.path().join("build.log");
    fs::write(&shot, PNG).unwrap();
    fs::write(&log, "error").unwrap();
    let mut runtime = open(&fixture, replay(Duration::ZERO));

    let uploads = [&shot, &log].map(|path| Upload::from_path(path).unwrap());
    let sent = runtime.send(with_uploads("", uploads.to_vec())).unwrap();
    assert!(sent.update.save_error.is_none());
    assert_eq!(runtime.meta().title, "shot.png");
    fs::remove_file(&shot).unwrap();

    let saved = fixture.store.load_items(&fixture.meta.id).unwrap();
    let ItemKind::UserMessage {
        text, attachments, ..
    } = &saved[0].kind
    else {
        panic!("expected a user message, got {saved:?}");
    };
    assert_eq!(text, "");
    let [
        Attachment::Image { name, file, .. },
        Attachment::File { path },
    ] = &attachments[..]
    else {
        panic!("expected an image and a file, got {attachments:?}");
    };
    assert_eq!(name, "shot.png");
    assert_eq!(fs::read(runtime.image_path(file).unwrap()).unwrap(), PNG);
    assert_eq!(*path, log);
}

#[test]
fn a_message_that_is_not_sent_leaves_no_images_behind() {
    let fixture = fixture();
    let folder = fixture
        .dir
        .path()
        .join("threads")
        .join(fixture.meta.id.as_str());
    let image = || Upload::from_image("Pasted image", PNG.to_vec()).unwrap();

    let mut runtime = open(&fixture, None);
    assert!(runtime.send(with_uploads("look", vec![image()])).is_err());
    assert!(!folder.exists());

    let gone = Upload::File {
        path: fixture.dir.path().join("gone.log"),
    };
    let mut runtime = open(&fixture, replay(Duration::ZERO));
    let error = runtime
        .send(with_uploads("look", vec![image(), gone]))
        .unwrap_err();
    assert!(error.to_string().contains("no longer there"), "{error}");
    assert!(!folder.exists());
    assert!(runtime.transcript().items().is_empty());
    assert!(!runtime.transcript().is_turn_active());
}

#[test]
fn a_failed_save_is_reported_without_losing_the_message() {
    let fixture = fixture();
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

#[test]
fn a_threads_permission_mode_reaches_the_harness() {
    let mut fixture = fixture();
    fixture.meta.permission_mode = PermissionMode::FullAccess;
    let mut runtime = open(&fixture, replay(Duration::ZERO));
    assert_eq!(runtime.permission_mode(), PermissionMode::FullAccess);

    let events = runtime.send("go").unwrap().events.unwrap();
    loop {
        let event = events.receiver.recv_blocking().unwrap();
        assert!(
            !matches!(event, HarnessEvent::RequestOpened { .. }),
            "asked in full access"
        );
        let ended = matches!(event, HarnessEvent::TurnEnded { .. });
        runtime.handle_event(events.generation, event);
        if ended {
            break;
        }
    }
    assert_eq!(runtime.transcript().items().len(), 5);
}

#[test]
fn changing_the_mode_applies_to_the_running_session_and_is_saved() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::ZERO));
    let events = runtime.send("one").unwrap().events.unwrap();
    pump(&mut runtime, &events, Decision::Accept);

    let update = runtime
        .set_permission_mode(PermissionMode::FullAccess)
        .unwrap();
    assert!(update.meta_changed && update.save_error.is_none());
    assert_eq!(
        fixture.store.list().unwrap()[0].permission_mode,
        PermissionMode::FullAccess
    );

    assert!(runtime.send("two").unwrap().events.is_none());
    loop {
        let event = events.receiver.recv_blocking().unwrap();
        assert!(!matches!(event, HarnessEvent::RequestOpened { .. }));
        let ended = matches!(event, HarnessEvent::TurnEnded { .. });
        runtime.handle_event(events.generation, event);
        if ended {
            break;
        }
    }
}

#[test]
fn a_mode_the_harness_lacks_is_refused_and_falls_back() {
    let mut fixture = fixture();
    fixture.meta.permission_mode = PermissionMode::Plan;
    let mut runtime = open(&fixture, replay(Duration::ZERO));
    assert_eq!(
        runtime.permission_mode(),
        PermissionMode::Ask,
        "a thread never runs in a mode its harness does not have"
    );
    assert!(
        runtime
            .set_permission_mode(PermissionMode::AcceptEdits)
            .is_err()
    );
    assert_eq!(
        runtime.meta().permission_mode,
        PermissionMode::Plan,
        "a refused change changes nothing"
    );
}

#[test]
fn changing_the_mode_of_an_unsent_thread_does_not_save_it() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::ZERO));

    runtime
        .set_permission_mode(PermissionMode::FullAccess)
        .unwrap();

    assert_eq!(runtime.permission_mode(), PermissionMode::FullAccess);
    assert!(
        fixture.store.list().unwrap().is_empty(),
        "still nothing on disk"
    );
}

#[test]
fn a_mode_change_the_harness_reports_updates_the_thread() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::from_millis(20)));
    let events = runtime.send("go").unwrap().events.unwrap();

    let update = runtime.handle_event(
        events.generation,
        HarnessEvent::PermissionModeChanged {
            mode: PermissionMode::FullAccess,
        },
    );

    assert!(update.meta_changed);
    assert_eq!(runtime.meta().permission_mode, PermissionMode::FullAccess);
    assert_eq!(
        fixture.store.list().unwrap()[0].permission_mode,
        PermissionMode::FullAccess
    );
}

#[test]
fn a_mode_the_harness_refuses_is_told_to_the_user() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::from_millis(20)));
    runtime
        .set_permission_mode(PermissionMode::FullAccess)
        .unwrap();
    let events = runtime.send("go").unwrap().events.unwrap();
    let mut reports = |mode| {
        let changed = HarnessEvent::PermissionModeChanged { mode };
        runtime.handle_event(events.generation, changed).problem
    };

    let problem = reports(PermissionMode::Ask).unwrap();
    assert!(
        problem.contains("did not allow Full access, so this chat is on Ask for approval"),
        "{problem}"
    );
    assert_eq!(reports(PermissionMode::Ask), None);
    assert_eq!(
        reports(PermissionMode::FullAccess),
        None,
        "more than was asked for is no refusal"
    );
}

#[test]
fn a_generated_title_replaces_the_first_line_and_is_saved() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::ZERO));
    let sent = runtime.send("can you add titles?").unwrap();
    let events = sent.events.unwrap();
    pump(&mut runtime, &events, Decision::Accept);
    assert_eq!(runtime.meta().title, "can you add titles?");
    let updated_at = runtime.meta().updated_at;

    assert!(
        !runtime.retitle("something else", "Chat titles").unwrap(),
        "a title that changed in the meantime is left alone"
    );
    assert!(
        runtime
            .retitle("can you add titles?", "Chat titles")
            .unwrap()
    );
    assert_eq!(runtime.meta().title, "Chat titles");
    assert_eq!(
        runtime.meta().updated_at,
        updated_at,
        "naming is not activity"
    );
    assert_eq!(fixture.store.list().unwrap()[0].title, "Chat titles");
    assert!(!runtime.retitle("Chat titles", "Chat titles").unwrap());
}

#[test]
fn switching_model_applies_to_the_session_and_is_saved() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::ZERO));
    let settings = RunSettings {
        model: Some("small".into()),
        effort: Some(Effort::Low),
        toggles: vec!["fast".into()],
    };
    let update = runtime.switch_model(settings.clone()).unwrap();
    assert!(update.meta_changed);
    assert!(
        fixture.store.list().unwrap().is_empty(),
        "an unsent chat is not saved"
    );

    let sent = runtime.send("hi").unwrap();
    pump(&mut runtime, &sent.events.unwrap(), Decision::Accept);
    let bigger = RunSettings {
        model: Some("big".into()),
        ..settings.clone()
    };
    runtime.switch_model(bigger.clone()).unwrap();
    assert_eq!(runtime.run_settings(), bigger);
    let saved = &fixture.store.list().unwrap()[0];
    assert_eq!(saved.model.as_deref(), Some("big"));
    assert_eq!(saved.effort, Some(Effort::Low));
    assert_eq!(saved.toggles, ["fast"]);

    let again = runtime.switch_model(bigger).unwrap();
    assert!(!again.meta_changed, "the same settings change nothing");
}

#[test]
fn a_harness_that_cannot_switch_model_refuses() {
    let fixture = fixture();
    let mut runtime = open(&fixture, None);
    let error = runtime.switch_model(RunSettings::default()).unwrap_err();
    assert!(error.to_string().contains("cannot change model"), "{error}");
}

#[test]
fn completing_is_saved_without_counting_as_activity_and_a_new_message_reopens() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::ZERO));
    let events = runtime.send("one").unwrap().events.unwrap();
    pump(&mut runtime, &events, Decision::Accept);
    let updated_at = runtime.meta().updated_at;

    let update = runtime.set_completed(true);
    assert!(update.meta_changed);
    assert!(update.save_error.is_none());
    assert!(runtime.meta().is_completed());
    assert_eq!(runtime.meta().updated_at, updated_at);
    assert!(fixture.store.list().unwrap()[0].is_completed());
    assert!(!runtime.set_completed(true).meta_changed);

    runtime.send("two").unwrap();
    assert!(!runtime.meta().is_completed());
    assert!(!fixture.store.list().unwrap()[0].is_completed());
}

#[test]
fn asking_and_answering_are_status_changes_but_not_activity() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::ZERO));
    assert!(!runtime.is_working());
    let events = runtime.send("one").unwrap().events.unwrap();
    assert!(runtime.is_working());
    let mut seen = Vec::new();
    loop {
        let event = events.receiver.recv_blocking().unwrap();
        let was_working = runtime.is_working();
        let activity = runtime.meta().updated_at;
        let request = match &event {
            HarnessEvent::RequestOpened { request } => Some(request.id.clone()),
            _ => None,
        };
        let ended = matches!(event, HarnessEvent::TurnEnded { .. });
        std::thread::sleep(Duration::from_millis(2));
        let before = runtime.meta().in_status_since(now_millis());
        let update = runtime.handle_event(events.generation, event);
        let after = runtime.meta().in_status_since(now_millis());
        assert_eq!(after > before, was_working != runtime.is_working());
        if after > before {
            assert!(update.meta_changed);
            assert_eq!(fixture.store.list().unwrap(), [runtime.meta().clone()]);
            seen.push(runtime.is_working());
        }
        if ended {
            break;
        }
        assert_eq!(runtime.meta().updated_at, activity);
        if let Some(id) = request {
            runtime
                .respond(&id, Response::Decision(Decision::Accept))
                .unwrap();
        }
    }
    assert_eq!(seen, [false, true, false], "asked, answered, finished");
}

#[test]
fn a_finished_turn_is_unseen_until_marked_seen() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::ZERO));
    let saved = || fixture.store.list().unwrap()[0].unseen;

    let events = runtime.send("one").unwrap().events.unwrap();
    assert_eq!(saved(), None, "a running turn is not news yet");
    pump(&mut runtime, &events, Decision::Accept);
    assert_eq!(saved(), Some(Unseen::Reply));

    let updated_at = runtime.meta().updated_at;
    assert!(runtime.mark_seen().meta_changed);
    assert_eq!(saved(), None);
    assert_eq!(runtime.meta().updated_at, updated_at);
    assert!(!runtime.mark_seen().meta_changed);

    let since = runtime.meta().status_changed_at;
    assert!(runtime.mark_unread().meta_changed);
    assert_eq!(saved(), Some(Unseen::Marked));
    assert_eq!(runtime.meta().updated_at, updated_at);
    assert_eq!(runtime.meta().status_changed_at, since, "it stays in place");
    assert!(!runtime.mark_unread().meta_changed);

    runtime.send("two").unwrap();
    pump(&mut runtime, &events, Decision::Accept);
    runtime.set_completed(true);
    assert_eq!(saved(), None, "completing a chat settles its news");

    runtime.send("three").unwrap();
    runtime.session_closed(events.generation);
    assert_eq!(saved(), Some(Unseen::Failure));
    runtime.send("four").unwrap();
    assert_eq!(saved(), None, "writing to a chat settles its news");
}

#[test]
fn a_snoozed_chat_sleeps_through_replies_and_queued_messages() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::ZERO));
    let snoozed = || fixture.store.list().unwrap()[0].snoozed;
    let events = send(&mut runtime, "first");
    let request = play_until_asked(&mut runtime, &events);
    runtime.follow_up("second", FollowUp::Queue).unwrap();

    let activity = runtime.meta().updated_at;
    assert!(runtime.set_snoozed(Some(Snooze::UntilWoken)).meta_changed);
    assert_eq!(snoozed(), Some(Snooze::UntilWoken));
    assert_eq!(runtime.meta().updated_at, activity);
    assert!(!runtime.set_snoozed(Some(Snooze::UntilWoken)).meta_changed);
    assert!(
        !runtime.mark_seen().meta_changed,
        "looking does not wake it"
    );

    assert!(
        runtime
            .respond(&request, Response::Decision(Decision::Accept))
            .unwrap()
            .meta_changed
    );
    assert_eq!(snoozed(), None, "answering it wakes it");

    runtime.set_snoozed(Some(Snooze::UntilWoken));
    pump(&mut runtime, &events, Decision::Accept);
    runtime.send_next().unwrap().unwrap();
    assert_eq!(user_texts(&runtime), ["first", "second"]);
    assert_eq!(runtime.meta().snoozed, Some(Snooze::UntilWoken));
    assert_eq!(snoozed(), Some(Snooze::UntilWoken));
}

#[test]
fn a_new_request_a_failure_and_a_message_each_wake_a_snoozed_chat() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::ZERO));
    let snoozed = || fixture.store.list().unwrap()[0].snoozed;
    let snooze = |runtime: &mut ThreadRuntime| {
        runtime.set_snoozed(Some(Snooze::Until(u64::MAX)));
        assert!(snoozed().is_some());
    };

    let events = send(&mut runtime, "one");
    snooze(&mut runtime);
    let request = play_until_asked(&mut runtime, &events);
    assert_eq!(snoozed(), None, "it asked");

    snooze(&mut runtime);
    runtime.follow_up("and this", FollowUp::Queue).unwrap();
    assert_eq!(snoozed(), None, "written to while it works");
    finish(&mut runtime, &events, &request);

    snooze(&mut runtime);
    let queued = runtime.queue()[0].id.clone();
    runtime.send_queued(&queued).unwrap();
    assert_eq!(snoozed(), None, "a waiting message sent by hand");

    snooze(&mut runtime);
    runtime.session_closed(events.generation);
    assert_eq!(snoozed(), None, "it failed");

    snooze(&mut runtime);
    runtime.send("two").unwrap();
    assert_eq!(snoozed(), None, "written to");
}

#[test]
fn a_deleted_chat_stops_its_session_and_saves_nothing_more() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::ZERO));
    let sent = runtime.send("can you add titles?").unwrap();
    let events = sent.events.unwrap();
    let first = events.receiver.recv_blocking().unwrap();
    runtime.handle_event(events.generation, first);
    let thread_dir = fixture
        .dir
        .path()
        .join("threads")
        .join(fixture.meta.id.as_str());
    assert!(thread_dir.is_dir());

    runtime.delete().unwrap();
    assert!(!thread_dir.exists());
    while let Ok(event) = events.receiver.try_recv() {
        let update = runtime.handle_event(events.generation, event);
        assert!(update.change.finished.is_empty());
    }
    runtime
        .retitle("can you add titles?", "Chat titles")
        .unwrap();
    runtime.set_completed(true);
    runtime.session_closed(events.generation);

    assert!(!thread_dir.exists(), "nothing brought the folder back");
    assert!(fixture.store.list().unwrap().is_empty());
    assert!(runtime.send("still there?").is_err());
}

const PIXEL: &[u8] = b"\x89PNG\r\n\x1a\n and the rest";

struct Recording {
    replay: ReplayHarness,
    rewind: bool,
    steer: bool,
    started: Starts,
}

impl Harness for Recording {
    fn id(&self) -> HarnessId {
        self.replay.id()
    }

    fn name(&self) -> &str {
        self.replay.name()
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            rewind: self.rewind,
            steer: self.steer,
            ..self.replay.capabilities()
        }
    }

    fn start(&self, options: SessionOptions) -> anyhow::Result<SessionHandle> {
        self.started
            .lock()
            .unwrap()
            .push((options.resume.clone(), options.rewind));
        self.replay.start(options)
    }
}

fn recording(rewind: bool) -> (Option<Arc<dyn Harness>>, Starts) {
    let started = Starts::default();
    let harness = Recording {
        replay: ReplayHarness::demo(Duration::ZERO),
        rewind,
        steer: false,
        started: started.clone(),
    };
    (Some(Arc::new(harness)), started)
}

type Starts = Arc<Mutex<Vec<(Option<SessionRef>, bool)>>>;

fn say(runtime: &mut ThreadRuntime, events: &mut Option<SessionEvents>, message: Message) {
    let sent = runtime.send(message).unwrap();
    assert!(sent.update.save_error.is_none());
    if sent.events.is_some() {
        *events = sent.events;
    }
    pump(runtime, events.as_ref().unwrap(), Decision::Accept);
}

fn user_messages(runtime: &ThreadRuntime) -> Vec<(String, String)> {
    let said = |item: &Item| match &item.kind {
        ItemKind::UserMessage { text, .. } => Some((item.id.clone(), text.clone())),
        _ => None,
    };
    runtime
        .transcript()
        .items()
        .iter()
        .filter_map(said)
        .collect()
}

fn at_turn(turn: u32) -> Option<SessionRef> {
    Some(SessionRef {
        native_id: "replay-session".into(),
        resume_cursor: Some(format!("turn-{turn}")),
    })
}

#[test]
fn rewinding_hands_the_message_back_and_resumes_from_before_it() {
    let fixture = fixture();
    let (harness, started) = recording(true);
    let mut runtime = open(&fixture, harness.clone());
    let mut events = None;
    say(&mut runtime, &mut events, "one".into());
    say(&mut runtime, &mut events, "two".into());
    say(&mut runtime, &mut events, "three".into());
    let before = runtime.transcript().items().to_vec();

    let two = user_messages(&runtime)[1].0.clone();
    let rewound = runtime.rewind_to(&two).unwrap();
    assert_eq!(rewound.message, "two".into());
    assert!(rewound.update.save_error.is_none());
    assert_eq!(runtime.transcript().items(), &before[..5]);

    let saved = fixture.store.list().unwrap().remove(0);
    assert_eq!(saved.session, at_turn(1));
    let mut runtime = ThreadRuntime::open(saved, fixture.store.clone(), harness).unwrap();
    assert_eq!(runtime.transcript().items(), &before[..5]);

    say(&mut runtime, &mut events, "two, edited".into());
    assert_eq!(
        *started.lock().unwrap(),
        [(None, false), (at_turn(1), true)],
        "the harness is told where to go back to"
    );
    assert!(!runtime.meta().rewound, "a later resume is an ordinary one");
    let texts: Vec<String> = user_messages(&runtime).into_iter().map(|m| m.1).collect();
    assert_eq!(texts, ["one", "two, edited"]);
    assert_eq!(
        fixture.store.load_items(&fixture.meta.id).unwrap(),
        runtime.transcript().items()
    );
}

#[test]
fn an_edited_message_can_be_edited_again() {
    let fixture = fixture();
    let (harness, started) = recording(true);
    let mut runtime = open(&fixture, harness);
    let mut events = None;
    say(&mut runtime, &mut events, "one".into());
    for text in ["two", "two again", "two once more"] {
        say(&mut runtime, &mut events, text.into());
        let (id, _) = user_messages(&runtime)[1].clone();
        assert_eq!(runtime.rewind_to(&id).unwrap().message, text.into());
    }
    say(&mut runtime, &mut events, "done".into());
    assert_eq!(
        *started.lock().unwrap(),
        [
            (None, false),
            (at_turn(1), true),
            (at_turn(1), true),
            (at_turn(1), true)
        ]
    );
}

#[test]
fn rewinding_to_the_first_message_starts_over_on_any_harness() {
    let fixture = fixture();
    let (harness, started) = recording(false);
    let mut runtime = open(&fixture, harness);
    let mut events = None;
    say(&mut runtime, &mut events, "one".into());
    say(&mut runtime, &mut events, "two".into());

    let messages = user_messages(&runtime);
    assert!(!runtime.can_rewind_to(&messages[1].0));
    assert!(runtime.rewind_to(&messages[1].0).is_err());
    assert_eq!(
        user_messages(&runtime),
        messages,
        "a refusal changes nothing"
    );

    assert!(runtime.can_rewind_to(&messages[0].0));
    runtime.rewind_to(&messages[0].0).unwrap();
    assert!(runtime.transcript().items().is_empty());
    runtime.set_completed(true);
    assert!(
        fixture.store.list().unwrap()[0].is_completed(),
        "an emptied chat is still a saved one"
    );
    say(&mut runtime, &mut events, "one, edited".into());
    assert_eq!(*started.lock().unwrap(), [(None, false), (None, false)]);
}

#[test]
fn a_running_turn_and_an_unknown_place_cannot_be_rewound() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::from_millis(20)));
    runtime.send("one").unwrap();
    let (id, _) = user_messages(&runtime)[0].clone();
    let error = runtime.rewind_to(&id).unwrap_err();
    assert!(
        error.to_string().contains("Stop the current turn"),
        "{error}"
    );
    drop(runtime);

    let old = r#"{"id":"old-2","kind":"user_message","text":"from before this was recorded"}"#;
    fixture
        .store
        .append_item(&fixture.meta.id, &serde_json::from_str(old).unwrap())
        .unwrap();
    let runtime = open(&fixture, replay(Duration::ZERO));
    assert!(!runtime.can_rewind_to("old-2"));
    assert!(runtime.can_rewind_to(&id));
}

#[test]
fn rewinding_brings_the_attachments_back() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::ZERO));
    let notes = fixture.dir.path().join("notes.txt");
    fs::write(&notes, "notes").unwrap();
    let message = Message {
        text: "look".into(),
        uploads: vec![
            Upload::from_image("shot.png", PIXEL.to_vec()).unwrap(),
            Upload::File { path: notes },
        ],
        ..Message::default()
    };
    say(&mut runtime, &mut None, message.clone());

    let (id, _) = user_messages(&runtime)[0].clone();
    let image = runtime
        .transcript()
        .items()
        .iter()
        .find_map(|item| match &item.kind {
            ItemKind::UserMessage { attachments, .. } => match &attachments[0] {
                Attachment::Image { file, .. } => runtime.image_path(file),
                Attachment::File { .. } | Attachment::Chat(_) => None,
            },
            _ => None,
        })
        .unwrap();
    let hidden = image.with_extension("gone");
    fs::rename(&image, &hidden).unwrap();
    let error = runtime.rewind_to(&id).unwrap_err();
    assert!(error.to_string().contains("shot.png"), "{error}");
    assert_eq!(user_messages(&runtime).len(), 1, "nothing was cut");

    fs::rename(&hidden, &image).unwrap();
    assert_eq!(runtime.rewind_to(&id).unwrap().message, message);
}

fn send(runtime: &mut ThreadRuntime, text: &str) -> SessionEvents {
    let sent = runtime.send(text).unwrap();
    sent.events.expect("the first message starts a session")
}

fn play_until_asked(runtime: &mut ThreadRuntime, events: &SessionEvents) -> String {
    loop {
        let event = events.receiver.recv_blocking().unwrap();
        let asked = match &event {
            HarnessEvent::RequestOpened { request } => Some(request.id.clone()),
            _ => None,
        };
        runtime.handle_event(events.generation, event);
        if let Some(id) = asked {
            return id;
        }
    }
}

fn finish(runtime: &mut ThreadRuntime, events: &SessionEvents, request: &str) -> TurnOutcome {
    runtime
        .respond(request, Response::Decision(Decision::Accept))
        .unwrap();
    pump(runtime, events, Decision::Accept)
}

fn waiting(runtime: &ThreadRuntime) -> Vec<(&str, bool)> {
    let queue = runtime.queue().iter();
    queue
        .map(|entry| (entry.text.as_str(), entry.steering))
        .collect()
}

fn user_texts(runtime: &ThreadRuntime) -> Vec<String> {
    let messages = user_messages(runtime).into_iter();
    messages.map(|(_, text)| text).collect()
}

#[test]
fn a_steered_message_joins_the_transcript_when_the_agent_takes_it() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::ZERO));
    let events = send(&mut runtime, "first");
    let request = play_until_asked(&mut runtime, &events);

    let update = runtime.follow_up("and this", FollowUp::Steer).unwrap();
    assert!(update.meta_changed && update.save_error.is_none());
    assert_eq!(waiting(&runtime), [("and this", true)]);
    assert_eq!(user_texts(&runtime), ["first"]);
    let id = runtime.queue()[0].id.clone();
    assert!(
        runtime.edit_queued(&id).is_err(),
        "the agent has it already"
    );
    assert!(runtime.remove_queued(&id).is_err());

    assert_eq!(
        finish(&mut runtime, &events, &request),
        TurnOutcome::Completed
    );
    assert!(runtime.queue().is_empty());
    assert!(runtime.send_next().is_none());
    assert_eq!(user_texts(&runtime), ["first", "and this"]);
    let items = runtime.transcript().items();
    let steered = items
        .iter()
        .position(|item| matches!(item.kind, ItemKind::UserMessage { steered: true, .. }))
        .unwrap();
    assert!(matches!(
        items[steered + 1].kind,
        ItemKind::AssistantMessage { .. }
    ));
    assert!(!runtime.can_rewind_to(&items[steered].id));

    let saved = fixture.store.load_items(&fixture.meta.id).unwrap();
    assert_eq!(saved, items);
}

#[test]
fn queued_messages_are_sent_one_per_turn_in_order() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::ZERO));
    let events = send(&mut runtime, "first");
    let request = play_until_asked(&mut runtime, &events);
    for text in ["second", "third"] {
        runtime.follow_up(text, FollowUp::Queue).unwrap();
    }
    assert!(runtime.send_next().is_none(), "the turn is still running");

    finish(&mut runtime, &events, &request);
    for (sent, left) in [("second", 1), ("third", 0)] {
        runtime.send_next().unwrap().unwrap();
        assert_eq!(user_texts(&runtime).last().unwrap(), sent);
        assert_eq!(runtime.queue().len(), left);
        assert_eq!(
            pump(&mut runtime, &events, Decision::Accept),
            TurnOutcome::Completed
        );
    }
    assert!(runtime.send_next().is_none());
}

#[test]
fn stopping_pauses_the_queue_until_the_user_sends_again() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::ZERO));
    let events = send(&mut runtime, "first");
    play_until_asked(&mut runtime, &events);
    runtime.follow_up("steered", FollowUp::Steer).unwrap();
    runtime.interrupt().unwrap();
    assert!(!runtime.can_steer(), "the turn is on its way out");
    assert_eq!(
        pump(&mut runtime, &events, Decision::Accept),
        TurnOutcome::Interrupted
    );

    assert_eq!(waiting(&runtime), [("steered", false)], "nothing is lost");
    assert!(runtime.is_queue_paused());
    assert!(runtime.send_next().is_none());

    runtime.send("carry on").unwrap();
    pump(&mut runtime, &events, Decision::Accept);
    runtime.send_next().unwrap().unwrap();
    assert_eq!(user_texts(&runtime), ["first", "carry on", "steered"]);
}

#[test]
fn a_message_written_while_stopping_goes_next() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::ZERO));
    let events = send(&mut runtime, "first");
    play_until_asked(&mut runtime, &events);
    runtime.interrupt().unwrap();
    runtime.follow_up("do this", FollowUp::Steer).unwrap();
    assert_eq!(waiting(&runtime), [("do this", false)]);
    pump(&mut runtime, &events, Decision::Accept);
    runtime.send_next().unwrap().unwrap();
    assert_eq!(user_texts(&runtime), ["first", "do this"]);
}

#[test]
fn a_queued_message_can_be_sent_now_edited_or_removed() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::ZERO));
    let events = send(&mut runtime, "first");
    let request = play_until_asked(&mut runtime, &events);
    let picture = Upload::from_image("shot.png", PNG.to_vec()).unwrap();
    let message = Message {
        text: "look".into(),
        uploads: vec![picture],
        ..Message::default()
    };
    runtime.follow_up(message.clone(), FollowUp::Queue).unwrap();
    runtime.follow_up("drop me", FollowUp::Queue).unwrap();
    runtime.follow_up("now", FollowUp::Queue).unwrap();
    let ids: Vec<String> = runtime
        .queue()
        .iter()
        .map(|entry| entry.id.clone())
        .collect();
    let images = fixture
        .dir
        .path()
        .join("threads")
        .join(fixture.meta.id.as_str())
        .join("images");
    assert_eq!(fs::read_dir(&images).unwrap().count(), 1);

    let (_, edited) = runtime.edit_queued(&ids[0]).unwrap();
    assert_eq!(edited, message);
    assert!(!images.exists());
    runtime.remove_queued(&ids[1]).unwrap();
    assert!(runtime.remove_queued(&ids[1]).is_err());
    runtime.send_queued(&ids[2]).unwrap();
    assert_eq!(waiting(&runtime), [("now", true)]);

    finish(&mut runtime, &events, &request);
    assert_eq!(user_texts(&runtime), ["first", "now"]);
}

#[test]
fn a_reopened_chat_keeps_its_queue_but_waits_for_the_user() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::ZERO));
    let events = send(&mut runtime, "first");
    play_until_asked(&mut runtime, &events);
    runtime.follow_up("steered", FollowUp::Steer).unwrap();
    runtime.follow_up("queued", FollowUp::Queue).unwrap();
    drop(runtime);

    let meta = fixture.store.list().unwrap().remove(0);
    let mut reopened =
        ThreadRuntime::open(meta, fixture.store.clone(), replay(Duration::ZERO)).unwrap();
    assert_eq!(waiting(&reopened), [("steered", false), ("queued", false)]);
    assert!(reopened.is_queue_paused());
    assert!(reopened.send_next().is_none());

    let id = reopened.queue()[1].id.clone();
    let events = reopened.send_queued(&id).unwrap().events.unwrap();
    pump(&mut reopened, &events, Decision::Accept);
    reopened.send_next().unwrap().unwrap();
    assert_eq!(user_texts(&reopened), ["first", "queued", "steered"]);
}

#[test]
fn a_harness_that_cannot_steer_queues_instead() {
    let fixture = fixture();
    let (harness, _) = recording(true);
    let mut runtime = open(&fixture, harness);
    runtime.send("first").unwrap();
    assert!(!runtime.can_steer());
    runtime.follow_up("second", FollowUp::Steer).unwrap();
    assert_eq!(waiting(&runtime), [("second", false)]);
}

#[test]
fn a_queued_message_that_cannot_be_sent_stays_and_pauses_the_queue() {
    let fixture = fixture();
    let mut runtime = open(&fixture, replay(Duration::ZERO));
    let events = send(&mut runtime, "first");
    let request = play_until_asked(&mut runtime, &events);
    let file = fixture.dir.path().join("note.txt");
    fs::write(&file, "x").unwrap();
    runtime
        .follow_up(
            with_uploads("read it", vec![Upload::File { path: file }]),
            FollowUp::Queue,
        )
        .unwrap();
    finish(&mut runtime, &events, &request);
    runtime.session_closed(events.generation);
    fs::remove_dir_all(&runtime.meta().working_dir).unwrap();
    fs::write(&runtime.meta().working_dir, "in the way").unwrap();

    assert!(runtime.send_next().unwrap().is_err());
    assert_eq!(waiting(&runtime), [("read it", false)]);
    assert!(runtime.is_queue_paused());
    assert!(
        runtime.send_next().is_none(),
        "it is not tried again and again"
    );
}
