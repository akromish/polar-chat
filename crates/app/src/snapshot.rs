//! Draws the real window off-screen and saves it as a PNG.
//!
//! This is how to look at the UI without launching the app: run
//! `cargo test -p polar-chat snapshot` and open the files in
//! `target/snapshots/`.
//!
//! - `workspace.png`: the window after one full replayed turn.
//! - `gallery.png`: every kind of transcript row and every tool state at
//!   once. When adding a row kind or state, add it to
//!   `fixtures/gallery.jsonl` so it shows up here.

use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use gpui::{App, AppContext as _, Entity, HeadlessAppContext, WindowHandle, px, size};
use polar_core::{
    Decision, HarnessId, HarnessRegistry, Item, ItemKind, Response, ThreadId, ThreadMeta,
    ThreadStore, ToolStatus,
};
use polar_harness_replay::ReplayHarness;

use crate::thread::Thread;
use crate::workspace::Workspace;

const GALLERY_SCRIPT: &str = include_str!("../../../fixtures/gallery.jsonl");

struct Harnessed {
    cx: HeadlessAppContext,
    window: WindowHandle<Workspace>,
    store: ThreadStore,
    _data: tempfile::TempDir,
}

/// Opens the workspace off-screen over an empty data folder that `seed` may
/// fill first, with `harness` as the only harness.
fn open_workspace(
    harness: ReplayHarness,
    window_size: (f32, f32),
    seed: impl FnOnce(&ThreadStore),
) -> Harnessed {
    let data = tempfile::tempdir().unwrap();
    let store = ThreadStore::open(data.path()).unwrap();
    seed(&store);
    let mut harnesses = HarnessRegistry::default();
    harnesses.register(Arc::new(harness));

    let mut cx = HeadlessAppContext::with_platform(
        Arc::new(gpui_platform_apple::AppleTextSystem::new()),
        Arc::new(()),
        gpui_platform::current_headless_renderer,
    );
    let scratch_dir = data.path().join("scratch");
    let window = cx
        .open_window(size(px(window_size.0), px(window_size.1)), {
            let store = store.clone();
            move |_, cx| cx.new(|cx| Workspace::new(store, harnesses, None, scratch_dir, None, cx))
        })
        .unwrap();
    Harnessed {
        cx,
        window,
        store,
        _data: data,
    }
}

impl Harnessed {
    /// Runs the app until `done` holds. The replay harness sends from its
    /// own thread, so this has to wait in real time.
    fn wait_until(&mut self, what: &str, mut done: impl FnMut(&mut App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            self.cx.run_until_parked();
            if self.cx.update(&mut done) {
                return;
            }
            assert!(Instant::now() < deadline, "timed out waiting until {what}");
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn active_thread(&mut self) -> Entity<Thread> {
        self.window
            .update(&mut self.cx, |workspace, _, _| workspace.active_thread())
            .unwrap()
            .expect("a thread is selected")
    }

    fn save_snapshot(&mut self, name: &str, window_size: (f32, f32)) {
        self.cx.run_until_parked();
        let image = self.cx.capture_screenshot(self.window.into()).unwrap();
        assert!(image.width() >= window_size.0 as u32 && image.height() >= window_size.1 as u32);
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/snapshots")
            .join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        image.save(&path).unwrap();
    }
}

fn tool_statuses(items: &[Item]) -> Vec<ToolStatus> {
    items
        .iter()
        .filter_map(|item| match item.kind {
            ItemKind::ToolCall { status, .. } => Some(status),
            _ => None,
        })
        .collect()
}

#[test]
fn workspace_with_a_replayed_chat() {
    const SIZE: (f32, f32) = (1100., 720.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |_| {});

    // One chat left empty, then one that plays a full turn.
    let thread = app
        .window
        .update(&mut app.cx, |workspace, _, cx| {
            workspace.new_default_chat(cx);
            workspace.new_default_chat(cx);
            let thread = workspace.active_thread().expect("the new chat is selected");
            thread.update(cx, |thread, cx| thread.send("Show me the demo", cx));
            thread
        })
        .unwrap();

    // The turn pauses to ask before its tool call; allow it.
    app.wait_until("the approval request opens", |cx| {
        !thread.read(cx).runtime().transcript().requests().is_empty()
    });
    app.cx.update(|cx| {
        thread.update(cx, |thread, cx| {
            let request_id = thread.runtime().transcript().requests()[0].id.clone();
            thread.respond(&request_id, Response::Decision(Decision::Accept), cx);
        });
    });
    app.wait_until("the turn ends", |cx| {
        !thread.read(cx).runtime().transcript().is_turn_active()
    });

    app.cx.update(|cx| {
        let workspace = app.window.read(cx).unwrap();
        let titles: Vec<&str> = workspace
            .threads()
            .iter()
            .map(|meta| meta.title.as_str())
            .collect();
        assert_eq!(titles, ["Show me the demo", "New chat"]);

        let thread = thread.read(cx);
        assert_eq!(thread.problem(), None);
        let transcript = thread.runtime().transcript();
        assert_eq!(transcript.items().len(), 4);
        assert_eq!(tool_statuses(transcript.items()), [ToolStatus::Succeeded]);
    });

    // Only the chat that was used reached the disk, with its whole transcript.
    let saved = app.store.list().unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].title, "Show me the demo");
    assert!(saved[0].session.is_some());
    assert_eq!(app.store.load_items(&saved[0].id).unwrap().len(), 4);

