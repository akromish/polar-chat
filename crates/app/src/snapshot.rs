//! Draws the real window off-screen and saves it as a PNG.
//!
//! This is how to look at the UI without launching the app: run
//! `cargo test -p polar-chat snapshot` and open `target/snapshots/workspace.png`.

use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, HeadlessAppContext, px, size};
use polar_core::{HarnessRegistry, ItemKind, ThreadStore};
use polar_harness_replay::ReplayHarness;

use crate::workspace::Workspace;

const WINDOW_WIDTH: f32 = 1100.;
const WINDOW_HEIGHT: f32 = 720.;

fn snapshot_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/snapshots")
        .join(name)
}

#[test]
fn workspace_with_a_replayed_chat() {
    let data = tempfile::tempdir().unwrap();
    let store = ThreadStore::open(data.path()).unwrap();
    let mut harnesses = HarnessRegistry::default();
    harnesses.register(Arc::new(ReplayHarness::demo(Duration::ZERO)));

    let mut cx = HeadlessAppContext::with_platform(
        Arc::new(gpui_platform_apple::AppleTextSystem::new()),
        Arc::new(()),
        gpui_platform::current_headless_renderer,
    );
    let scratch_dir = data.path().join("scratch");
    let window = cx
        .open_window(size(px(WINDOW_WIDTH), px(WINDOW_HEIGHT)), {
            let store = store.clone();
            move |_, cx| cx.new(|cx| Workspace::new(store, harnesses, None, scratch_dir, None, cx))
        })
        .unwrap();

    // One chat left empty, then one with a full replayed turn.
    let thread = window
        .update(&mut cx, |workspace, _, cx| {
            workspace.new_default_chat(cx);
            workspace.new_default_chat(cx);
            let thread = workspace.active_thread().expect("the new chat is selected");
            thread.update(cx, |thread, cx| thread.send("Show me the demo", cx));
            thread
        })
        .unwrap();

    // The replay harness sends from its own thread, so wait for the turn to
    // start and then to finish.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        let done = cx.update(|cx| {
            let transcript = thread.read(cx).transcript();
            transcript.items().len() >= 4 && !transcript.is_turn_active()
        });
        if done {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the replayed turn never finished"
        );
        thread::sleep(Duration::from_millis(2));
    }

    cx.update(|cx| {
        let workspace = window.read(cx).unwrap();
        let titles: Vec<&str> = workspace
            .threads()
            .iter()
            .map(|meta| meta.title.as_str())
            .collect();
        assert_eq!(titles, ["Show me the demo", "New chat"]);

        let transcript = thread.read(cx).transcript();
        assert!(matches!(
            transcript.items()[0].kind,
            ItemKind::UserMessage { .. }
        ));
        assert!(matches!(
            transcript.items()[2].kind,
            ItemKind::ToolCall { .. }
        ));
    });

    // Only the chat that was used reached the disk, with its whole transcript.
    let saved = store.list().unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].title, "Show me the demo");
    assert_eq!(
        saved[0].harness_session_id.as_deref(),
        Some("replay-session")
    );
    assert_eq!(store.load_items(&saved[0].id).unwrap().len(), 4);

    let image = cx.capture_screenshot(window.into()).unwrap();
    assert!(image.width() >= WINDOW_WIDTH as u32 && image.height() >= WINDOW_HEIGHT as u32);
    let path = snapshot_path("workspace.png");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    image.save(&path).unwrap();
}
