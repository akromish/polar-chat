//! Draws the real window off-screen and saves it as a PNG.
//!
//! This is how to look at the UI without launching the app: run
//! `cargo test -p polar-chat snapshot` and open the files in
//! `target/snapshots/`.
//!
//! - `home.png`: the home screen, where a new chat begins.
//! - `workspace.png`: the window after one full replayed turn.
//! - `gallery.png`: every kind of transcript row and every tool state at
//!   once. When adding a row kind or state, add it to
//!   `fixtures/gallery.jsonl` so it shows up here.

use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use gpui::{App, AppContext as _, Entity, HeadlessAppContext, Keystroke, WindowHandle, px, size};
use polar_core::{
    Capabilities, Decision, Harness, HarnessId, HarnessRegistry, Item, ItemKind, PermissionMode,
    Response, SessionHandle, SessionOptions, ThreadId, ThreadMeta, ThreadStore, ToolStatus,
};
use polar_harness_replay::ReplayHarness;

use crate::home_view::HomeView;
use crate::thread::Thread;
use crate::thread_view::ThreadView;
use crate::workspace::{Workspace, WorkspaceOptions};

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
    harness: impl Harness + 'static,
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
    cx.update(crate::ui::init);
    let working_dir = data.path().join("workspace");
    let window = cx
        .open_window(size(px(window_size.0), px(window_size.1)), {
            let store = store.clone();
            move |window, cx| {
                cx.new(|cx| {
                    Workspace::new(
                        WorkspaceOptions {
                            store,
                            harnesses,
                            default_harness: None,
                            working_dir,
                            permission_mode: PermissionMode::Ask,
                            startup_problem: None,
                        },
                        window,
                        cx,
                    )
                })
            }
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

    /// Presses keys as a user would, e.g. `"h i shift-enter enter"`.
    fn press(&mut self, keystrokes: &'static str) {
        for keystroke in keystrokes.split(' ') {
            let keystroke = Keystroke::parse(keystroke).unwrap();
            self.cx
                .update_window(self.window.into(), |_, window, cx| {
                    window.dispatch_keystroke(keystroke, cx);
                })
                .unwrap();
        }
        self.cx.run_until_parked();
    }

    fn home(&mut self) -> Entity<HomeView> {
        self.window
            .update(&mut self.cx, |workspace, _, _| workspace.home())
            .unwrap()
    }

    /// The thread on screen, if one is. `None` means the home screen is.
    fn active(&mut self) -> Option<(Entity<Thread>, Entity<ThreadView>)> {
        self.window
            .update(&mut self.cx, |workspace, _, _| {
                Some((workspace.active_thread()?, workspace.active_view()?))
            })
            .unwrap()
    }

    /// Sends `text` from the home screen, as a user starting a chat does.
    fn start_chat(&mut self, text: &str) -> (Entity<Thread>, Entity<ThreadView>) {
        let home = self.home();
        self.window
            .update(&mut self.cx, |_, window, cx| {
                home.update(cx, |home, cx| home.type_and_submit(text, window, cx));
            })
            .unwrap();
        self.cx.run_until_parked();
        self.active().expect("the new chat is on screen")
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

    // The app opens on the home screen, with nothing listed.
    assert!(app.active().is_none());
    app.save_snapshot("home.png", SIZE);

    // A chat that plays a full turn, started the way a user starts it:
    // typed into the home screen's composer and submitted.
    let (thread, view) = app.start_chat("Show me the demo");
    let home = app.home();
    app.cx.update(|cx| {
        assert_eq!(home.read(cx).input_text(cx), "", "sent text is cleared");
        assert_eq!(home.read(cx).problem(), None);
    });

    // Text submitted while the turn runs is not sent, and is not lost.
    app.wait_until("the message is sent", |cx| {
        thread.read(cx).runtime().transcript().is_turn_active()
    });
    app.window
        .update(&mut app.cx, |_, window, cx| {
            view.update(cx, |view, cx| view.type_and_submit("too early", window, cx));
        })
        .unwrap();
    app.cx.run_until_parked();
    app.cx.update(|cx| {
        assert_eq!(view.read(cx).input_text(cx), "too early");
        let user_messages = thread
            .read(cx)
            .runtime()
            .transcript()
            .items()
            .iter()
            .filter(|item| matches!(item.kind, ItemKind::UserMessage { .. }))
            .count();
        assert_eq!(user_messages, 1, "the second message was not sent");
    });
    // Empty the field again so the picture shows its placeholder.
    app.window
        .update(&mut app.cx, |_, window, cx| {
            view.update(cx, |view, cx| view.type_and_submit("", window, cx));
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
        assert_eq!(titles, ["Show me the demo"]);

        let thread = thread.read(cx);
        assert_eq!(thread.problem(), None);
        let transcript = thread.runtime().transcript();
        assert_eq!(transcript.items().len(), 4);
        assert_eq!(tool_statuses(transcript.items()), [ToolStatus::Succeeded]);
    });

    // The chat reached the disk with its whole transcript.
    let saved = app.store.list().unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].title, "Show me the demo");
    assert!(saved[0].session.is_some());
    assert_eq!(app.store.load_items(&saved[0].id).unwrap().len(), 4);

    app.save_snapshot("workspace.png", SIZE);
}

