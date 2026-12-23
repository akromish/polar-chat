use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use polar_core::runtime::SessionEvents;
use polar_core::{
    ChatState, DEFAULT_TITLE, Decision, FollowUp, HarnessEvent, HarnessId, HarnessRegistry, Item,
    ItemKind, ItemPatch, Patch, PermissionMode, Publisher, Response, Snapshot, ThreadId,
    ThreadMeta, ThreadRuntime, ThreadStore, Upload,
};
use polar_harness_replay::ReplayHarness;
use serde_json::{Value, json};

const GALLERY: &str = include_str!("../../../fixtures/gallery.jsonl");

const PATIENCE: Duration = Duration::from_secs(5);

struct Mirrored {
    runtime: ThreadRuntime,
    publisher: Publisher,
    mirror: ChatState,
    bytes: usize,
    _dir: tempfile::TempDir,
}

fn across<T: serde::Serialize + serde::de::DeserializeOwned>(value: &T) -> T {
    serde_json::from_str(&serde_json::to_string(value).unwrap()).unwrap()
}

fn harnesses(script: Option<&str>) -> HarnessRegistry {
    let mut harnesses = HarnessRegistry::default();
    harnesses.register(Arc::new(match script {
        Some(script) => ReplayHarness::from_jsonl(script, Duration::ZERO).unwrap(),
        None => ReplayHarness::demo(Duration::ZERO),
    }));
    harnesses
}

fn shown(state: &ChatState) -> Value {
    let Snapshot {
        standing, items, ..
    } = Snapshot::of(state);
    json!({ "standing": standing, "items": items })
}