    app.save_snapshot("workspace.png", SIZE);
}

#[test]
fn gallery_of_every_transcript_state() {
    const SIZE: (f32, f32) = (1100., 1500.);
    let harness = ReplayHarness::from_jsonl(GALLERY_SCRIPT, Duration::ZERO).unwrap();
    // A saved thread that already holds the two kinds of row a harness never
    // sends: the user's message and an error.
    let mut app = open_workspace(harness, SIZE, |store| {
        let id = ThreadId::generate();
        let meta = ThreadMeta::new(
            id.clone(),
            "Every state",
            HarnessId::new(ReplayHarness::ID),
            "/tmp/polar-gallery".into(),
        );
        store.save_meta(&meta).unwrap();
        let saved = [
            ItemKind::UserMessage {
                text: "An earlier message, loaded from disk".into(),
            },
            ItemKind::Error {
                message: "The harness stopped before finishing the turn.".into(),
            },
        ];
        for (index, kind) in saved.into_iter().enumerate() {
            let item = Item {
                id: format!("saved-{index}"),
                kind,
            };
            store.append_item(&id, &item).unwrap();
        }
    });

    // The saved thread is selected on startup. The script stops mid-turn on
    // purpose, leaving its running states and open requests on screen.
    let thread = app.active_thread();
    app.cx.update(|cx| {
        thread.update(cx, |thread, cx| thread.send("Show me every state", cx));
    });
    app.wait_until("both requests are open", |cx| {
        thread.read(cx).runtime().transcript().requests().len() == 2
    });

    // Check that each state is really present before taking its picture.
    app.cx.update(|cx| {
        let thread = thread.read(cx);
        assert_eq!(thread.problem(), None);
        let transcript = thread.runtime().transcript();
        assert!(transcript.is_turn_active());
        assert_eq!(
            tool_statuses(transcript.items()),
            [
                ToolStatus::Succeeded,
                ToolStatus::Failed,
                ToolStatus::Denied,
                ToolStatus::Cancelled,
                ToolStatus::Running,
                ToolStatus::Running,
            ]
        );
        let kinds: Vec<&str> = transcript
            .items()
            .iter()
            .map(|item| match item.kind {
                ItemKind::UserMessage { .. } => "user",
                ItemKind::AssistantMessage { .. } => "assistant",
                ItemKind::Reasoning { .. } => "reasoning",
                ItemKind::ToolCall { .. } => "tool",
                ItemKind::Error { .. } => "error",
            })
            .collect();
        for kind in ["user", "assistant", "reasoning", "tool", "error"] {
            assert!(kinds.contains(&kind), "no {kind} row in {kinds:?}");
        }
        let awaiting = transcript
            .items()
            .iter()
            .filter(|item| transcript.request_for_item(&item.id).is_some())
            .count();
        assert_eq!(awaiting, 1, "one tool call is awaiting approval");
    });

    app.save_snapshot("gallery.png", SIZE);
}