/// The keyboard path, end to end: the app opens with the home screen's
/// composer focused, typed characters land in it, Shift+Enter breaks the
/// line, and Enter starts the chat and moves focus to its composer.
#[test]
fn typing_on_the_home_screen_and_pressing_enter_starts_a_chat() {
    const SIZE: (f32, f32) = (900., 600.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::from_millis(50)), SIZE, |_| {});
    let home = app.home();
    // Keys are routed by what the last frame drew, so draw one first.
    app.cx.run_until_parked();
    app.cx.capture_screenshot(app.window.into()).unwrap();

    app.press("h i shift-enter y o");
    app.cx
        .update(|cx| assert_eq!(home.read(cx).input_text(cx), "hi\nyo"));
    assert!(app.active().is_none(), "typing alone starts nothing");
    assert!(app.store.list().unwrap().is_empty());

    app.press("enter");
    let (thread, view) = app.active().expect("the chat is on screen");
    app.cx.update(|cx| {
        let transcript = thread.read(cx).runtime().transcript();
        assert_eq!(
            transcript.items()[0].kind,
            ItemKind::UserMessage {
                text: "hi\nyo".into()
            }
        );
        assert!(transcript.is_turn_active());
        assert_eq!(home.read(cx).input_text(cx), "", "the field clears");
    });

    // Focus followed into the chat: keys now land in its composer.
    app.cx.capture_screenshot(app.window.into()).unwrap();
    app.press("o k");
    app.cx.update(|cx| {
        assert_eq!(view.read(cx).input_text(cx), "ok");
        assert_eq!(home.read(cx).input_text(cx), "");
    });
    app.window
        .update(&mut app.cx, |_, window, cx| {
            view.update(cx, |view, cx| view.type_and_submit("", window, cx));
        })
        .unwrap();

    // Enter on an empty field sends nothing.
    app.press("enter");
    app.cx.update(|cx| {
        let user_messages = thread
            .read(cx)
            .runtime()
            .transcript()
            .items()
            .iter()
            .filter(|item| matches!(item.kind, ItemKind::UserMessage { .. }))
            .count();
        assert_eq!(user_messages, 1);
    });
}

/// A harness whose sessions never start, like a CLI that is not installed.
struct Broken;

impl Harness for Broken {
    fn id(&self) -> HarnessId {
        HarnessId::new("broken")
    }

    fn name(&self) -> &str {
        "Broken"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }

    fn start(&self, _: SessionOptions) -> anyhow::Result<SessionHandle> {
        anyhow::bail!("The broken harness is not installed.")
    }
}

/// A first message that cannot be sent makes no thread: the home screen
/// stays, says why, and still holds the text.
#[test]
fn a_chat_that_cannot_start_stays_on_the_home_screen() {
    let mut app = open_workspace(Broken, (900., 600.), |_| {});
    let home = app.home();
    app.window
        .update(&mut app.cx, |_, window, cx| {
            home.update(cx, |home, cx| home.type_and_submit("hello", window, cx));
        })
        .unwrap();
    app.cx.run_until_parked();

    assert!(app.active().is_none());
    app.cx.update(|cx| {
        assert_eq!(home.read(cx).input_text(cx), "hello");
        assert_eq!(
            home.read(cx).problem().as_deref(),
            Some("The broken harness is not installed.")
        );
        assert!(app.window.read(cx).unwrap().threads().is_empty());
    });
    assert!(app.store.list().unwrap().is_empty());
}

#[test]
fn gallery_of_every_transcript_state() {
    const SIZE: (f32, f32) = (1100., 2250.);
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

    // Open the saved thread from the sidebar. The script stops mid-turn on
    // purpose, leaving its running states and open requests on screen.
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            let id = workspace.threads()[0].id.clone();
            workspace.select(id, window, cx);
        })
        .unwrap();
    let (thread, _) = app.active().expect("the saved thread is on screen");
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
                ToolStatus::Succeeded,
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