fn next(events: &SessionEvents) -> HarnessEvent {
    let deadline = Instant::now() + PATIENCE;
    while Instant::now() < deadline {
        if let Ok(event) = events.receiver.try_recv() {
            return event;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("the turn never went on");
}

impl Mirrored {
    fn new(script: Option<&str>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = ThreadStore::open(dir.path()).unwrap();
        let harness = HarnessId::new(ReplayHarness::ID);
        let work = dir.path().join("work");
        let meta = ThreadMeta::new(ThreadId::generate(), DEFAULT_TITLE, harness.clone(), work);
        let harnesses = harnesses(script);
        let mut runtime = ThreadRuntime::open(meta, store, harnesses.get(&harness)).unwrap();
        runtime.offer_harnesses(harnesses.clone());
        let publisher = Publisher::new(runtime.state());
        let snapshot = across(&Snapshot::of(runtime.state()));
        let mirror = ChatState::from_snapshot(snapshot, harnesses, PathBuf::from("/images"));
        Self {
            runtime,
            publisher,
            mirror,
            bytes: 0,
            _dir: dir,
        }
    }

    fn follow(&mut self, updated: &[usize]) {
        if let Some(patch) = self.publisher.patch(self.runtime.state(), updated) {
            self.bytes += serde_json::to_string(&patch).unwrap().len();
            self.mirror.patch(across(&patch)).unwrap();
        }
        assert_eq!(shown(&self.mirror), shown(self.runtime.state()));
        assert_eq!(self.mirror.activity(), self.runtime.activity());
        assert_eq!(self.mirror.outline().ended, self.runtime.outline().ended);
    }

    fn run(&mut self, events: &SessionEvents) {
        loop {
            let event = next(events);
            let request = match &event {
                HarnessEvent::RequestOpened { request } => Some(request.id.clone()),
                _ => None,
            };
            let ended = matches!(event, HarnessEvent::TurnEnded { .. });
            let update = self.runtime.handle_event(events.generation, event);
            self.follow(&update.change.updated);
            if let Some(request) = request {
                let response = Response::Decision(Decision::Accept);
                self.runtime.respond(&request, response).unwrap();
            }
            if ended {
                return;
            }
        }
    }
}

#[test]
fn a_mirror_shows_what_the_chat_shows_after_every_event() {
    let ended = json!({ "type": "turn_ended", "outcome": { "status": "interrupted" } });
    let gallery = format!("{}\n{ended}", GALLERY.trim_end());
    for script in [None, Some(gallery.as_str())] {
        let mut chat = Mirrored::new(script);
        let sent = chat.runtime.send("Show me").unwrap();
        chat.follow(&sent.update.change.updated);
        let events = sent.events.unwrap();
        let queued = chat.runtime.follow_up("And then", FollowUp::Queue).unwrap();
        chat.follow(&queued.change.updated);
        chat.run(&events);
        let next = chat.runtime.send_next().unwrap().unwrap();
        chat.follow(&next.update.change.updated);
        chat.run(&events);
        assert!(chat.mirror.meta().queue.is_empty());
    }
}

#[test]
fn a_mirror_follows_a_rewind_and_the_message_sent_after_it() {
    let mut chat = Mirrored::new(None);
    let sent = chat.runtime.send("First").unwrap();
    chat.follow(&[]);
    chat.run(&sent.events.unwrap());
    let first = chat.runtime.transcript().items()[0].id.clone();
    assert!(chat.mirror.can_rewind_to(&first));
    chat.runtime.rewind_to(&first).unwrap();
    chat.follow(&[]);
    assert!(chat.mirror.transcript().items().is_empty());
    chat.runtime.send("Again").unwrap();
    chat.follow(&[]);
}

#[test]
fn a_mirror_says_what_mode_and_which_images_the_chat_has() {
    let mut chat = Mirrored::new(None);
    let png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut message = polar_core::Message::from("Look");
    message.uploads = vec![Upload::from_image("shot.png", png).unwrap()];
    chat.runtime.send(message).unwrap();
    chat.follow(&[]);
    chat.runtime
        .set_permission_mode(PermissionMode::FullAccess)
        .unwrap();
    chat.follow(&[]);
    assert_eq!(chat.mirror.permission_mode(), PermissionMode::FullAccess);
    assert_eq!(
        chat.mirror.image_path("a.png"),
        Some(PathBuf::from("/images/a.png"))
    );
    assert_eq!(chat.mirror.image_path("../a.png"), None);
}

#[test]
fn streamed_text_is_sent_once_however_long_it_gets() {
    let word = "word ".repeat(20);
    let delta = json!({ "type": "text_delta", "item_id": "a", "delta": word });
    let item = |text: &str| json!({ "id": "a", "kind": "assistant_message", "text": text });
    let mut script = vec![
        json!({ "type": "turn_started" }),
        json!({ "type": "item_started", "item": item("") }),
    ];
    script.extend(std::iter::repeat_n(delta, 200));
    script.push(json!({ "type": "item_completed", "item": item(&word.repeat(200)) }));
    script.push(json!({ "type": "turn_ended", "outcome": { "status": "completed" } }));
    let script: Vec<String> = script.iter().map(Value::to_string).collect();

    let mut chat = Mirrored::new(Some(&script.join("\n")));
    let sent = chat.runtime.send("Talk").unwrap();
    chat.follow(&[]);
    chat.run(&sent.events.unwrap());
    let written = word.len() * 200;
    assert!(chat.bytes < written * 4, "{} bytes", chat.bytes);
}

#[test]
fn a_change_that_does_not_follow_the_last_one_is_refused() {
    let mut chat = Mirrored::new(None);
    let item = Item {
        id: "a".into(),
        kind: ItemKind::AssistantMessage { text: "ab".into() },
    };
    let patch = |change| Patch {
        items: vec![change],
        ..Patch::default()
    };
    let put = |index| ItemPatch::Put {
        index,
        item: item.clone(),
    };
    let append = |from| ItemPatch::Append {
        index: 0,
        from,
        text: "c".into(),
    };
    assert!(chat.mirror.patch(patch(put(1))).is_err());
    chat.mirror.patch(patch(put(0))).unwrap();
    assert!(chat.mirror.patch(patch(append(1))).is_err());
    chat.mirror.patch(patch(append(2))).unwrap();
    assert!(chat.mirror.patch(patch(ItemPatch::Cut { len: 2 })).is_err());
    let text = chat.mirror.transcript().items()[0].kind.streaming_text();
    assert_eq!(text, Some("abc"));
}
