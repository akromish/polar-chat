use std::cell::RefCell;
use std::collections::HashSet;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use gpui::{
    AnyWindowHandle, App, AppContext as _, ClipboardEntry, ClipboardItem, Context, Entity,
    ExternalPaths, FileDropEvent, HeadlessAppContext, Image, ImageFormat, InputEvent as _,
    Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseExitEvent, MouseMoveEvent,
    MouseUpEvent, ScrollDelta, ScrollEvent, Window, point, px, size,
};
use polar_core::{
    Attachment, BackgroundOutcome, BackgroundTask, Cancel, Capabilities, ChatRef, Choice,
    CompletedWorktrees, Decision, Drafts, Effort, Fate, FollowUp, Harness, HarnessEvent, HarnessId,
    HarnessRegistry, Item, ItemKind, Load, Message, Model, ModelScores, Origin, PermissionChoice,
    PermissionMode, PlanStatus, PlanStep, Request, RequestKind, Response, RunSettings, Section,
    Session, SessionHandle, SessionOptions, Snooze, ThemeChoice, ThreadId, ThreadMeta, ThreadStore,
    TitleChoice, Toggle, ToolStatus, TurnOutcome, Unseen, UpdateChecks, Upload, UsageLimit,
    now_millis, snooze_choices,
};
use polar_harness_replay::ReplayHarness;
use polar_quran::{
    Font, FontName, Keys, Library, PAGES, Problem, QuranSource, Saved, VerseKey, WordKey, made_up,
};

mod accessibility;
mod chats;
mod drafts;
mod machines;
mod moving;
mod panel;
mod scores;
mod updates;
mod visits;

use crate::home_view::{HomeMenu, HomeView};
use crate::message_input::MessageInput;
use crate::model_menu::ModelMenuEvent;
use crate::quran_view::{QuranView, Reading};
use crate::thread::{Thread, ThreadEvent};
use crate::thread_view::ThreadView;
use crate::workspace::{Dialog, Workspace, WorkspaceOptions};

const GALLERY_SCRIPT: &str = include_str!("../../../fixtures/gallery.jsonl");

fn test_shell() -> polar_terminal::Command {
    polar_terminal::Command {
        program: "/bin/sh".into(),
        args: vec![
            "-c".into(),
            "printf 'hello from the shell\\n'; exec cat".into(),
        ],
    }
}

const COMPLETED_HEADING_FROM_BOTTOM: f32 = 53.;

const RUNNING_HEADING_FROM_BOTTOM: f32 = 204.;

const PICTURE: &[u8] = include_bytes!("../assets/brand/app-icon.png");

const MAC_LOAD: Load = Load {
    cores: 8,
    busy_cores: 2.5,
    memory: 16 << 30,
    free_memory: 11 << 30,
};

#[derive(Default)]
struct StandInMicrophone {
    started: Mutex<Vec<(polar_speech::Session, Vec<String>)>>,
}

impl StandInMicrophone {
    fn session(&self) -> polar_speech::Session {
        self.started.lock().unwrap().last().unwrap().0.clone()
    }
}

impl polar_speech::Dictate for StandInMicrophone {
    fn prepare(&self) {}

    fn start(&self, words: Vec<String>) -> polar_speech::Recording {
        let (recording, session) = polar_speech::recording();
        self.started.lock().unwrap().push((session, words));
        recording
    }
}

#[derive(Clone, Copy)]
struct AppWindow(AnyWindowHandle);

impl AppWindow {
    fn workspace(self, cx: &App) -> Entity<Workspace> {
        crate::ui::window_content(self.0, cx)
    }

    fn read(self, cx: &App) -> &Workspace {
        self.workspace(cx).read(cx)
    }

    fn update<R>(
        self,
        cx: &mut HeadlessAppContext,
        act: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) -> R,
    ) -> anyhow::Result<R> {
        let workspace = cx.update(|cx| self.workspace(cx));
        cx.update_window(self.0, |_, window, cx| {
            workspace.update(cx, |workspace, cx| act(workspace, window, cx))
        })
    }
}

impl From<AppWindow> for AnyWindowHandle {
    fn from(window: AppWindow) -> Self {
        window.0
    }
}

struct Harnessed {
    quran: Arc<StandInQuran>,
    microphone: Arc<StandInMicrophone>,
    cx: HeadlessAppContext,
    window: AppWindow,
    store: ThreadStore,
    _data: tempfile::TempDir,
}

fn open_workspace(
    harness: impl Harness + 'static,
    window_size: (f32, f32),
    seed: impl FnOnce(&ThreadStore),
) -> Harnessed {
    open_workspace_with(vec![Arc::new(harness)], window_size, seed)
}

fn open_workspace_with(
    harnesses: Vec<Arc<dyn Harness>>,
    window_size: (f32, f32),
    seed: impl FnOnce(&ThreadStore),
) -> Harnessed {
    open_workspace_changed(harnesses, window_size, seed, |_| {})
}

fn open_workspace_changed(
    harnesses: Vec<Arc<dyn Harness>>,
    window_size: (f32, f32),
    seed: impl FnOnce(&ThreadStore),
    change: impl FnOnce(&mut WorkspaceOptions),
) -> Harnessed {
    let data = tempfile::tempdir().unwrap();
    let store = ThreadStore::open(data.path()).unwrap();
    seed(&store);
    let microphone = Arc::new(StandInMicrophone::default());
    let quran = Arc::new(StandInQuran::default());
    let mut options = stand_in_options(
        data.path(),
        store.clone(),
        harnesses,
        quran.clone(),
        microphone.clone(),
    );
    change(&mut options);

    let mut cx = HeadlessAppContext::with_platform(
        Arc::new(gpui_platform_apple::AppleTextSystem::new()),
        Arc::new(crate::ui::Assets),
        gpui_platform::current_headless_renderer,
    );
    cx.update(crate::ui::init);
    cx.update(|cx| crate::ui::apply_theme(crate::theme::Scheme::Dark, cx));
    let window = cx
        .open_window(
            size(px(window_size.0), px(window_size.1)),
            move |window, cx| {
                let workspace = cx.new(|cx| Workspace::new(options, window, cx));
                crate::ui::window_root(workspace, window, cx)
            },
        )
        .unwrap();
    cx.run_until_parked();
    Harnessed {
        microphone,
        quran,
        cx,
        window: AppWindow(window.into()),
        store,
        _data: data,
    }
}

fn stand_in_options(
    data: &std::path::Path,
    store: ThreadStore,
    harnesses: Vec<Arc<dyn Harness>>,
    quran: Arc<StandInQuran>,
    microphone: Arc<StandInMicrophone>,
) -> WorkspaceOptions {
    let mut registry = HarnessRegistry::default();
    for harness in harnesses {
        registry.register(harness);
    }
    let working_dir = data.join("workspace");
    std::fs::create_dir_all(working_dir.join("jobradar")).unwrap();
    WorkspaceOptions {
        store,
        drafts: Drafts::open(data).unwrap(),
        harnesses: registry,
        default_harness: None,
        working_dir: Some(working_dir),
        chat_folders: data.join("own"),
        permission_mode: PermissionChoice::default(),
        theme: ThemeChoice::Dark,
        follow_up: FollowUp::default(),
        title_model: TitleChoice::HarnessDefault,
        completed_worktrees: CompletedWorktrees::default(),
        update_checks: UpdateChecks::default(),
        model_scores: ModelScores::default(),
        sidebar_width: None,
        sidebar_hidden: false,
        panel_width: None,
        quran,
        quran_verse: None,
        quran_reading: None,
        terminal_command: Some(test_shell()),
        app_tools: None,
        dictation: Some(microphone),
        dictation_words: vec!["GPUI".into()],
        machines: Vec::new(),
        last_machine: None,
        any_machine: false,
        read_load: Arc::new(|| Ok(MAC_LOAD)),
        machines_dir: data.join("machines"),
        connect: crate::workspace::over_ssh(),
        set_up: Arc::new(machines::NoSsh),
        find_offer: Arc::new(|_| Ok(None)),
        find_scores: Arc::new(|| anyhow::bail!("not in this test")),
        settings_file: data.join("settings.json"),
        startup_problem: None,
    }
}

impl Harnessed {
    fn wait_until(&mut self, what: &str, done: impl FnMut(&mut App) -> bool) {
        self.wait_at_most(Duration::from_secs(10), what, done);
    }

    fn wait_at_most(
        &mut self,
        patience: Duration,
        what: &str,
        mut done: impl FnMut(&mut App) -> bool,
    ) {
        let deadline = Instant::now() + patience;
        loop {
            self.cx.run_until_parked();
            if self.cx.update(&mut done) {
                return;
            }
            assert!(Instant::now() < deadline, "timed out waiting until {what}");
            thread::sleep(Duration::from_millis(2));
        }
    }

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

    fn active(&mut self) -> Option<(Entity<Thread>, Entity<ThreadView>)> {
        self.window
            .update(&mut self.cx, |workspace, _, _| {
                Some((workspace.active_thread()?, workspace.active_view()?))
            })
            .unwrap()
    }

    fn work_in_the_base_folder(&mut self) {
        let base = self._data.path().join("workspace");
        let home = self.home();
        self.cx
            .update(|cx| home.update(cx, |home, cx| home.pick_folder(Some(&base), cx)));
    }

    fn start_chat(&mut self, text: &str) -> (Entity<Thread>, Entity<ThreadView>) {
        let started = self.start_chat_without_its_events(text);
        self.cx.run_until_parked();
        started
    }

    fn start_chat_without_its_events(
        &mut self,
        text: &str,
    ) -> (Entity<Thread>, Entity<ThreadView>) {
        let home = self.home();
        self.window
            .update(&mut self.cx, |_, window, cx| {
                home.update(cx, |home, cx| home.type_and_submit(text, window, cx));
            })
            .unwrap();
        self.active().expect("the new chat is on screen")
    }

    fn type_in_chat(&mut self, view: &Entity<ThreadView>, text: &str) {
        self.window
            .update(&mut self.cx, |_, window, cx| {
                view.update(cx, |view, cx| view.type_and_submit(text, window, cx));
            })
            .unwrap();
        self.cx.run_until_parked();
    }

    fn in_model_menu(&mut self, view: &Entity<ThreadView>, events: &[ModelMenuEvent]) {
        self.window
            .update(&mut self.cx, |_, window, cx| {
                view.update(cx, |view, cx| {
                    for event in events {
                        view.handle_model_menu(event, window, cx);
                    }
                });
            })
            .unwrap();
        self.cx.run_until_parked();
    }

    fn mouse(&mut self, event: impl gpui::InputEvent) {
        let event = event.to_platform_input();
        self.cx
            .update_window(self.window.into(), |_, window, cx| {
                window.dispatch_event(event, cx);
            })
            .unwrap();
        self.cx.run_until_parked();
        self.cx.capture_screenshot(self.window.into()).unwrap();
    }

    fn click(&mut self, x: f32, y: f32) {
        let position = point(px(x), px(y));
        self.mouse(MouseDownEvent {
            button: MouseButton::Left,
            position,
            click_count: 1,
            ..Default::default()
        });
        self.mouse(MouseUpEvent {
            button: MouseButton::Left,
            position,
            click_count: 1,
            ..Default::default()
        });
    }

    fn drag_files_over(&mut self, paths: &[PathBuf], x: f32, y: f32) {
        self.mouse(FileDropEvent::Entered {
            position: point(px(x), px(y)),
            paths: ExternalPaths(paths.iter().cloned().collect()),
        });
    }

    fn drop_files(&mut self, x: f32, y: f32) {
        self.mouse(FileDropEvent::Submit {
            position: point(px(x), px(y)),
        });
        self.mouse(FileDropEvent::Exited);
    }

    fn write_file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self._data.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn store_folder(&self) -> PathBuf {
        self._data.path().join("threads")
    }

    fn attached(&mut self, input: &Entity<MessageInput>) -> Vec<String> {
        self.cx.update(|cx| input.read(cx).attached())
    }

    fn shows(&mut self, color: gpui::Rgba, x: Range<u32>, y: Range<u32>) -> bool {
        const CLOSE: u8 = 3;
        const SCALE: u32 = 2;
        let wanted = [color.r, color.g, color.b].map(|channel| (channel * 255.).round() as u8);
        let image = self.cx.capture_screenshot(self.window.into()).unwrap();
        (y.start * SCALE..y.end * SCALE)
            .flat_map(|y| (x.start * SCALE..x.end * SCALE).map(move |x| (x, y)))
            .any(|(x, y)| {
                let seen = image.get_pixel(x, y).0;
                (0..3).all(|channel| seen[channel].abs_diff(wanted[channel]) <= CLOSE)
            })
    }

    fn save_snapshot(&mut self, name: &str, window_size: (f32, f32)) {
        self.cx.run_until_parked();
        self.save_frame(name, window_size);
    }

    fn save_frame(&mut self, name: &str, window_size: (f32, f32)) {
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

    assert!(app.active().is_none());
    app.save_snapshot("home.png", SIZE);

    let (thread, _) = app.start_chat("Show me the demo");
    let home = app.home();
    app.cx.update(|cx| {
        assert_eq!(home.read(cx).input_text(cx), "", "sent text is cleared");
        assert_eq!(home.read(cx).problem(), None);
    });

    app.wait_until("the approval request opens", |cx| {
        !thread.read(cx).state().transcript().requests().is_empty()
    });
    app.cx.update(|cx| {
        thread.update(cx, |thread, cx| {
            let request_id = thread.state().transcript().requests()[0].id.clone();
            thread.respond(&request_id, Response::Decision(Decision::Accept), cx);
        });
    });
    app.wait_until("the turn ends", |cx| {
        !thread.read(cx).state().transcript().is_turn_active()
    });

    app.cx.update(|cx| {
        let workspace = app.window.read(cx);
        let titles: Vec<&str> = workspace
            .threads()
            .iter()
            .map(|meta| meta.title.as_str())
            .collect();
        assert_eq!(titles, ["Show me the demo"]);

        let thread = thread.read(cx);
        assert_eq!(thread.problem(), None);
        let transcript = thread.state().transcript();
        assert_eq!(transcript.items().len(), 5);
        assert_eq!(tool_statuses(transcript.items()), [ToolStatus::Succeeded]);
    });

    let saved = app.store.list().unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].title, "Show me the demo");
    assert!(saved[0].session.is_some());
    assert_eq!(app.store.load_items(&saved[0].id).unwrap().len(), 5);

    app.save_snapshot("workspace.png", SIZE);
}

#[test]
fn command_n_leaves_a_chat_for_the_home_screen() {
    let mut app = open_workspace(
        ReplayHarness::demo(Duration::from_millis(50)),
        (900., 600.),
        |_| {},
    );
    let workspace = app
        .window
        .update(&mut app.cx, |_, _, cx| cx.weak_entity())
        .unwrap();
    let window = app.window.into();
    app.cx.update(|cx| {
        crate::bind_keys(cx);
        crate::handle_workspace_actions(workspace, window, cx);
    });
    app.start_chat("hi");

    app.press("cmd-n");
    assert!(app.active().is_none(), "the home screen is back");
    app.press("o k");
    let home = app.home();
    app.cx.update(|cx| {
        assert_eq!(
            home.read(cx).input_text(cx),
            "ok",
            "and its field has focus"
        )
    });
}

#[test]
fn typing_on_the_home_screen_and_pressing_enter_starts_a_chat() {
    const SIZE: (f32, f32) = (900., 600.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::from_millis(50)), SIZE, |_| {});
    let home = app.home();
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
        let transcript = thread.read(cx).state().transcript();
        assert_eq!(
            transcript.items()[0].kind,
            ItemKind::UserMessage {
                text: "hi\nyo".into(),
                attachments: Vec::new(),
                sent_from: None,
                steered: false,
                origin: None,
            }
        );
        assert!(transcript.is_turn_active());
        assert_eq!(home.read(cx).input_text(cx), "", "the field clears");
    });

    app.save_snapshot("working.png", SIZE);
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

    app.press("enter");
    app.cx.update(|cx| {
        let user_messages = thread
            .read(cx)
            .state()
            .transcript()
            .items()
            .iter()
            .filter(|item| matches!(item.kind, ItemKind::UserMessage { .. }))
            .count();
        assert_eq!(user_messages, 1);
    });
}

fn sent_attachments(app: &mut Harnessed, thread: &Entity<Thread>) -> Vec<Vec<Attachment>> {
    app.cx.update(|cx| {
        let items = thread.read(cx).state().transcript().items();
        items
            .iter()
            .filter_map(|item| match &item.kind {
                ItemKind::UserMessage { attachments, .. } => Some(attachments.clone()),
                _ => None,
            })
            .collect()
    })
}

#[test]
fn files_dropped_on_the_home_screen_start_a_chat_with_it() {
    const SIZE: (f32, f32) = (900., 600.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::from_millis(50)), SIZE, |_| {});
    let picture = app.write_file("polar bear.png", PICTURE);
    let notes = app.write_file("notes.txt", b"walk north");
    let home = app.home();
    let input = app.cx.update(|cx| home.read(cx).input());
    app.save_snapshot("home.png", SIZE);

    let over_the_greeting = (580., 120.);
    app.drag_files_over(
        &[picture, notes.clone()],
        over_the_greeting.0,
        over_the_greeting.1,
    );
    app.save_snapshot("drop.png", SIZE);
    assert!(app.attached(&input).is_empty(), "nothing is dropped yet");
    app.drop_files(over_the_greeting.0, over_the_greeting.1);
    assert_eq!(app.attached(&input), ["polar bear.png", "notes.txt"]);
    app.press("w h y");
    app.save_snapshot("attached.png", SIZE);

    app.cx
        .update(|cx| crate::ui::apply_theme(crate::theme::Scheme::Light, cx));
    app.drag_files_over(
        std::slice::from_ref(&notes),
        over_the_greeting.0,
        over_the_greeting.1,
    );
    app.save_snapshot("attached-light.png", SIZE);
    app.mouse(FileDropEvent::Exited);
    app.cx
        .update(|cx| crate::ui::apply_theme(crate::theme::Scheme::Dark, cx));

    app.press("backspace backspace backspace enter");
    let (thread, _) = app.active().expect("attachments alone start a chat");
    assert!(app.attached(&input).is_empty(), "the home screen clears");
    let sent = sent_attachments(&mut app, &thread);
    let [
        Attachment::Image { name, file, .. },
        Attachment::File { path },
    ] = &sent[0][..]
    else {
        panic!("expected an image and a file, got {sent:?}");
    };
    assert_eq!((name.as_str(), path), ("polar bear.png", &notes));
    app.cx.update(|cx| {
        let runtime = thread.read(cx).state();
        assert_eq!(runtime.meta().title, "polar bear.png");
        let copy = runtime.image_path(file).unwrap();
        assert_eq!(std::fs::read(copy).unwrap(), PICTURE);
    });
    app.save_snapshot("sent-attachments.png", SIZE);
}

#[test]
fn files_dropped_on_the_sidebar_are_not_attached() {
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), (900., 600.), |_| {});
    let notes = app.write_file("notes.txt", b"walk north");
    let home = app.home();
    let input = app.cx.update(|cx| home.read(cx).input());
    app.save_snapshot("home.png", (900., 600.));
    app.drag_files_over(&[notes], 100., 300.);
    app.drop_files(100., 300.);
    assert!(app.attached(&input).is_empty());
}

#[test]
fn an_attachment_can_be_removed_and_a_missing_file_is_reported() {
    const SIZE: (f32, f32) = (900., 600.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |_| {});
    let notes = app.write_file("notes.txt", b"walk north");
    let home = app.home();
    let input = app.cx.update(|cx| home.read(cx).input());
    app.save_snapshot("home.png", SIZE);

    app.drag_files_over(&[notes.with_file_name("gone.txt"), notes], 580., 300.);
    app.drop_files(580., 300.);
    assert_eq!(app.attached(&input), ["notes.txt"], "the rest are attached");
    app.save_snapshot("attach-problem.png", SIZE);
    app.cx.update(|cx| {
        let problem = input.read(cx).problem().expect("the problem is shown");
        assert!(
            problem.starts_with("Could not attach gone.txt"),
            "{problem}"
        );
    });

    let remove_button = (525., 233.);
    app.click(remove_button.0, remove_button.1);
    assert!(app.attached(&input).is_empty());
    app.cx
        .update(|cx| assert_eq!(input.read(cx).problem(), None));
}

#[test]
fn a_chat_takes_pasted_and_dropped_files_and_keeps_them_until_they_are_sent() {
    const SIZE: (f32, f32) = (900., 600.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |_| {});
    let (thread, view) = app.start_chat("hi");
    let input = app.cx.update(|cx| view.read(cx).input());
    app.wait_until("the turn waits for an answer", |cx| {
        !thread.read(cx).state().transcript().requests().is_empty()
    });
    app.save_snapshot("chat.png", SIZE);

    let copy = |app: &mut Harnessed, entries| {
        app.cx
            .update(|cx| cx.write_to_clipboard(ClipboardItem { entries }));
    };
    let screenshot = Image::from_bytes(ImageFormat::Png, PICTURE.to_vec());
    copy(&mut app, vec![ClipboardEntry::Image(screenshot)]);
    app.press("cmd-v cmd-v");
    assert_eq!(app.attached(&input), ["Pasted image"], "once is enough");

    let log = app.write_file("build.log", b"error");
    let paths = ExternalPaths([log.clone()].into_iter().collect());
    copy(
        &mut app,
        vec![
            ClipboardEntry::ExternalPaths(paths),
            ClipboardEntry::String("build.log".to_owned().into()),
        ],
    );
    app.press("cmd-v");
    assert_eq!(app.attached(&input), ["Pasted image", "build.log"]);
    let folder = app.store_folder();
    app.drag_files_over(std::slice::from_ref(&folder), 580., 150.);
    app.save_snapshot("drop-on-chat.png", SIZE);
    app.drop_files(580., 150.);
    assert_eq!(
        app.attached(&input),
        ["Pasted image", "build.log", "threads"]
    );
    app.cx
        .update(|cx| cx.write_to_clipboard(ClipboardItem::new_string("why?".into())));
    app.press("cmd-v");
    app.cx
        .update(|cx| assert_eq!(view.read(cx).input_text(cx), "why?", "text is still text"));

    std::fs::remove_file(&log).unwrap();
    app.press("enter");
    assert_eq!(app.attached(&input).len(), 3, "a refused message is kept");
    app.cx.update(|cx| {
        let problem = thread.read(cx).problem().expect("the refusal is shown");
        assert!(problem.contains("no longer there"), "{problem}");
    });

    std::fs::write(&log, "error").unwrap();
    app.press("enter");
    assert!(app.attached(&input).is_empty());
    app.cx
        .update(|cx| assert_eq!(view.read(cx).input_text(cx), ""));
    app.save_snapshot("queue-attachments.png", SIZE);
    allow(&mut app, &thread);
    app.wait_until("the turn ends", |cx| {
        !thread.read(cx).state().transcript().is_turn_active()
    });
    assert_eq!(
        sent_attachments(&mut app, &thread)
            .iter()
            .map(Vec::len)
            .collect::<Vec<_>>(),
        [0, 3]
    );
}

#[test]
fn an_image_pasted_into_a_sentence_leaves_a_mark_in_its_place() {
    const SIZE: (f32, f32) = (900., 600.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |_| {});
    let (thread, view) = app.start_chat("hi");
    wait_for_a_request(&mut app, &thread);
    let input = app.cx.update(|cx| view.read(cx).input());
    let paste = |app: &mut Harnessed, color: [u8; 4]| {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(8, 8, image::Rgba(color))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let picture = Image::from_bytes(ImageFormat::Png, png.into_inner());
        let entries = vec![ClipboardEntry::Image(picture)];
        app.cx
            .update(|cx| cx.write_to_clipboard(ClipboardItem { entries }));
        app.press("cmd-v");
    };
    let text = |app: &mut Harnessed| app.cx.update(|cx| view.read(cx).input_text(cx));
    let marked = |app: &mut Harnessed| app.cx.update(|cx| input.read(cx).marked(cx));

    app.press("m a k e");
    paste(&mut app, [200, 80, 60, 255]);
    app.press("l i k e");
    paste(&mut app, [60, 80, 200, 255]);
    assert_eq!(text(&mut app), "make [Image 1] like [Image 2] ");
    assert_eq!(marked(&mut app), ["Image 1", "Image 2"]);
    app.save_snapshot("pasted-images.png", SIZE);

    app.press("cmd-z");
    assert_eq!(text(&mut app), "make [Image 1] like");
    app.press("cmd-shift-z");
    assert_eq!(marked(&mut app), ["Image 1", "Image 2"]);

    app.window
        .update(&mut app.cx, |_, window, cx| {
            input.update(cx, |input, cx| input.remove(0, window, cx));
        })
        .unwrap();
    app.cx.run_until_parked();
    assert_eq!(text(&mut app), "make like [Image 1] ");
    assert_eq!(marked(&mut app), ["Image 1"]);

    app.press("enter");
    app.press("w i t h");
    paste(&mut app, [60, 200, 80, 255]);
    app.window
        .update(&mut app.cx, |_, window, cx| {
            let queued = Message {
                text: "and [Image 1]".into(),
                uploads: vec![Upload::from_image("Pasted image", PICTURE.to_vec()).unwrap()],
                ..Message::default()
            };
            input.update(cx, |input, cx| input.put_back(queued, window, cx));
        })
        .unwrap();
    app.cx.run_until_parked();
    assert_eq!(
        text(&mut app),
        "with [Image 1] \n\nand [Image 2]",
        "a message that comes back keeps its own images"
    );
}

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
        assert!(app.window.read(cx).threads().is_empty());
    });
    assert!(app.store.list().unwrap().is_empty());
}

fn another_chat(title: &str) -> ChatRef {
    ChatRef {
        id: ThreadId::generate(),
        title: title.into(),
    }
}

#[test]
fn gallery_of_every_transcript_state() {
    const SIZE: (f32, f32) = (1100., 2750.);
    let harness = ReplayHarness::from_jsonl(GALLERY_SCRIPT, Duration::ZERO).unwrap();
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
                text: "An earlier turn, folded once it ended".into(),
                attachments: Vec::new(),
                sent_from: None,
                steered: false,
                origin: None,
            },
            ItemKind::Reasoning {
                text: "I should look before answering.".into(),
            },
            ItemKind::ToolCall {
                name: "Bash".into(),
                input: "ls".into(),
                description: None,
                output: Some("Cargo.toml\ncrates".into()),
                status: ToolStatus::Succeeded,
                changes: Vec::new(),
                images: Vec::new(),
            },
            ItemKind::ToolCall {
                name: "Read".into(),
                input: "Cargo.toml".into(),
                description: None,
                output: Some("[workspace]".into()),
                status: ToolStatus::Succeeded,
                changes: Vec::new(),
                images: Vec::new(),
            },
            ItemKind::AssistantMessage {
                text: "The answer stays in view; the work is under the line above.".into(),
            },
            ItemKind::TurnTime { millis: 68_000 },
            ItemKind::HarnessSwitched {
                from: HarnessId::new("claude"),
                to: HarnessId::new(ReplayHarness::ID),
            },
            ItemKind::UserMessage {
                text: "An earlier message with attachments, loaded from disk".into(),
                attachments: vec![
                    Attachment::Image {
                        name: "polar bear.png".into(),
                        media_type: "image/png".into(),
                        file: store.save_image(&id, "image/png", PICTURE).unwrap(),
                    },
                    Attachment::File {
                        path: "/srv/expedition/route.csv".into(),
                    },
                    Attachment::Chat(another_chat("The first route")),
                ],
                sent_from: None,
                steered: false,
                origin: None,
            },
            ItemKind::UserMessage {
                text: "A message that the agent of another chat sent".into(),
                attachments: Vec::new(),
                sent_from: None,
                steered: false,
                origin: Some(Origin::Chat {
                    chat: another_chat("Plan the expedition"),
                }),
            },
            ItemKind::UserMessage {
                text: "### [Coast](polar-code://chat/0)\n\n> The coast is mapped.".into(),
                attachments: Vec::new(),
                sent_from: None,
                steered: false,
                origin: Some(Origin::Reports {
                    chats: vec![another_chat("Coast"), another_chat("Glacier")],
                }),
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
        thread.read(cx).state().transcript().requests().len() == 2
    });

    app.cx.update(|cx| {
        let thread = thread.read(cx);
        assert_eq!(thread.problem(), None);
        let transcript = thread.state().transcript();
        assert!(transcript.is_turn_active());
        assert_eq!(
            tool_statuses(transcript.items()),
            [
                ToolStatus::Succeeded,
                ToolStatus::Succeeded,
                ToolStatus::Succeeded,
                ToolStatus::Succeeded,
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
                ItemKind::TurnTime { .. } => "time",
                ItemKind::HarnessSwitched { .. } => "switch",
            })
            .collect();
        for kind in ["user", "assistant", "reasoning", "tool", "error", "switch"] {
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

    let (_, view) = app.active().expect("the thread is still on screen");
    app.cx
        .update(|cx| view.update(cx, |view, cx| view.open_everything(cx)));
    app.cx.run_until_parked();
    app.save_snapshot("gallery-open.png", SIZE);
}

fn solid_png(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(width, height, image::Rgba(color))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    png.into_inner()
}

#[test]
fn a_tool_image_of_any_shape_stays_whole_and_clear_of_the_next_row() {
    const SIZE: (f32, f32) = (1100., 1000.);
    const TALL: [u8; 4] = [255, 0, 0, 255];
    const WIDE: [u8; 4] = [0, 255, 0, 255];
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |store| {
        let id = ThreadId::generate();
        let harness = HarnessId::new(ReplayHarness::ID);
        let meta = ThreadMeta::new(id.clone(), "Images", harness, "/tmp/images".into());
        store.save_meta(&meta).unwrap();
        let read = |input: &str, png: &[u8]| ItemKind::ToolCall {
            name: "Read".into(),
            input: input.into(),
            description: None,
            output: None,
            status: ToolStatus::Succeeded,
            changes: Vec::new(),
            images: vec![polar_core::Image::Saved {
                media_type: "image/png".into(),
                file: store.save_image(&id, "image/png", png).unwrap(),
            }],
        };
        let saved = [
            ItemKind::UserMessage {
                text: "Look at both".into(),
                attachments: Vec::new(),
                sent_from: None,
                steered: false,
                origin: None,
            },
            read("tall.png", &solid_png(1100, 2550, TALL)),
            read("wide.png", &solid_png(1200, 300, WIDE)),
            ItemKind::AssistantMessage {
                text: "Both are above.".into(),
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
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            let id = workspace.threads()[0].id.clone();
            workspace.select(id, window, cx);
        })
        .unwrap();
    let (_, view) = app.active().expect("the saved thread is on screen");
    app.cx
        .update(|cx| view.update(cx, |view, cx| view.open_everything(cx)));
    app.save_snapshot("tool-images.png", SIZE);

    let shot = app.cx.capture_screenshot(app.window.into()).unwrap();
    let scale = shot.width() as f32 / SIZE.0;
    let bounds = |color: [u8; 4]| {
        let painted = || shot.enumerate_pixels().filter(|pixel| pixel.2.0 == color);
        let left = painted().map(|pixel| pixel.0).min().unwrap() as f32;
        let right = painted().map(|pixel| pixel.0).max().unwrap() as f32;
        let top = painted().map(|pixel| pixel.1).min().unwrap() as f32;
        let bottom = painted().map(|pixel| pixel.1).max().unwrap() as f32;
        (
            ((right - left + 1.) / scale).round(),
            ((bottom - top + 1.) / scale).round(),
            top / scale,
            bottom / scale,
        )
    };
    let (tall_width, tall_height, _, tall_bottom) = bounds(TALL);
    let (wide_width, wide_height, wide_top, _) = bounds(WIDE);
    assert_eq!((tall_width, tall_height), (138., 320.));
    assert_eq!((wide_width, wide_height), (480., 120.));
    assert!(tall_bottom < wide_top, "the images overlap");
}

#[test]
fn every_image_in_a_chat_lights_up_and_opens_over_the_window() {
    const SIZE: (f32, f32) = (1280., 1000.);
    const SENT: [u8; 4] = [255, 0, 0, 255];
    const RETURNED: [u8; 4] = [0, 255, 0, 255];
    const WRITTEN: [u8; 4] = [0, 0, 255, 255];
    let folder = tempfile::tempdir().unwrap();
    let written = folder.path().join("chart.png");
    std::fs::write(&written, solid_png(3000, 600, WRITTEN)).unwrap();
    let (mut sent_file, mut returned_file) = (String::new(), String::new());
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |store| {
        let id = ThreadId::generate();
        let harness = HarnessId::new(ReplayHarness::ID);
        let meta = ThreadMeta::new(id.clone(), "Images", harness, folder.path().into());
        store.save_meta(&meta).unwrap();
        let save = |color| {
            store
                .save_image(&id, "image/png", &solid_png(400, 200, color))
                .unwrap()
        };
        sent_file = save(SENT);
        returned_file = save(RETURNED);
        let saved = [
            ItemKind::UserMessage {
                text: "What is this?".into(),
                attachments: vec![Attachment::Image {
                    name: "red.png".into(),
                    media_type: "image/png".into(),
                    file: sent_file.clone(),
                }],
                sent_from: None,
                steered: false,
                origin: None,
            },
            ItemKind::ToolCall {
                name: "Read".into(),
                input: "green.png".into(),
                description: None,
                output: None,
                status: ToolStatus::Succeeded,
                changes: Vec::new(),
                images: vec![polar_core::Image::Saved {
                    media_type: "image/png".into(),
                    file: returned_file.clone(),
                }],
            },
            ItemKind::AssistantMessage {
                text: "Here is the chart:\n\n![The chart](chart.png)\n\nIt is blue.".into(),
            },
        ];
        for (index, kind) in saved.into_iter().enumerate() {
            let id_of_item = format!("saved-{index}");
            let item = Item {
                id: id_of_item,
                kind,
            };
            store.append_item(&id, &item).unwrap();
        }
    });
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            let id = workspace.threads()[0].id.clone();
            workspace.select(id, window, cx);
        })
        .unwrap();
    let (_, view) = app.active().expect("the saved chat is on screen");
    app.cx
        .update(|cx| view.update(cx, |view, cx| view.open_everything(cx)));
    app.save_snapshot("chat-images.png", SIZE);
    let shot = app.cx.capture_screenshot(app.window.into()).unwrap();
    let scale = shot.width() as f32 / SIZE.0;
    let columns = || {
        let painted = shot.enumerate_pixels();
        painted
            .filter(|pixel| pixel.2.0 == WRITTEN)
            .map(|pixel| pixel.0)
    };
    let width = columns().max().unwrap() - columns().min().unwrap() + 1;
    assert_eq!(
        (width as f32 / scale).round(),
        728.,
        "a wide image in a reply is as wide as the column"
    );
    with_app_keys(&mut app);
    let window = app.window;
    let shown = |app: &mut Harnessed| match app.cx.update(|cx| window.read(cx).dialog()) {
        Some(Dialog::Image(image)) => Some(polar_core::paths::file_name(&image.path)),
        _ => None,
    };
    for (color, file, height) in [
        (SENT, sent_file.as_str(), 592.),
        (RETURNED, returned_file.as_str(), 592.),
        (WRITTEN, "chart.png", 237.),
    ] {
        let shot = app.cx.capture_screenshot(app.window.into()).unwrap();
        let scale = shot.width() as f32 / SIZE.0;
        let (x, y, _) = shot
            .enumerate_pixels()
            .find(|(_, _, pixel)| pixel.0 == color)
            .expect("the image is drawn");
        let (left, top) = (x as f32 / scale + 10., y as f32 / scale + 10.);
        app.mouse(MouseMoveEvent {
            position: point(px(left), px(top)),
            ..Default::default()
        });
        app.save_snapshot("chat-image-hovered.png", SIZE);
        let lit = app.cx.capture_screenshot(app.window.into()).unwrap();
        let under = lit.get_pixel(x + 40, y + 40).0;
        assert_ne!(under, color, "{file} is highlighted under the pointer");

        app.click(left, top);
        assert_eq!(shown(&mut app).as_deref(), Some(file));
        app.save_snapshot("chat-image-open.png", SIZE);
        let full = app.cx.capture_screenshot(app.window.into()).unwrap();
        let rows = || full.enumerate_pixels().filter(|pixel| pixel.2.0 == color);
        let columns = rows().map(|pixel| pixel.0);
        let width = columns.clone().max().unwrap() - columns.min().unwrap() + 1;
        assert!((width as f32 / scale - (SIZE.0 - 96.)).abs() <= 1.);
        let lines = rows().map(|pixel| pixel.1);
        let drawn = lines.clone().max().unwrap() - lines.min().unwrap() + 1;
        assert!((drawn as f32 / scale - height).abs() <= 1.);

        app.click(SIZE.0 / 2., SIZE.1 / 2.);
        assert!(shown(&mut app).is_some(), "a press on the image keeps it");
        match color {
            SENT => app.press("escape"),
            RETURNED => app.click(SIZE.0 - 24., 24.),
            _ => app.click(20., SIZE.1 / 2.),
        }
        assert_eq!(shown(&mut app), None);
    }
}

const RUNNING_STEPS_SCRIPT: &str = r#"
{"type":"turn_started"}
{"type":"item_completed","item":{"id":"say","kind":"assistant_message","text":"The new chat button points to polar-code, so I'll start there."}}
{"type":"item_completed","item":{"id":"a","kind":"tool_call","name":"Bash","input":"cat AGENTS.md","output":"rules","status":"succeeded"}}
{"type":"item_completed","item":{"id":"b","kind":"tool_call","name":"Bash","input":"grep -rn new_chat crates","output":"","status":"succeeded"}}
{"type":"item_completed","item":{"id":"say-2","kind":"assistant_message","text":"Found it. Now I'll run the app."}}
{"type":"item_completed","item":{"id":"c","kind":"tool_call","name":"Read","input":"Cargo.toml","output":"[workspace]","status":"succeeded"}}
{"type":"item_completed","item":{"id":"think","kind":"reasoning","text":"I'm going to launch the app with cargo run in the background, after first checking whether another instance is already running against the same data."}}
{"type":"item_started","item":{"id":"d","kind":"tool_call","name":"Bash","input":"pgrep -fl polar-code","output":null,"status":"running"}}
"#;

#[test]
fn a_running_turn_keeps_each_stretch_of_steps_on_one_line() {
    const SIZE: (f32, f32) = (1100., 620.);
    let harness = ReplayHarness::from_jsonl(RUNNING_STEPS_SCRIPT, Duration::ZERO).unwrap();
    let mut app = open_workspace(harness, SIZE, |_| {});
    let (thread, view) = app.start_chat("Launch it");
    app.wait_until("the last command is running", |cx| {
        let thread = thread.read(cx);
        tool_statuses(thread.state().transcript().items()).contains(&ToolStatus::Running)
    });
    app.save_snapshot("steps-running.png", SIZE);

    let drawn_steps = |app: &mut Harnessed| {
        app.cx
            .update(|cx| view.update(cx, |view, cx| view.drawn_steps(cx)))
    };
    assert_eq!(drawn_steps(&mut app), Vec::<usize>::new());

    app.click(400., 191.);
    assert_eq!(drawn_steps(&mut app), [2, 3]);
    app.save_snapshot("steps-running-open.png", SIZE);

    app.click(400., 191.);
    assert_eq!(drawn_steps(&mut app), Vec::<usize>::new());
}

#[test]
fn the_end_of_a_running_turn_says_what_is_happening_now() {
    use polar_core::Now;

    const SIZE: (f32, f32) = (1100., 420.);
    const STARTED: &str = r#"{"type":"turn_started"}"#;
    const SAID: &str = r#"{"type":"item_completed","item":{"id":"say","kind":"assistant_message","text":"I'll look at the README first."}}"#;
    const WRITING: &str =
        r#"{"type":"text_delta","item_id":"answer","delta":"Polar Code is a native desktop"}"#;
    const STEP: &str = r#"{"type":"item_started","item":{"id":"a","kind":"tool_call","name":"Bash","input":"cat README.md","description":"Read the README, the decision headings and the basic numbers of the repository, then compare them with what the instructions for agents say about each of the crates","output":null,"status":"running"}}"#;
    let scripts = [
        ("now-between.png", vec![STARTED, SAID], Now::Between, 2),
        ("now-writing.png", vec![STARTED, WRITING], Now::Writing, 2),
        ("now-step.png", vec![STARTED, SAID, STEP], Now::Step, 3),
    ];
    for (picture, lines, expected, count) in scripts {
        let harness = ReplayHarness::from_jsonl(&lines.join("\n"), Duration::ZERO).unwrap();
        let mut app = open_workspace(harness, SIZE, |_| {});
        let (thread, view) = app.start_chat("Tell me about this repository");
        app.wait_until("the script has played", |cx| {
            thread.read(cx).state().transcript().items().len() == count
        });
        app.save_snapshot(picture, SIZE);
        assert_eq!(app.cx.update(|cx| view.read(cx).now()), Some(expected));
    }
}

#[derive(Clone, Default)]
struct Quizmaster {
    answers: Arc<Mutex<Vec<Response>>>,
}

struct Quiz {
    events: async_channel::Sender<HarnessEvent>,
    answers: Arc<Mutex<Vec<Response>>>,
}

impl Harness for Quizmaster {
    fn id(&self) -> HarnessId {
        HarnessId::new("quizmaster")
    }

    fn name(&self) -> &str {
        "Quizmaster"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }

    fn start(&self, _: SessionOptions) -> anyhow::Result<SessionHandle> {
        let (events, receiver) = async_channel::unbounded();
        let answers = self.answers.clone();
        Ok(SessionHandle {
            session: Box::new(Quiz { events, answers }),
            events: receiver,
        })
    }
}

impl Session for Quiz {
    fn send(&mut self, _: &Message) -> anyhow::Result<()> {
        let question = RequestKind::Question {
            prompt: "Which routes should the expedition map?".into(),
            choices: vec![
                Choice::new("Coast", "Follow the ice edge."),
                Choice::new("Glacier", "Straight up the middle."),
                Choice::new("Fjord", ""),
            ],
            several: true,
            typed: true,
        };
        self.events.try_send(HarnessEvent::TurnStarted)?;
        self.events.try_send(HarnessEvent::RequestOpened {
            request: Request {
                id: "routes".into(),
                item_id: None,
                kind: question,
            },
        })?;
        Ok(())
    }

    fn respond(&mut self, request_id: &str, response: Response) -> anyhow::Result<()> {
        self.answers.lock().unwrap().push(response);
        self.events.try_send(HarnessEvent::RequestResolved {
            request_id: request_id.into(),
        })?;
        Ok(())
    }

    fn interrupt(&mut self) -> anyhow::Result<()> {
        Ok(())
    }

    fn set_permission_mode(&mut self, _: PermissionMode) -> anyhow::Result<()> {
        Ok(())
    }

    fn switch_model(&mut self, _: &RunSettings) -> anyhow::Result<()> {
        Ok(())
    }
}

fn asks_about_long_commands(requests: usize) -> ReplayHarness {
    let said: Vec<String> = (1..=60).map(|line| format!("Finding {line}.")).collect();
    let command: Vec<String> = (1..=60).map(|line| format!("echo step {line}")).collect();
    let message = serde_json::json!({
        "id": "said", "kind": "assistant_message", "text": said.join("\n\n"),
    });
    let mut script = vec![
        serde_json::json!({"type": "turn_started"}),
        serde_json::json!({"type": "item_started", "item": message}),
        serde_json::json!({"type": "item_completed", "item": message}),
    ];
    script.extend((0..requests).map(|index| {
        serde_json::json!({"type": "request_opened", "request": {
            "id": format!("long-{index}"),
            "kind": "approval",
            "title": "Bash",
            "detail": command.join("\n"),
            "options": ["accept", "decline"],
        }})
    }));
    script.extend((0..requests).map(|index| {
        serde_json::json!({"type": "request_resolved", "request_id": format!("long-{index}")})
    }));
    let lines: Vec<String> = script.iter().map(ToString::to_string).collect();
    ReplayHarness::from_jsonl(&lines.join("\n"), Duration::ZERO).unwrap()
}

#[test]
fn a_long_request_leaves_the_chat_in_view_and_its_buttons_in_reach() {
    const ALLOW_ABOVE_BOTTOM: f32 = 139.;
    for (name, size, least_transcript) in [
        ("request-long.png", (1100., 716.), 180.),
        ("request-long-small.png", (1100., 480.), 60.),
    ] {
        let mut app = open_workspace(asks_about_long_commands(1), size, |_| {});
        let (thread, view) = app.start_chat("Check the coverage");
        wait_for_a_request(&mut app, &thread);
        app.save_snapshot(name, size);

        let height = app.cx.update(|cx| view.read(cx).transcript_height());
        assert!(height >= px(least_transcript), "{name}: {height:?}");

        let scroll_at = |app: &mut Harnessed, y: f32, by: f32| {
            app.mouse(ScrollEvent {
                position: point(px(600.), px(y)),
                delta: ScrollDelta::Pixels(point(px(0.), px(by))),
                ..Default::default()
            });
        };
        let place = |app: &mut Harnessed| app.cx.update(|cx| view.read(cx).scroll_place());
        let before = place(&mut app);
        scroll_at(&mut app, size.1 - 200., -300.);
        assert_eq!(place(&mut app), before, "{name}: only the command scrolls");
        scroll_at(&mut app, 80., 200.);
        assert_ne!(place(&mut app), before, "{name}: the chat still scrolls");
        app.save_snapshot(&format!("scrolled-{name}"), size);

        app.click(334., size.1 - ALLOW_ABOVE_BOTTOM);
        app.wait_until("the request is allowed", |cx| {
            thread.read(cx).state().transcript().requests().is_empty()
        });
    }
}

#[test]
fn the_composer_is_one_line_until_the_text_needs_more() {
    const SIZE: (f32, f32) = (1400., 720.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |_| {});
    let (thread, view) = app.start_chat("Show me the demo");
    allow(&mut app, &thread);
    app.wait_until("the turn ends", |cx| {
        !thread.read(cx).state().transcript().is_turn_active()
    });
    let window = app.window;
    let height_with = |app: &mut Harnessed, text: &str, name: &str| {
        window
            .update(&mut app.cx, |_, window, cx| {
                view.update(cx, |view, cx| view.type_text(text, window, cx))
            })
            .unwrap();
        app.save_snapshot(name, SIZE);
        app.cx.update(|cx| view.read(cx).transcript_height())
    };
    let one_line = height_with(&mut app, "", "composer-empty.png");
    let short = height_with(&mut app, "And the tests?", "composer-short.png");
    assert_eq!(short, one_line);

    let nearly = ["word"; 18].join(" ");
    let expanded = height_with(&mut app, &nearly, "composer-just-over.png");
    assert!(expanded < one_line);
    let two_rows = height_with(&mut app, &["word"; 30].join(" "), "composer-two-rows.png");
    assert_eq!(expanded - two_rows, px(crate::theme::PROSE_LINE_HEIGHT));
    let broken = height_with(&mut app, "a\nb", "composer-line-break.png");
    assert_eq!(broken, two_rows);
    assert_eq!(
        height_with(&mut app, "Short", "composer-back.png"),
        one_line
    );
}

#[test]
fn several_long_requests_share_the_space_of_one() {
    const SIZE: (f32, f32) = (1100., 716.);
    let mut app = open_workspace(asks_about_long_commands(3), SIZE, |_| {});
    let (thread, view) = app.start_chat("Check the coverage");
    app.wait_until("every request is open", |cx| {
        thread.read(cx).state().transcript().requests().len() == 3
    });
    app.save_snapshot("requests-long.png", SIZE);
    let height = app.cx.update(|cx| view.read(cx).transcript_height());
    assert!(height >= px(180.), "{height:?}");
}

#[test]
fn a_question_that_takes_several_choices_is_answered_with_all_that_are_picked() {
    const SIZE: (f32, f32) = (1100., 620.);
    let quizmaster = Quizmaster::default();
    let mut app = open_workspace(quizmaster.clone(), SIZE, |_| {});
    let (thread, _) = app.start_chat("Plan it");
    let open_requests = |app: &mut Harnessed| {
        app.cx
            .update(|cx| thread.read(cx).state().transcript().requests().len())
    };
    assert_eq!(open_requests(&mut app), 1);

    app.save_snapshot("question.png", SIZE);

    const COAST: (f32, f32) = (600., 350.);
    const GLACIER: (f32, f32) = (600., 409.);
    const FJORD: (f32, f32) = (600., 458.);
    const ANSWER: (f32, f32) = (340., 496.);
    app.click(ANSWER.0, ANSWER.1);
    for (x, y) in [FJORD, GLACIER, COAST, GLACIER] {
        app.click(x, y);
    }
    app.mouse(MouseMoveEvent {
        position: point(px(GLACIER.0), px(GLACIER.1)),
        pressed_button: None,
        modifiers: Modifiers::default(),
    });
    app.save_snapshot("question-picked.png", SIZE);
    let (text, muted) = (crate::theme::text(), crate::theme::muted());
    let mut description_shows = |ink, y: Range<u32>| app.shows(ink, 345..485, y);
    assert!(description_shows(muted, 353..371), "a resting description");
    assert!(!description_shows(text, 353..371), "a resting description");
    assert!(description_shows(text, 412..430), "one under the pointer");
    assert_eq!(open_requests(&mut app), 1);

    app.click(ANSWER.0, ANSWER.1);
    assert_eq!(open_requests(&mut app), 0);
    assert_eq!(
        *quizmaster.answers.lock().unwrap(),
        [Response::Answer(vec!["Coast".into(), "Fjord".into()])]
    );
}

struct Lookalike;

impl Harness for Lookalike {
    fn id(&self) -> HarnessId {
        HarnessId::new("claude")
    }

    fn name(&self) -> &str {
        "Claude Code"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            permission_modes: &[
                PermissionMode::Ask,
                PermissionMode::AcceptEdits,
                PermissionMode::Plan,
                PermissionMode::FullAccess,
            ],
            ..Capabilities::default()
        }
    }

    fn title_model(&self) -> Option<polar_core::ModelChoice> {
        Some(polar_core::ModelChoice {
            model: "haiku".into(),
            effort: Some(Effort::Medium),
        })
    }

    fn models(&self) -> anyhow::Result<Vec<Model>> {
        let toggle = |id: &str, name: &str| Toggle {
            id: id.into(),
            name: name.into(),
            description: String::new(),
        };
        let model = |id: &str, name: &str, default_effort: Effort, fast: bool| Model {
            id: id.into(),
            name: name.into(),
            description: String::new(),
            is_default: id == "opus",
            efforts: vec![
                Effort::Low,
                Effort::Medium,
                Effort::High,
                Effort::ExtraHigh,
                Effort::Max,
            ],
            default_effort: Some(default_effort),
            toggles: std::iter::once(toggle("ultracode", "Ultracode"))
                .chain(fast.then(|| toggle("fast", "Fast")))
                .collect(),
        };
        Ok(vec![
            model("opus", "Opus 5.5", Effort::High, true),
            model("fable", "Fable 5.2", Effort::Medium, true),
            model("sonnet", "Sonnet 5.5", Effort::Medium, false),
            model("haiku", "Haiku 5.5", Effort::Medium, false),
        ])
    }

    fn start(&self, _: SessionOptions) -> anyhow::Result<SessionHandle> {
        anyhow::bail!("This stand-in starts nothing.")
    }
}

fn two_harnesses() -> Vec<Arc<dyn Harness>> {
    vec![
        Arc::new(Lookalike),
        Arc::new(ReplayHarness::demo(Duration::ZERO)),
    ]
}

#[test]
fn the_home_screen_stands_over_its_scene_at_every_window_size() {
    for (name, size) in [
        ("home-smallest", (660., 480.)),
        ("home-usual", (1100., 720.)),
        ("home-wide", (1900., 1100.)),
    ] {
        let mut app = open_workspace_with(two_harnesses(), size, |_| {});
        app.save_snapshot(&format!("{name}.png"), size);
        app.cx
            .update(|cx| crate::ui::apply_theme(crate::theme::Scheme::Light, cx));
        app.cx.capture_screenshot(app.window.into()).unwrap();
        app.save_snapshot(&format!("{name}-light.png"), size);
    }
}

#[test]
fn the_home_screen_offers_its_choices_in_menus() {
    const SIZE: (f32, f32) = (1100., 720.);
    let mut app = open_workspace_with(two_harnesses(), SIZE, |_| {});
    let home = app.home();
    app.cx.update(|cx| {
        home.update(cx, |home, cx| {
            assert_eq!(home.harness_id(), Some(HarnessId::new("claude")));
            home.open(Some(HomeMenu::Permission), cx);
        });
    });
    app.save_snapshot("home-menu.png", SIZE);
}

#[test]
fn a_chat_starts_in_the_picked_repo_and_so_does_the_next_one() {
    const SIZE: (f32, f32) = (1100., 720.);
    let mut app = open_workspace_with(two_harnesses(), SIZE, |_| {});
    let base = app._data.path().join("workspace");
    let own = app._data.path().join("own");
    let home = app.home();
    app.wait_until("the models are listed", |cx| {
        home.read(cx).model_id().is_some()
    });
    app.cx.update(|cx| {
        home.update(cx, |home, cx| {
            assert_eq!(home.repo(), None);
            assert_eq!(home.repos(), ["jobradar"]);
            let offered = home.offered_rows();
            let offered: Vec<(&str, Option<&str>)> = offered
                .iter()
                .map(|(name, means)| (name.as_str(), means.as_deref()))
                .collect();
            assert_eq!(
                offered,
                [
                    ("No repo", Some("A folder of its own")),
                    ("workspace", Some("The folder that holds them all")),
                    ("jobradar", None),
                    ("Choose folder\u{2026}", None),
                ]
            );
            assert!(
                home.place_shown().starts_with("New folder in "),
                "{}",
                home.place_shown()
            );
            home.choose(&HarnessId::new(ReplayHarness::ID), None, None, cx);
        });
    });
    assert!(!own.exists(), "nothing is made before a chat needs it");

    let (without, _) = app.start_chat("Look around");
    let alone = own.join("look-around");
    app.cx.update(|cx| {
        let meta = without.read(cx).state().meta().clone();
        assert_eq!((&meta.working_dir, &meta.repo), (&alone, &None));
        assert!(meta.own_folder && alone.is_dir());
    });

    for index in 0..24 {
        std::fs::create_dir(base.join(format!("project-{index:02}"))).unwrap();
    }
    let new_chat = |app: &mut Harnessed| {
        app.window
            .update(&mut app.cx, |workspace, window, cx| {
                workspace.new_chat(window, cx)
            })
            .unwrap();
        app.cx.run_until_parked();
    };
    new_chat(&mut app);
    app.cx.update(|cx| {
        home.update(cx, |home, cx| {
            assert_eq!(home.repos().len(), 25, "new folders are found");
            cx.notify();
        });
    });
    const PICKER: (f32, f32) = (690., 433.);
    const FIRST_REPO: (f32, f32) = (506., 318.);
    const LAST_REPO: (f32, f32) = (506., 352.);
    app.click(PICKER.0, PICKER.1);
    app.save_snapshot("home-repos.png", SIZE);
    let scroll = |app: &mut Harnessed, by: f32| {
        app.mouse(gpui::ScrollEvent {
            position: point(px(LAST_REPO.0), px(LAST_REPO.1)),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(by))),
            ..Default::default()
        });
    };
    scroll(&mut app, -5000.);
    app.save_snapshot("home-repos-scrolled.png", SIZE);
    app.click(LAST_REPO.0, LAST_REPO.1);
    app.cx
        .update(|cx| assert_eq!(home.read(cx).repo(), Some("project-23")));
    app.click(PICKER.0, PICKER.1);
    app.save_snapshot("home-repos-at-current.png", SIZE);
    scroll(&mut app, 5000.);
    app.click(FIRST_REPO.0, FIRST_REPO.1);
    app.cx
        .update(|cx| assert_eq!(home.read(cx).repo(), Some("jobradar")));
    app.save_snapshot("home-repo-picked.png", SIZE);

    app.click(PICKER.0, PICKER.1);
    app.press("1 7");
    app.save_snapshot("home-repos-search.png", SIZE);
    app.press("enter");
    app.cx
        .update(|cx| assert_eq!(home.read(cx).repo(), Some("project-17")));
    app.click(PICKER.0, PICKER.1);
    app.press("z z z enter");
    app.save_snapshot("home-repos-none.png", SIZE);
    app.press("escape h i");
    app.cx.update(|cx| {
        assert_eq!(home.read(cx).repo(), Some("project-17"));
        assert_eq!(home.read(cx).input_text(cx), "hi");
    });
    app.press("backspace backspace");
    app.click(PICKER.0, PICKER.1);
    app.press("j o b r a d a r enter");
    app.cx
        .update(|cx| assert_eq!(home.read(cx).repo(), Some("jobradar")));

    let (within, _) = app.start_chat("Fix the login bug");
    app.cx.update(|cx| {
        let meta = within.read(cx).state().meta().clone();
        assert_eq!(meta.working_dir, base.join("jobradar"));
        assert_eq!(meta.repo.as_deref(), Some("jobradar"));
    });
    app.save_snapshot("chat-in-a-repo.png", SIZE);
    new_chat(&mut app);
    app.cx
        .update(|cx| assert_eq!(home.read(cx).repo(), Some("jobradar")));

    std::fs::remove_dir(base.join("jobradar")).unwrap();
    new_chat(&mut app);
    app.cx.update(|cx| {
        assert_eq!(home.read(cx).repo(), None, "a repo that is gone is dropped");
        assert_eq!(home.read(cx).problem(), None);
    });

    let elsewhere = app._data.path().join("clients").join("blog");
    std::fs::create_dir_all(&elsewhere).unwrap();
    app.cx.update(|cx| {
        home.update(cx, |home, cx| home.pick_folder(Some(&elsewhere), cx));
    });
    let (outside, _) = app.start_chat("Write the post");
    app.cx.update(|cx| {
        let meta = outside.read(cx).state().meta().clone();
        assert_eq!(meta.working_dir, elsewhere);
        assert_eq!(meta.repo.as_deref(), Some("blog"));
        assert!(!meta.own_folder);
    });
    new_chat(&mut app);
    app.cx.update(|cx| {
        let home = home.read(cx);
        assert_eq!(home.folder(), Some(elsewhere.as_path()));
        let offered = home.offered_rows();
        assert!(
            offered.iter().any(|(name, _)| name == "blog"),
            "{offered:?}"
        );
    });

    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            let id = without.read(cx).state().meta().id.clone();
            workspace.ask_to_delete(id, window, cx);
            workspace.confirm_question(window, cx);
        })
        .unwrap();
    app.cx.run_until_parked();
    assert!(!alone.exists(), "an empty folder goes with its chat");
}

#[test]
fn a_repo_deleted_before_sending_is_reported_and_the_message_is_kept() {
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), (1100., 720.), |_| {});
    let repo = app._data.path().join("workspace").join("jobradar");
    let home = app.home();
    app.cx
        .update(|cx| home.update(cx, |home, cx| home.pick_repo(Some("jobradar"), cx)));
    std::fs::remove_dir(&repo).unwrap();
    app.window
        .update(&mut app.cx, |_, window, cx| {
            home.update(cx, |home, cx| home.type_and_submit("hi", window, cx));
        })
        .unwrap();
    app.cx.run_until_parked();
    assert!(app.active().is_none());
    assert!(!repo.exists());
    app.cx.update(|cx| {
        let home = home.read(cx);
        assert_eq!(home.input_text(cx), "hi");
        assert!(home.problem().unwrap().contains("jobradar"));
    });
    app.save_snapshot("home-repo-gone.png", (1100., 720.));
}

fn git(folder: &std::path::Path, args: &[&str]) -> String {
    let mut git = std::process::Command::new("git");
    git.current_dir(folder)
        .args([
            "-c",
            "user.name=A",
            "-c",
            "user.email=a@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args);
    let output = git.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn make_repository(data: &std::path::Path) -> PathBuf {
    let repo = data.join("workspace").join("jobradar");
    std::fs::write(repo.join("main.rs"), "fn main() {}\n").unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "First"]);
    repo
}

fn pick_new_worktree(app: &mut Harnessed) {
    let home = app.home();
    app.cx
        .update(|cx| home.update(cx, |home, cx| home.pick_repo(Some("jobradar"), cx)));
    app.wait_until("the repository is found", |cx| {
        home.read(cx).offers_worktree()
    });
    app.cx.update(|cx| {
        home.update(cx, |home, cx| {
            assert!(!home.wants_worktree(), "a worktree is asked for, not given");
            home.want_worktree(cx);
        });
    });
    app.wait_until("the switch is on", |cx| {
        home.read(cx).wants_worktree() && !home.read(cx).is_looking()
    });
}

fn send_from_home(app: &mut Harnessed, text: &str) {
    let home = app.home();
    app.window
        .update(&mut app.cx, |_, window, cx| {
            home.update(cx, |home, cx| home.type_and_submit(text, window, cx));
        })
        .unwrap();
}

fn start_in_a_worktree(app: &mut Harnessed, text: &str) -> ThreadMeta {
    pick_new_worktree(app);
    start_in_the_picked_worktree(app, text)
}

fn new_chat(app: &mut Harnessed) {
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.new_chat(window, cx)
        })
        .unwrap();
    app.cx.run_until_parked();
}

#[test]
fn a_chat_starts_in_a_worktree_of_its_own_only_when_asked() {
    const SIZE: (f32, f32) = (1100., 720.);
    let mut app = open_workspace_with(two_harnesses(), SIZE, |_| {});
    let home = app.home();
    app.wait_until("the models are listed", |cx| {
        home.read(cx).model_id().is_some()
    });
    app.cx.update(|cx| {
        home.update(cx, |home, cx| {
            home.choose(&HarnessId::new(ReplayHarness::ID), None, None, cx);
            home.pick_repo(Some("jobradar"), cx);
        });
    });
    app.wait_until("the folder is looked at", |cx| !home.read(cx).is_looking());
    app.cx
        .update(|cx| assert!(!home.read(cx).offers_worktree(), "it has no git"));

    let repo = make_repository(app._data.path());
    std::fs::write(repo.join("notes"), "not committed").unwrap();
    new_chat(&mut app);
    app.wait_until("the repository is found", |cx| {
        home.read(cx).offers_worktree()
    });
    app.cx.update(|cx| {
        home.update(cx, |home, cx| {
            home.choose(
                &HarnessId::new("claude"),
                Some("opus"),
                Some(Effort::ExtraHigh),
                cx,
            )
        });
    });
    app.save_snapshot("home-worktree-offered.png", SIZE);
    app.cx.update(|cx| {
        home.update(cx, |home, cx| {
            home.choose(&HarnessId::new(ReplayHarness::ID), None, None, cx)
        });
    });
    pick_new_worktree(&mut app);
    app.save_snapshot("home-worktree.png", SIZE);

    let meta = start_in_the_picked_worktree(&mut app, "Fix the login bug");
    let worktree = meta.worktree.clone().unwrap();
    assert_eq!(meta.repo.as_deref(), Some("jobradar"));
    assert_eq!(meta.working_dir, worktree.path);
    assert_eq!(worktree.branch, "polar/fix-the-login-bug");
    assert_eq!(
        git(&worktree.path, &["branch", "--show-current"]),
        worktree.branch
    );
    assert!(worktree.path.join("main.rs").is_file());
    assert!(!worktree.path.join("notes").exists());
    assert_eq!(git(&repo, &["branch", "--show-current"]), "main");
    app.save_snapshot("chat-in-a-worktree.png", SIZE);

    new_chat(&mut app);
    app.wait_until("the repository is found", |cx| !home.read(cx).is_looking());
    app.cx.update(|cx| {
        let home = home.read(cx);
        assert_eq!(home.repo(), Some("jobradar"));
        assert_eq!(home.repos(), ["jobradar"], "worktrees are not listed");
        assert!(home.offers_worktree() && !home.wants_worktree());
    });
}

fn start_in_the_picked_worktree(app: &mut Harnessed, text: &str) -> ThreadMeta {
    send_from_home(app, text);
    let window = app.window;
    app.wait_until("the chat works in its worktree", |cx| {
        let thread = window.read(cx).active_thread();
        thread.is_some_and(|thread| thread.read(cx).state().meta().worktree.is_some())
    });
    let (thread, _) = app.active().unwrap();
    app.cx.update(|cx| thread.read(cx).state().meta().clone())
}

#[test]
fn a_message_sent_while_the_repo_is_looked_at_still_gets_its_worktree() {
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), (1100., 720.), |_| {});
    make_repository(app._data.path());
    pick_new_worktree(&mut app);
    let home = app.home();
    app.cx.update(|cx| {
        home.update(cx, |home, cx| {
            home.pick_repo(None, cx);
            home.pick_repo(Some("jobradar"), cx);
            assert!(home.is_looking() && !home.wants_worktree());
        });
    });
    let meta = start_in_the_picked_worktree(&mut app, "Fix it");
    assert!(meta.worktree.is_some());
}

fn composer_text(app: &mut Harnessed) -> String {
    let (_, view) = app.active().unwrap();
    app.cx.update(|cx| view.read(cx).input_text(cx))
}

fn is_preparing(app: &mut Harnessed) -> bool {
    let (thread, _) = app.active().unwrap();
    app.cx
        .update(|cx| thread.read(cx).state().preparing().is_some())
}

fn wait_until_prepared(app: &mut Harnessed) {
    let (thread, _) = app.active().unwrap();
    app.wait_until("the worktree is dealt with", |cx| {
        thread.read(cx).state().preparing().is_none()
    });
}

#[test]
fn making_a_worktree_shows_in_the_chat_and_can_be_stopped_and_tried_again() {
    const SIZE: (f32, f32) = (1100., 720.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |_| {});
    let repo = make_repository(app._data.path());
    let worktrees = repo.parent().unwrap().join(".polar-code");
    pick_new_worktree(&mut app);
    send_from_home(&mut app, "Fix it");
    assert!(is_preparing(&mut app));
    app.save_frame("chat-worktree-making.png", SIZE);
    let (thread, _) = app.active().unwrap();
    app.cx
        .update(|cx| thread.update(cx, |thread, cx| thread.interrupt(cx)));
    wait_until_prepared(&mut app);
    assert!(!worktrees.exists());
    assert_eq!(git(&repo, &["branch", "--format=%(refname:short)"]), "main");
    assert_eq!(composer_text(&mut app), "Fix it");
    app.cx.update(|cx| {
        let thread = thread.read(cx);
        assert_eq!(thread.problem(), None);
        assert!(thread.state().transcript().items().is_empty());
    });
    app.press("enter");
    app.wait_until("the second try works", |cx| {
        thread.read(cx).state().meta().worktree.is_some()
    });
    assert_eq!(composer_text(&mut app), "");
}

#[test]
fn a_worktree_that_cannot_be_made_is_reported_in_the_chat_and_the_message_is_kept() {
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), (1100., 720.), |_| {});
    let repo = make_repository(app._data.path());
    std::fs::write(repo.parent().unwrap().join(".polar-code"), "").unwrap();
    pick_new_worktree(&mut app);
    send_from_home(&mut app, "Fix it");
    wait_until_prepared(&mut app);
    let (thread, _) = app.active().unwrap();
    app.cx
        .update(|cx| assert!(thread.read(cx).problem().is_some()));
    assert_eq!(composer_text(&mut app), "Fix it");
    app.save_snapshot("chat-worktree-failed.png", (1100., 720.));
}

#[test]
fn a_harness_that_cannot_start_leaves_the_message_and_the_worktree_in_the_chat() {
    let mut app = open_workspace(Broken, (1100., 720.), |_| {});
    make_repository(app._data.path());
    pick_new_worktree(&mut app);
    send_from_home(&mut app, "Fix it");
    wait_until_prepared(&mut app);
    let (thread, _) = app.active().unwrap();
    app.cx.update(|cx| {
        let thread = thread.read(cx);
        assert!(thread.problem().unwrap().contains("not installed"));
        let worktree = thread.state().meta().worktree.as_ref().unwrap();
        assert!(worktree.path.is_dir());
    });
    assert_eq!(composer_text(&mut app), "Fix it");
}

#[test]
fn another_chat_can_be_started_while_a_worktree_is_made() {
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), (1100., 720.), |_| {});
    make_repository(app._data.path());
    pick_new_worktree(&mut app);
    send_from_home(&mut app, "Fix it");
    let (first, _) = app.active().unwrap();
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.new_chat(window, cx)
        })
        .unwrap();
    app.save_frame("home-while-a-worktree-is-made.png", (1100., 720.));
    let home = app.home();
    app.cx.update(|cx| {
        assert!(first.read(cx).state().preparing().is_some());
        assert_eq!(home.read(cx).input_text(cx), "");
        assert!(!home.read(cx).wants_worktree());
    });
    send_from_home(&mut app, "Something else");
    let (second, _) = app.active().expect("the second chat is on screen");
    assert_ne!(first.entity_id(), second.entity_id());
    app.wait_until("the first chat works in its worktree", |cx| {
        first.read(cx).state().meta().worktree.is_some()
    });
    let (shown, _) = app.active().unwrap();
    assert_eq!(shown.entity_id(), second.entity_id());
    app.cx.update(|cx| {
        assert_eq!(second.read(cx).state().meta().worktree, None);
        assert!(!first.read(cx).state().transcript().items().is_empty());
    });
}

#[test]
fn deleting_a_chat_while_its_worktree_is_made_leaves_no_worktree() {
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), (1100., 720.), |_| {});
    let repo = make_repository(app._data.path());
    pick_new_worktree(&mut app);
    send_from_home(&mut app, "Fix it");
    assert!(is_preparing(&mut app));
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            let chat = workspace.threads()[0].id.clone();
            workspace.ask_to_delete(chat, window, cx);
            workspace.confirm_question(window, cx);
            assert!(workspace.threads().is_empty());
        })
        .unwrap();
    app.wait_until("nothing is left", |_| {
        !repo.parent().unwrap().join(".polar-code").exists()
    });
    assert_eq!(git(&repo, &["branch", "--format=%(refname:short)"]), "main");
}

fn ask_to_delete(app: &mut Harnessed, id: &ThreadId) -> Fate {
    let window = app.window;
    window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.ask_to_delete(id.clone(), window, cx)
        })
        .unwrap();
    app.wait_until("the worktree is looked at", |cx| {
        window.read(cx).fate_of_worktree().is_some()
    });
    app.cx
        .update(|cx| window.read(cx).fate_of_worktree())
        .unwrap()
}

#[test]
fn deleting_a_chat_removes_its_worktree_unless_something_would_be_lost() {
    const SIZE: (f32, f32) = (1100., 720.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |_| {});
    let repo = make_repository(app._data.path());
    let window = app.window;
    let count = |cx: &mut App| window.read(cx).threads().len();

    let clean = start_in_a_worktree(&mut app, "Nothing to keep");
    let path = clean.worktree.unwrap().path;
    let fate = ask_to_delete(&mut app, &clean.id);
    assert_eq!(
        fate,
        Fate::Goes {
            unmerged_commits: 0
        }
    );
    app.save_snapshot("delete-worktree-goes.png", SIZE);
    app.press("enter");
    app.wait_until("the worktree is gone", |_| !path.exists());

    new_chat(&mut app);
    let kept = start_in_a_worktree(&mut app, "Kept by choice");
    ask_to_delete(&mut app, &kept.id);
    window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.keep_worktree(window, cx)
        })
        .unwrap();
    app.wait_until("the chat is gone", |cx| count(cx) == 0);
    assert!(kept.worktree.unwrap().path.is_dir());

    new_chat(&mut app);
    let committed = start_in_a_worktree(&mut app, "Work to merge");
    let worktree = committed.worktree.unwrap();
    git(
        &worktree.path,
        &["commit", "-q", "--allow-empty", "-m", "Work"],
    );
    let fate = ask_to_delete(&mut app, &committed.id);
    assert_eq!(
        fate,
        Fate::Goes {
            unmerged_commits: 1
        }
    );
    app.save_snapshot("delete-worktree-branch-stays.png", SIZE);
    app.press("enter");
    app.wait_until("the worktree is gone", |_| !worktree.path.exists());
    git(&repo, &["rev-parse", "--verify", &worktree.branch]);

    new_chat(&mut app);
    let dirty = start_in_a_worktree(&mut app, "Work in progress");
    let path = dirty.worktree.unwrap().path;
    std::fs::write(path.join("draft"), "half done").unwrap();
    let fate = ask_to_delete(&mut app, &dirty.id);
    assert!(matches!(fate, Fate::Stays { .. }), "{fate:?}");
    app.save_snapshot("delete-worktree-stays.png", SIZE);
    app.press("enter");
    app.wait_until("the chat is gone", |cx| count(cx) == 0);
    assert!(path.join("draft").is_file());

    new_chat(&mut app);
    let late = start_in_a_worktree(&mut app, "Changed at the last moment");
    let path = late.worktree.unwrap().path;
    ask_to_delete(&mut app, &late.id);
    std::fs::write(path.join("draft"), "half done").unwrap();
    app.press("enter");
    app.wait_until("it is said that the worktree was kept", |cx| {
        let problem = window.read(cx).problem();
        problem.is_some_and(|problem| problem.contains("was kept"))
    });
    assert!(path.join("draft").is_file());
}

#[test]
fn a_finished_chat_gives_up_its_worktree_and_gets_it_back_with_the_next_message() {
    const SIZE: (f32, f32) = (1100., 720.);
    const TWO_DAYS: u64 = 2 * 24 * 60 * 60 * 1000;
    let desk = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(desk.path().join("workspace/jobradar")).unwrap();
    let repo = make_repository(desk.path());
    let named = "Fix the login bug";
    let made = polar_core::worktree::create(&repo, named, &[], None, &Cancel::default()).unwrap();
    let path = made.worktree.path.clone();
    let branch = made.worktree.branch.clone();
    git(&path, &["commit", "-q", "--allow-empty", "-m", "Work"]);
    git(&repo, &["merge", "-q", &branch]);
    let tip = git(&repo, &["rev-parse", "HEAD"]);

    let seed = |store: &ThreadStore| {
        let harness = HarnessId::new("replay");
        let mut meta = ThreadMeta::new(ThreadId::generate(), named, harness, repo.clone());
        meta.work_in(made.worktree, made.working_dir);
        meta.updated_at -= TWO_DAYS;
        meta.completed_at = Some(meta.updated_at);
        store.save_meta(&meta).unwrap();
        let reply = ItemKind::AssistantMessage {
            text: "Fixed and merged.".into(),
        };
        let item = Item {
            id: "1".into(),
            kind: reply,
        };
        store.append_item(&meta.id, &item).unwrap();
    };
    let harness = Arc::new(ReplayHarness::demo(Duration::ZERO));
    let mut app = open_workspace_changed(vec![harness], SIZE, seed, |options| {
        options.completed_worktrees = CompletedWorktrees::Keep;
    });
    assert!(path.exists(), "the setting says to keep it");
    let settings = app
        .window
        .update(&mut app.cx, |workspace, _, _| workspace.settings())
        .unwrap();
    app.cx.update(|cx| {
        settings.update(cx, |settings, cx| {
            settings.choose_completed_worktrees(CompletedWorktrees::PutAway, cx)
        })
    });
    app.wait_until("the worktree is put away", |_| {
        !repo.parent().unwrap().join(".polar-code").exists()
    });
    assert_eq!(git(&repo, &["branch", "--format=%(refname:short)"]), "main");

    let window = app.window;
    let id = app.store.list().unwrap()[0].id.clone();
    let panel = window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.select(id.clone(), window, cx);
            workspace.toggle_panel(window, cx);
            let (panel, _) = workspace.active_panel().unwrap();
            panel.update(cx, |panel, cx| panel.open_terminal(window, cx));
            panel
        })
        .unwrap();
    app.cx
        .update(|cx| assert!(!panel.read(cx).has_terminal(), "not in another folder"));
    app.save_snapshot("panel-worktree-away.png", SIZE);
    window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.toggle_panel(window, cx)
        })
        .unwrap();
    ask_to_delete(&mut app, &id);
    app.save_snapshot("delete-worktree-away.png", SIZE);
    app.press("escape");

    let (thread, view) = app.active().unwrap();
    window
        .update(&mut app.cx, |_, window, cx| {
            view.update(cx, |view, cx| view.type_and_submit("One more", window, cx));
        })
        .unwrap();
    assert!(is_preparing(&mut app));
    app.save_frame("chat-worktree-making-again.png", SIZE);
    wait_until_prepared(&mut app);
    assert_eq!(git(&path, &["rev-parse", "HEAD"]), tip);
    assert_eq!(git(&path, &["branch", "--show-current"]), branch);
    app.cx.update(|cx| {
        let thread = thread.read(cx);
        assert_eq!(thread.problem(), None);
        assert!(!thread.state().meta().is_completed());
    });
}

#[test]
fn the_home_screen_offers_each_harness_its_models_and_reasoning_levels() {
    const SIZE: (f32, f32) = (1100., 720.);
    let mut app = open_workspace_with(two_harnesses(), SIZE, |_| {});
    let home = app.home();
    app.wait_until("the models are listed", |cx| {
        home.read(cx).model_id().as_deref() == Some("opus")
    });
    app.cx.update(|cx| {
        home.update(cx, |home, cx| {
            home.open(Some(HomeMenu::Harness), cx);
            home.switch_on("fast", cx);
        });
    });
    app.save_snapshot("home-models.png", SIZE);
    app.click(469., 252.);
    app.save_snapshot("home-models-of-another.png", SIZE);

    app.cx.update(|cx| {
        home.update(cx, |home, cx| {
            home.choose(
                &HarnessId::new("claude"),
                Some("fable"),
                Some(Effort::Max),
                cx,
            );
            assert_eq!(home.model_id().as_deref(), Some("fable"));
            home.choose(&HarnessId::new(ReplayHarness::ID), None, None, cx);
            assert_eq!(home.harness_id(), Some(HarnessId::new(ReplayHarness::ID)));
            assert_eq!(home.model_id(), None, "the replay harness lists no models");
        });
    });
}

#[test]
fn the_reasoning_slider_follows_the_pointer_and_lands_on_the_nearest_level() {
    const SIZE: (f32, f32) = (1100., 720.);
    let mut app = open_workspace_with(two_harnesses(), SIZE, |_| {});
    let home = app.home();
    app.wait_until("the models are listed", |cx| {
        home.read(cx).model_id().as_deref() == Some("opus")
    });
    app.cx
        .update(|cx| home.update(cx, |home, cx| home.open(Some(HomeMenu::Harness), cx)));
    app.cx.run_until_parked();
    app.cx.capture_screenshot(app.window.into()).unwrap();
    app.cx
        .update(|cx| assert_eq!(home.read(cx).effort(), Some(Effort::High)));

    let track = crate::ui::last_painted_slider().expect("the slider was drawn");
    let end = track.size.height / 2.;
    let at = |position: f32| {
        gpui::point(
            track.left() + end + (track.size.width - end * 2.) * position,
            track.center().y,
        )
    };
    let down = |position: f32| MouseDownEvent {
        button: MouseButton::Left,
        position: at(position),
        modifiers: Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    };
    let up = |position: f32| MouseUpEvent {
        button: MouseButton::Left,
        position: at(position),
        modifiers: Modifiers::default(),
        click_count: 1,
    };
    let drag = |position: f32| MouseMoveEvent {
        position: at(position),
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::default(),
    };

    app.mouse(down(0.5));
    app.mouse(drag(0.62));
    app.cx.update(|cx| {
        let home = home.read(cx);
        let dragged_to = home.effort_drag().expect("the knob is held");
        assert!((dragged_to - 0.62).abs() < 0.01, "{dragged_to}");
        assert_eq!(
            home.effort(),
            Some(Effort::High),
            "nothing changes until release"
        );
    });
    app.mouse(drag(0.8));
    app.save_snapshot("home-slider.png", SIZE);
    app.mouse(up(0.8));
    app.cx.update(|cx| {
        let home = home.read(cx);
        assert_eq!(home.effort_drag(), None);
        assert_eq!(
            home.effort(),
            Some(Effort::ExtraHigh),
            "0.8 is nearest 0.75"
        );
    });

    app.mouse(down(0.));
    app.mouse(up(0.));
    app.cx
        .update(|cx| assert_eq!(home.read(cx).effort(), Some(Effort::Low), "a plain click"));

    app.mouse(down(1.));
    app.mouse(drag(3.));
    app.mouse(up(3.));
    app.cx
        .update(|cx| assert_eq!(home.read(cx).effort(), Some(Effort::Max), "past the end"));
}

struct OwnLevels;

impl Harness for OwnLevels {
    fn id(&self) -> HarnessId {
        HarnessId::new("own-levels")
    }

    fn name(&self) -> &str {
        "OpenCode"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }

    fn models(&self) -> anyhow::Result<Vec<Model>> {
        let model = |id: &str, name: &str, efforts: &[Effort]| Model {
            id: id.into(),
            name: name.into(),
            description: String::new(),
            is_default: id == "router/thinker",
            efforts: efforts.to_vec(),
            default_effort: None,
            toggles: Vec::new(),
        };
        Ok(vec![
            model(
                "router/thinker",
                "OpenRouter / Thinker",
                &[Effort::Low, Effort::High, Effort::Max],
            ),
            model("router/plain", "OpenRouter / Plain", &[]),
        ])
    }

    fn start(&self, _: SessionOptions) -> anyhow::Result<SessionHandle> {
        anyhow::bail!("This stand-in starts nothing.")
    }
}

#[test]
fn a_level_the_harness_has_no_name_for_is_left_to_the_model_until_one_is_picked() {
    const SIZE: (f32, f32) = (1100., 720.);
    let harnesses: Vec<Arc<dyn Harness>> = vec![Arc::new(OwnLevels)];
    let mut app = open_workspace_with(harnesses, SIZE, |_| {});
    let home = app.home();
    app.wait_until("the models are listed", |cx| {
        home.read(cx).model_id().as_deref() == Some("router/thinker")
    });
    app.cx
        .update(|cx| home.update(cx, |home, cx| home.open(Some(HomeMenu::Harness), cx)));
    app.cx.run_until_parked();
    app.cx.capture_screenshot(app.window.into()).unwrap();
    app.cx.update(|cx| assert_eq!(home.read(cx).effort(), None));
    app.save_snapshot("home-slider-auto.png", SIZE);

    let track = crate::ui::last_painted_slider().expect("the levels are offered all the same");
    let end = track.size.height / 2.;
    let click = |app: &mut Harnessed, stop: usize| {
        let along = (track.size.width - end * 2.) * crate::ui::stop_position(stop, 4);
        let position = gpui::point(track.left() + end + along, track.center().y);
        app.mouse(MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        });
        app.mouse(MouseUpEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::default(),
            click_count: 1,
        });
    };
    click(&mut app, 2);
    app.cx
        .update(|cx| assert_eq!(home.read(cx).effort(), Some(Effort::High)));
    app.save_snapshot("home-slider-auto-picked.png", SIZE);
    click(&mut app, 0);
    app.cx.update(|cx| {
        assert_eq!(
            home.read(cx).effort(),
            None,
            "the first stop leaves the level to the model again"
        )
    });
}

#[test]
fn settings_apply_at_once_and_are_saved() {
    const SIZE: (f32, f32) = (1100., 720.);
    let mut app = open_workspace_with(two_harnesses(), SIZE, |_| {});
    let home = app.home();
    let settings = app
        .window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.open_settings(window, cx);
            workspace.settings()
        })
        .unwrap();
    let settings_file = app._data.path().join("settings.json");
    std::fs::write(&settings_file, r#"{"working_dir": "~/git"}"#).unwrap();

    app.cx.update(|cx| {
        settings.update(cx, |settings, cx| {
            settings.choose_theme(ThemeChoice::Light, cx);
            settings.choose_default_harness(Some(HarnessId::new(ReplayHarness::ID)), cx);
            settings.choose_follow_up(FollowUp::Queue, cx);
            settings.choose_completed_worktrees(CompletedWorktrees::Keep, cx);
            settings.choose_update_checks(UpdateChecks::Off, cx);
            settings.choose_model_scores(ModelScores::Off, cx);
        });
    });
    app.cx.run_until_parked();

    assert_eq!(crate::theme::scheme(), crate::theme::Scheme::Light);
    app.cx.update(|cx| {
        assert_eq!(
            home.read(cx).harness_id(),
            Some(HarnessId::new(ReplayHarness::ID)),
            "the chat about to start follows the new default"
        );
    });
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&settings_file).unwrap()).unwrap();
    assert_eq!(
        saved,
        serde_json::json!({
            "working_dir": "~/git",
            "theme": "light",
            "default_harness": "replay",
            "follow_up": "queue",
            "completed_worktrees": "keep",
            "update_checks": "off",
            "model_scores": "off",
        })
    );

    app.cx
        .update(|cx| settings.update(cx, |settings, cx| settings.open_harness_menu(cx)));
    app.save_snapshot("settings.png", SIZE);
    app.press("escape");
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.open_settings(window, cx);
        })
        .unwrap();
    app.mouse(gpui::ScrollEvent {
        position: point(px(400.), px(400.)),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-600.))),
        ..Default::default()
    });
    app.save_snapshot("settings-end.png", SIZE);
}

const MINUTE: u64 = 60_000;

fn usage_limit(name: &str, used_percent: f64, resets_in: u64, window_hours: u64) -> UsageLimit {
    UsageLimit {
        name: name.into(),
        used_percent,
        resets_at: Some(now_millis() + resets_in * MINUTE + MINUTE / 2),
        window_millis: Some(window_hours * 60 * MINUTE),
    }
}

struct WithUsage(fn() -> anyhow::Result<Vec<UsageLimit>>);

impl Harness for WithUsage {
    fn id(&self) -> HarnessId {
        Lookalike.id()
    }

    fn name(&self) -> &str {
        "Claude Code"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            usage: true,
            ..Lookalike.capabilities()
        }
    }

    fn usage(&self) -> anyhow::Result<Vec<UsageLimit>> {
        self.0()
    }

    fn start(&self, options: SessionOptions) -> anyhow::Result<SessionHandle> {
        Lookalike.start(options)
    }
}

#[test]
fn usage_is_read_when_its_screen_opens_and_lists_only_harnesses_that_report_it() {
    const SIZE: (f32, f32) = (1100., 720.);
    let harness = WithUsage(|| {
        Ok(vec![
            usage_limit("Session", 18., 201, 5),
            usage_limit("Weekly", 56., 1431, 168),
            usage_limit("Fable", 98., 1431, 168),
        ])
    });
    let mut app = open_workspace_with(
        vec![
            Arc::new(harness),
            Arc::new(ReplayHarness::demo(Duration::ZERO)),
        ],
        SIZE,
        |_| {},
    );
    let window = app.window;
    let usage = window
        .update(&mut app.cx, |workspace, _, _| workspace.usage())
        .unwrap();
    app.cx.run_until_parked();
    app.cx.update(|cx| {
        assert_eq!(
            usage.read(cx).limits_of("claude"),
            None,
            "nothing is asked before the screen opens"
        );
    });
    app.save_snapshot("usage-button.png", SIZE);

    window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.open_usage(window, cx)
        })
        .unwrap();
    app.wait_until("usage is read", |cx| {
        usage.read(cx).limits_of("claude").is_some()
    });
    app.cx.update(|cx| {
        assert_eq!(usage.read(cx).limits_of("claude").unwrap().len(), 3);
        assert_eq!(usage.read(cx).limits_of("replay"), None);
    });
    app.save_snapshot("usage.png", SIZE);
    app.cx
        .update(|cx| crate::ui::apply_theme(crate::theme::Scheme::Light, cx));
    app.cx.capture_screenshot(window.into()).unwrap();
    app.save_snapshot("usage-light.png", SIZE);

    app.press("escape");
    app.cx
        .update(|cx| assert_eq!(window.read(cx).dialog(), None));
}

#[test]
fn a_failed_reading_of_usage_says_why() {
    const SIZE: (f32, f32) = (1100., 720.);
    let harness = WithUsage(|| anyhow::bail!("Claude Code did not answer."));
    let mut app = open_workspace(harness, SIZE, |_| {});
    let usage = app
        .window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.open_usage(window, cx);
            workspace.usage()
        })
        .unwrap();
    app.wait_until("the reading fails", |cx| {
        usage.read(cx).problem_of("claude").is_some()
    });
    app.cx.update(|cx| {
        assert_eq!(
            usage.read(cx).problem_of("claude").unwrap(),
            "Could not read usage: Claude Code did not answer."
        );
    });
    app.save_snapshot("usage-problem.png", SIZE);
}

#[test]
fn a_chat_in_full_access_says_at_its_start_what_is_still_asked() {
    const SIZE: (f32, f32) = (1100., 720.);
    let mut app = open_workspace(chats::Crew::default(), SIZE, |_| {});
    let home = app.home();
    let open = |app: &mut Harnessed, menu: Option<HomeMenu>| {
        app.cx
            .update(|cx| home.update(cx, |home, cx| home.open(menu, cx)));
        app.cx.run_until_parked();
    };
    app.wait_until("the models are listed", |cx| {
        home.read(cx).model_id().is_some()
    });
    open(&mut app, Some(HomeMenu::Permission));
    app.save_snapshot("home-permissions.png", SIZE);
    open(&mut app, None);
    app.cx.update(|cx| {
        home.update(cx, |home, cx| {
            home.reset_permission_mode(PermissionMode::FullAccess, cx)
        })
    });
    app.save_snapshot("home-full-access.png", SIZE);

    let (thread, view) = app.start_chat("Tidy the notes");
    let said = |app: &mut Harnessed| app.cx.update(|cx| view.read(cx).still_asked(cx));
    assert_eq!(
        said(&mut app).as_deref(),
        Some("Full access. Claude Code still asks where its own settings say so.")
    );
    app.save_snapshot("chat-full-access.png", SIZE);

    app.cx.update(|cx| {
        thread.update(cx, |thread, cx| {
            thread.select_permission_mode(PermissionMode::Ask, cx)
        })
    });
    app.cx.run_until_parked();
    assert_eq!(said(&mut app), None, "it is about full access alone");
}

#[test]
fn the_default_permission_mode_is_chosen_in_settings_and_applies_to_each_new_chat() {
    const SIZE: (f32, f32) = (1100., 720.);
    let mut app = open_workspace_with(two_harnesses(), SIZE, |store| {
        let mut meta = ThreadMeta::new(
            ThreadId::generate(),
            "An earlier chat",
            HarnessId::new("claude"),
            "/work".into(),
        );
        meta.permission_mode = PermissionMode::AcceptEdits;
        store.save_meta(&meta).unwrap();
    });
    let home = app.home();
    let settings = app
        .window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.open_settings(window, cx);
            workspace.settings()
        })
        .unwrap();
    let settings_file = app._data.path().join("settings.json");
    let mode = |app: &mut Harnessed| app.cx.update(|cx| home.read(cx).permission_mode());
    assert_eq!(mode(&mut app), PermissionMode::Ask, "absent means ask");

    app.cx.update(|cx| {
        settings.update(cx, |settings, cx| {
            settings.choose_permission_mode(PermissionChoice::Mode(PermissionMode::Plan), cx)
        })
    });
    app.cx.run_until_parked();
    assert_eq!(mode(&mut app), PermissionMode::Plan);

    app.cx.update(|cx| {
        home.update(cx, |home, cx| {
            home.reset_permission_mode(PermissionMode::FullAccess, cx)
        })
    });
    app.press("escape");
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.new_chat(window, cx)
        })
        .unwrap();
    assert_eq!(
        mode(&mut app),
        PermissionMode::Plan,
        "a new chat starts on the default again"
    );

    app.cx.update(|cx| {
        settings.update(cx, |settings, cx| {
            settings.choose_permission_mode(PermissionChoice::LastUsed, cx)
        })
    });
    app.cx.run_until_parked();
    assert_eq!(
        mode(&mut app),
        PermissionMode::AcceptEdits,
        "the mode of the chat used last"
    );
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&settings_file).unwrap()).unwrap();
    assert_eq!(saved, serde_json::json!({ "permission_mode": "last_used" }));

    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.open_settings(window, cx)
        })
        .unwrap();
    app.cx
        .update(|cx| settings.update(cx, |settings, cx| settings.open_permission_menu(cx)));
    app.save_snapshot("settings-permissions.png", SIZE);
}

#[test]
fn a_new_chat_is_named_from_its_first_message() {
    const SIZE: (f32, f32) = (1100., 720.);
    let harness = ReplayHarness::demo(Duration::ZERO).with_title("Replay demo");
    let mut app = open_workspace(harness, SIZE, |_| {});
    let (thread, _) = app.start_chat("Show me the demo");
    let window = app.window;
    app.wait_until("the chat is named", |cx| {
        window.read(cx).threads()[0].title == "Replay demo"
    });
    app.cx.update(|cx| {
        assert_eq!(thread.read(cx).state().meta().title, "Replay demo");
        assert_eq!(thread.read(cx).problem(), None);
    });
    assert_eq!(app.store.list().unwrap()[0].title, "Replay demo");
}

#[test]
fn naming_can_be_turned_off_in_settings() {
    const SIZE: (f32, f32) = (1100., 720.);
    let harness = ReplayHarness::demo(Duration::ZERO).with_title("Replay demo");
    let mut app = open_workspace(harness, SIZE, |_| {});
    let settings = app
        .window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.open_settings(window, cx);
            workspace.settings()
        })
        .unwrap();
    app.cx.update(|cx| {
        assert_eq!(settings.read(cx).title_label(), "replay");
        settings.update(cx, |settings, cx| {
            settings.choose_title_model(TitleChoice::Off, cx);
        });
        assert_eq!(settings.read(cx).title_label(), "Off");
    });
    app.cx.run_until_parked();
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(app._data.path().join("settings.json")).unwrap())
            .unwrap();
    assert_eq!(saved, serde_json::json!({ "title_model": "off" }));

    let (thread, _) = app.start_chat("Show me the demo");
    app.wait_until("the turn ends", |cx| {
        let transcript = thread.read(cx).state().transcript();
        !transcript.requests().is_empty() || !transcript.is_turn_active()
    });
    app.cx.update(|cx| {
        assert_eq!(thread.read(cx).state().meta().title, "Show me the demo");
    });
}

#[test]
fn the_title_model_is_chosen_from_any_harness() {
    const SIZE: (f32, f32) = (1100., 720.);
    let mut app = open_workspace_with(
        vec![
            Arc::new(Lookalike),
            Arc::new(ReplayHarness::demo(Duration::ZERO).with_title("Replay demo")),
        ],
        SIZE,
        |_| {},
    );
    let settings = app
        .window
        .update(&mut app.cx, |workspace, _, _| workspace.settings())
        .unwrap();
    app.wait_until("the models are listed", |cx| {
        settings.read(cx).title_label() == "Haiku 5.5 Med"
    });
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.open_settings(window, cx)
        })
        .unwrap();
    let settings_file = app._data.path().join("settings.json");
    let saved = |path: &std::path::Path| -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    };

    app.cx.update(|cx| {
        settings.update(cx, |settings, cx| {
            settings.choose_title_model(TitleChoice::Model("opus".into()), cx);
        });
        assert_eq!(
            settings.read(cx).title_label(),
            "Opus 5.5 High",
            "a chosen model runs at its own default level"
        );
    });
    app.cx.run_until_parked();
    assert_eq!(
        saved(&settings_file),
        serde_json::json!({ "title_model": "opus" })
    );

    app.cx.update(|cx| {
        settings.update(cx, |settings, cx| {
            settings.choose_title_model(TitleChoice::HarnessDefault, cx);
        });
    });
    app.cx.run_until_parked();
    assert_eq!(
        saved(&settings_file),
        serde_json::json!({ "title_model": null })
    );

    let open_menu = |app: &mut Harnessed| {
        app.window
            .update(&mut app.cx, |_, window, cx| {
                settings.update(cx, |settings, cx| settings.open_title_menu(window, cx));
            })
            .unwrap();
        app.cx.run_until_parked();
    };
    open_menu(&mut app);
    app.save_snapshot("settings-title.png", SIZE);
    app.press("s o n enter");
    assert_eq!(
        saved(&settings_file),
        serde_json::json!({ "title_model": { "harness": "claude", "model": "sonnet" } }),
        "the harness is saved too, so that it stays when the default harness changes"
    );

    app.window
        .update(&mut app.cx, |_, window, cx| {
            settings.update(cx, |settings, cx| {
                settings.open_title_menu(window, cx);
                settings.browse_title_models(HarnessId::new("replay"), window, cx);
            });
        })
        .unwrap();
    app.save_snapshot("settings-title-other-harness.png", SIZE);
    app.press("enter");
    app.cx.update(|cx| {
        assert_eq!(settings.read(cx).title_label(), "replay");
    });
    assert_eq!(
        saved(&settings_file),
        serde_json::json!({ "title_model": { "harness": "replay", "model": "replay" } })
    );
}

struct ReplayWithModels(ReplayHarness);

impl Harness for ReplayWithModels {
    fn id(&self) -> HarnessId {
        self.0.id()
    }

    fn name(&self) -> &str {
        self.0.name()
    }

    fn capabilities(&self) -> Capabilities {
        self.0.capabilities()
    }

    fn models(&self) -> anyhow::Result<Vec<Model>> {
        Lookalike.models()
    }

    fn start(&self, options: SessionOptions) -> anyhow::Result<SessionHandle> {
        self.0.start(options)
    }
}

#[test]
fn a_chat_can_switch_model_and_level_on_its_own_harness() {
    use crate::ui::{SliderEvent, stop_position};

    const SIZE: (f32, f32) = (1100., 720.);
    let harness = ReplayWithModels(ReplayHarness::demo(Duration::ZERO));
    let mut app = open_workspace(harness, SIZE, |_| {});
    let home = app.home();
    app.wait_until("the models are listed", |cx| {
        home.read(cx).model_id().is_some()
    });
    let (thread, view) = app.start_chat("Show me the demo");
    app.wait_until("the approval request opens", |cx| {
        !thread.read(cx).state().transcript().requests().is_empty()
    });
    app.cx.update(|cx| {
        let meta = thread.read(cx).state().meta();
        assert_eq!(meta.model.as_deref(), Some("opus"));
        assert_eq!(meta.effort, Some(Effort::High));
    });

    let sonnet = ModelMenuEvent::Model(HarnessId::new(ReplayHarness::ID), Some("sonnet".into()));
    app.in_model_menu(&view, &[sonnet]);
    app.cx.update(|cx| {
        let meta = thread.read(cx).state().meta();
        assert_eq!(meta.model.as_deref(), Some("sonnet"));
        assert_eq!(
            meta.effort,
            Some(Effort::High),
            "the level carries over when the new model has it"
        );
        assert_eq!(thread.read(cx).problem(), None);
    });

    app.in_model_menu(
        &view,
        &[
            ModelMenuEvent::Effort(SliderEvent::Moved(0.1)),
            ModelMenuEvent::Effort(SliderEvent::Released(stop_position(0, 5))),
        ],
    );
    app.cx.update(|cx| {
        assert_eq!(thread.read(cx).state().meta().effort, Some(Effort::Low));
    });
    let saved = app.store.list().unwrap();
    assert_eq!(saved[0].model.as_deref(), Some("sonnet"));
    assert_eq!(saved[0].effort, Some(Effort::Low));

    app.window
        .update(&mut app.cx, |_, window, cx| {
            view.update(cx, |view, cx| view.open_models(window, cx));
        })
        .unwrap();
    app.save_snapshot("chat-models.png", SIZE);

    app.press("f a b enter");
    app.cx.update(|cx| {
        let meta = thread.read(cx).state().meta();
        assert_eq!(meta.model.as_deref(), Some("fable"));
    });
    app.press("h i");
    app.cx
        .update(|cx| assert_eq!(view.read(cx).input_text(cx), "hi"));
}

struct Takeover(Lookalike);

impl Harness for Takeover {
    fn id(&self) -> HarnessId {
        self.0.id()
    }

    fn name(&self) -> &str {
        self.0.name()
    }

    fn capabilities(&self) -> Capabilities {
        ReplayHarness::demo(Duration::ZERO).capabilities()
    }

    fn models(&self) -> anyhow::Result<Vec<Model>> {
        self.0.models()
    }

    fn start(&self, options: SessionOptions) -> anyhow::Result<SessionHandle> {
        ReplayHarness::from_jsonl(TAKEOVER_SCRIPT, Duration::ZERO)?.start(options)
    }
}

const TAKEOVER_SCRIPT: &str = r#"{"type":"turn_started"}
{"type":"item_started","item":{"id":"over","kind":"assistant_message","text":""}}
{"type":"text_delta","item_id":"over","delta":"I have read the chat. The coast is mapped, so I will draw the glacier next."}
{"type":"item_completed","item":{"id":"over","kind":"assistant_message","text":"I have read the chat. The coast is mapped, so I will draw the glacier next."}}
{"type":"turn_ended","outcome":{"status":"completed"}}"#;

fn takeover() -> Vec<Arc<dyn Harness>> {
    vec![
        Arc::new(Takeover(Lookalike)),
        Arc::new(ReplayHarness::demo(Duration::ZERO)),
    ]
}

#[test]
fn a_chat_can_move_to_another_harness() {
    const SIZE: (f32, f32) = (1100., 720.);
    let claude = HarnessId::new("claude");
    let replay = HarnessId::new(ReplayHarness::ID);
    let mut app = open_workspace_with(takeover(), SIZE, |_| {});
    let home = app.home();
    app.wait_until("the models are listed", |cx| {
        home.read(cx).model_id().is_some()
    });
    app.cx.update(|cx| {
        home.update(cx, |home, cx| home.choose(&replay, None, None, cx));
    });
    let (thread, view) = app.start_chat("Show me the demo");
    app.wait_until("the approval request opens", |cx| {
        !thread.read(cx).state().transcript().requests().is_empty()
    });

    app.window
        .update(&mut app.cx, |_, window, cx| {
            view.update(cx, |view, cx| view.open_models(window, cx));
        })
        .unwrap();
    app.in_model_menu(&view, &[ModelMenuEvent::Browse(claude.clone())]);
    app.save_snapshot("chat-harnesses.png", SIZE);
    app.press("f a b enter");
    app.save_snapshot("chat-switch-waiting.png", SIZE);
    app.cx.update(|cx| {
        let runtime = thread.read(cx).state();
        assert_eq!(runtime.meta().harness, replay, "its turn still runs");
        assert!(runtime.is_switch_waiting());
        let (harness, settings) = runtime.chosen();
        assert_eq!(harness, claude);
        assert_eq!(settings.model.as_deref(), Some("fable"));
        assert_eq!(settings.effort, Some(Effort::Medium), "the model's own");
    });

    app.in_model_menu(&view, &[ModelMenuEvent::Toggle("fast".into())]);
    app.cx.update(|cx| {
        assert_eq!(thread.read(cx).state().chosen().1.toggles, ["fast"]);
    });

    let request = app.cx.update(|cx| {
        let requests = thread.read(cx).state().transcript().requests();
        requests[0].id.clone()
    });
    app.cx.update(|cx| {
        thread.update(cx, |thread, cx| {
            thread.respond(&request, Response::Decision(Decision::Accept), cx)
        });
    });
    app.wait_until("the turn is over", |cx| {
        !thread.read(cx).state().transcript().is_turn_active()
    });
    app.cx.update(|cx| {
        let runtime = thread.read(cx).state();
        assert_eq!(runtime.meta().harness, claude);
        assert!(runtime.hands_over() && !runtime.is_switch_waiting());
    });
    app.save_snapshot("chat-switched.png", SIZE);

    app.type_in_chat(&view, "What is next?");
    app.wait_until("the new harness answered", |cx| {
        !thread.read(cx).state().transcript().is_turn_active()
    });
    app.save_snapshot("chat-taken-over.png", SIZE);
    app.cx.update(|cx| {
        let runtime = thread.read(cx).state();
        assert_eq!(thread.read(cx).problem(), None);
        assert!(!runtime.hands_over());
        let switches = runtime.transcript().items().iter();
        let switches = switches.filter(|item| {
            matches!(&item.kind, ItemKind::HarnessSwitched { from, to } if *from == replay && *to == claude)
        });
        assert_eq!(switches.count(), 1);
    });
    let saved = app.store.list().unwrap();
    assert_eq!(saved[0].harness, claude);
    assert_eq!(saved[0].model.as_deref(), Some("fable"));

    app.in_model_menu(&view, &[ModelMenuEvent::Model(replay.clone(), None)]);
    app.cx.update(|cx| {
        let (harness, settings) = thread.read(cx).state().chosen();
        assert_eq!(harness, replay);
        assert_eq!(settings, RunSettings::default(), "nothing of Claude's");
    });
}

#[test]
fn a_chat_whose_harness_is_gone_offers_the_others() {
    const SIZE: (f32, f32) = (1100., 720.);
    let mut app = open_workspace_with(takeover(), SIZE, |store| {
        let gone = HarnessId::new("gone");
        let meta = ThreadMeta::new(ThreadId::generate(), "Old", gone, "/tmp/old".into());
        store.save_meta(&meta).unwrap();
    });
    let home = app.home();
    app.wait_until("the models are listed", |cx| {
        home.read(cx).model_id().is_some()
    });
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            let id = workspace.threads()[0].id.clone();
            workspace.select(id, window, cx);
        })
        .unwrap();
    let (thread, view) = app.active().unwrap();
    app.window
        .update(&mut app.cx, |_, window, cx| {
            view.update(cx, |view, cx| view.open_models(window, cx));
        })
        .unwrap();
    app.save_snapshot("chat-harness-gone.png", SIZE);
    app.press("s o n enter");
    app.cx.update(|cx| {
        let meta = thread.read(cx).state().meta();
        assert_eq!(meta.harness, HarnessId::new("claude"));
        assert_eq!(meta.model.as_deref(), Some("sonnet"));
    });
}

struct Crowded;

impl Harness for Crowded {
    fn id(&self) -> HarnessId {
        HarnessId::new("crowded")
    }

    fn name(&self) -> &str {
        "OpenCode"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities::default()
    }

    fn models(&self) -> anyhow::Result<Vec<Model>> {
        Ok((0..300)
            .map(|number| Model {
                id: format!("router/maker-{}/model-{number}", number % 7),
                name: format!("OpenRouter/Model {number} (latest)"),
                description: String::new(),
                is_default: number == 150,
                efforts: Vec::new(),
                default_effort: None,
                toggles: Vec::new(),
            })
            .collect())
    }

    fn start(&self, _: SessionOptions) -> anyhow::Result<SessionHandle> {
        anyhow::bail!("This stand-in starts nothing.")
    }
}

#[test]
fn a_long_list_of_models_stays_in_the_window_and_is_searched() {
    const SIZE: (f32, f32) = (660., 480.);
    let harnesses: Vec<Arc<dyn Harness>> = vec![Arc::new(Crowded), Arc::new(Lookalike)];
    let mut app = open_workspace_with(harnesses, SIZE, |_| {});
    let home = app.home();
    let model = |app: &mut Harnessed| app.cx.update(|cx| home.read(cx).model_id().unwrap());
    let open = |app: &mut Harnessed| {
        app.window
            .update(&mut app.cx, |_, window, cx| {
                home.update(cx, |home, cx| home.open_models(window, cx));
            })
            .unwrap();
        app.cx.run_until_parked();
        app.cx.capture_screenshot(app.window.into()).unwrap();
    };
    app.cx.update(|cx| {
        home.update(cx, |home, cx| {
            home.select_harness(&HarnessId::new("crowded"), cx)
        });
    });
    app.wait_until("the models are listed", |cx| {
        home.read(cx).model_id().as_deref() == Some("router/maker-3/model-150")
    });

    open(&mut app);
    app.save_snapshot("home-models-long.png", SIZE);
    app.press("down down enter");
    assert_eq!(model(&mut app), "router/maker-5/model-152");

    open(&mut app);
    app.press("2 9 9");
    app.save_snapshot("home-models-search.png", SIZE);
    app.press("enter");
    assert_eq!(model(&mut app), "router/maker-5/model-299");

    open(&mut app);
    app.press("z z z enter");
    app.save_snapshot("home-models-none.png", SIZE);
    app.press("escape h i");
    assert_eq!(model(&mut app), "router/maker-5/model-299");
    app.cx
        .update(|cx| assert_eq!(home.read(cx).input_text(cx), "hi"));
}

#[test]
fn the_sidebar_hides_and_its_edge_can_be_dragged() {
    const SIZE: (f32, f32) = (1100., 720.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |_| {});
    let (thread, _) = app.start_chat("Show me the demo");
    app.wait_until("the approval request opens", |cx| {
        !thread.read(cx).state().transcript().requests().is_empty()
    });
    let window = app.window;
    let sidebar = |app: &mut Harnessed| app.cx.update(|cx| window.read(cx).sidebar());
    let settings_file = app._data.path().join("settings.json");
    let saved = |path: &std::path::Path| -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    };

    app.window
        .update(&mut app.cx, |workspace, _, cx| workspace.toggle_sidebar(cx))
        .unwrap();
    assert_eq!(sidebar(&mut app), (260., true));
    assert_eq!(
        saved(&settings_file),
        serde_json::json!({ "sidebar_hidden": true })
    );
    app.save_snapshot("sidebar-hidden.png", SIZE);

    app.window
        .update(&mut app.cx, |workspace, _, cx| workspace.toggle_sidebar(cx))
        .unwrap();
    let at = |x: f32| gpui::point(px(x), px(400.));
    let down = |x: f32, click_count: usize| MouseDownEvent {
        button: MouseButton::Left,
        position: at(x),
        modifiers: Modifiers::default(),
        click_count,
        first_mouse: false,
    };
    let drag = |x: f32| MouseMoveEvent {
        position: at(x),
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::default(),
    };
    let up = |x: f32| MouseUpEvent {
        button: MouseButton::Left,
        position: at(x),
        modifiers: Modifiers::default(),
        click_count: 1,
    };

    app.save_snapshot("sidebar-before-drag.png", SIZE);
    app.mouse(down(257., 1));
    app.mouse(drag(300.));
    app.mouse(drag(340.));
    assert_eq!(sidebar(&mut app), (340., false));
    app.save_snapshot("sidebar-dragged.png", SIZE);
    app.mouse(up(340.));
    assert_eq!(
        saved(&settings_file),
        serde_json::json!({ "sidebar_hidden": false, "sidebar_width": 340.0 })
    );

    app.mouse(down(337., 1));
    app.mouse(drag(20.));
    app.mouse(up(20.));
    assert_eq!(
        sidebar(&mut app),
        (240., false),
        "no narrower than its minimum"
    );

    app.save_snapshot("sidebar-narrowest.png", SIZE);
    app.mouse(down(237., 2));
    app.mouse(up(237.));
    assert_eq!(
        sidebar(&mut app),
        (260., false),
        "a double click puts it back"
    );
    assert_eq!(
        saved(&settings_file),
        serde_json::json!({ "sidebar_hidden": false, "sidebar_width": null })
    );
}

#[test]
fn controls_say_what_they_do_and_their_shortcut_under_the_pointer() {
    const SIZE: (f32, f32) = (1100., 720.);
    const REPO: (f32, f32) = (600., 426.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |_| {});
    app.cx.update(crate::bind_keys);
    make_repository(app._data.path());
    pick_new_worktree(&mut app);
    let hover = |app: &mut Harnessed, x: f32, y: f32| {
        app.mouse(MouseMoveEvent {
            position: point(px(x), px(y)),
            pressed_button: None,
            modifiers: Modifiers::default(),
        });
    };
    let wait = |app: &mut Harnessed| {
        app.cx.advance_clock(Duration::from_millis(600));
        app.cx.run_until_parked();
        app.cx.capture_screenshot(app.window.into()).unwrap();
    };
    app.save_snapshot("tooltip-none.png", SIZE);
    for (name, x, y) in [
        ("new-chat", 100., 64.),
        ("search", 100., 98.),
        ("sidebar", 100., 24.),
        ("repo", REPO.0, REPO.1),
        ("worktree", 687., 426.),
        ("model", 800., 426.),
        ("dictate", 914., 387.),
    ] {
        hover(&mut app, x, y);
        wait(&mut app);
        app.save_snapshot(&format!("tooltip-{name}.png"), SIZE);
    }

    let fill = crate::theme::text();
    let beside_sidebar_button = |app: &mut Harnessed| app.shows(fill, 101..212, 45..64);
    let under_repo = |app: &mut Harnessed| app.shows(fill, 540..660, 446..464);
    hover(&mut app, 100., 24.);
    wait(&mut app);
    assert!(beside_sidebar_button(&mut app));
    hover(&mut app, REPO.0, REPO.1);
    assert!(!beside_sidebar_button(&mut app), "it goes with the pointer");
    wait(&mut app);
    assert!(under_repo(&mut app));
    app.click(REPO.0, REPO.1);
    hover(&mut app, REPO.0 + 1., REPO.1);
    wait(&mut app);
    assert!(
        !under_repo(&mut app),
        "an open menu has no tooltip under it"
    );
    app.click(REPO.0, REPO.1);

    hover(&mut app, 100., 24.);
    app.click(100., 24.);
    wait(&mut app);
    assert!(
        !beside_sidebar_button(&mut app),
        "a quick click leaves no tooltip with the old words"
    );
    hover(&mut app, 101., 24.);
    app.cx
        .update(|cx| crate::ui::apply_theme(crate::theme::Scheme::Light, cx));
    wait(&mut app);
    app.save_snapshot("tooltip-show-sidebar-light.png", SIZE);
}

#[test]
fn a_hidden_sidebar_slides_out_from_the_left_edge() {
    use crate::workspace::Peek;

    const SIZE: (f32, f32) = (1100., 720.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |_| {});
    let (thread, _) = app.start_chat("Show me the demo");
    app.wait_until("the approval request opens", |cx| {
        !thread.read(cx).state().transcript().requests().is_empty()
    });
    let window = app.window;
    let peek = |app: &mut Harnessed| app.cx.update(|cx| window.read(cx).peek());
    let point = |x: f32| MouseMoveEvent {
        position: gpui::point(px(x), px(300.)),
        pressed_button: None,
        modifiers: Modifiers::default(),
    };

    app.mouse(point(4.));
    assert_eq!(
        peek(&mut app),
        Peek::Closed,
        "a shown sidebar does not peek"
    );

    app.window
        .update(&mut app.cx, |workspace, _, cx| workspace.toggle_sidebar(cx))
        .unwrap();
    app.mouse(point(3.));
    assert_eq!(
        peek(&mut app),
        Peek::Closed,
        "hiding with the pointer at the edge does not bring it straight back"
    );
    app.mouse(point(400.));
    app.mouse(point(3.));
    assert_eq!(peek(&mut app), Peek::Open);
    app.cx.advance_clock(Duration::from_millis(300));
    app.cx.update(|cx| cx.refresh_windows());
    app.cx.capture_screenshot(app.window.into()).unwrap();
    app.cx.update(|cx| cx.refresh_windows());
    app.save_snapshot("sidebar-peek.png", SIZE);

    app.mouse(point(200.));
    app.cx.advance_clock(Duration::from_millis(250));
    app.cx.run_until_parked();
    assert_eq!(peek(&mut app), Peek::Open, "over the sidebar it stays");

    app.mouse(point(500.));
    app.mouse(point(200.));
    app.cx.advance_clock(Duration::from_millis(250));
    app.cx.run_until_parked();
    assert_eq!(
        peek(&mut app),
        Peek::Open,
        "coming back within a moment keeps it open"
    );

    app.mouse(point(500.));
    app.cx.advance_clock(Duration::from_millis(160));
    app.cx.run_until_parked();
    assert_eq!(
        peek(&mut app),
        Peek::Leaving,
        "it lingers a moment, then slides"
    );
    app.cx.advance_clock(Duration::from_millis(160));
    app.cx.run_until_parked();
    assert_eq!(peek(&mut app), Peek::Closed);

    app.mouse(point(2.));
    assert_eq!(peek(&mut app), Peek::Open);
    app.mouse(MouseExitEvent {
        position: gpui::point(px(0.), px(300.)),
        pressed_button: None,
        modifiers: Modifiers::default(),
    });
    app.cx.advance_clock(Duration::from_millis(400));
    app.cx.run_until_parked();
    assert_eq!(
        peek(&mut app),
        Peek::Open,
        "leaving the window past the left edge keeps it open"
    );
    app.mouse(MouseExitEvent {
        position: gpui::point(px(150.), px(0.)),
        pressed_button: None,
        modifiers: Modifiers::default(),
    });
    app.cx.advance_clock(Duration::from_millis(320));
    app.cx.run_until_parked();
    assert_eq!(
        peek(&mut app),
        Peek::Closed,
        "leaving through the top closes it"
    );

    app.mouse(point(2.));
    app.window
        .update(&mut app.cx, |workspace, _, cx| workspace.toggle_sidebar(cx))
        .unwrap();
    assert_eq!(peek(&mut app), Peek::Closed, "pinning replaces the peek");
    app.cx.update(|cx| assert!(!window.read(cx).sidebar().1));
}

#[test]
fn a_long_title_is_cut_in_the_middle() {
    const SIZE: (f32, f32) = (1100., 720.);
    const TITLE: &str = "Rust vs C++ Performance Comparison for Low Latency Trading";
    let harness = ReplayHarness::demo(Duration::ZERO).with_title(TITLE);
    let mut app = open_workspace(harness, SIZE, |_| {});
    app.start_chat("Show me the demo");
    let window = app.window;
    app.wait_until("the chat is named", |cx| {
        window.read(cx).threads()[0].title != "Show me the demo"
    });
    app.save_snapshot("long-title.png", SIZE);
}

#[test]
fn a_reply_that_arrives_while_away_is_marked_until_its_chat_is_opened() {
    const SIZE: (f32, f32) = (1100., 720.);
    const REPLY: &str = r#"{"type":"turn_started"}
{"type":"item_completed","item":{"id":"a","kind":"assistant_message","text":"Done."}}
{"type":"turn_ended","outcome":{"status":"completed"}}"#;
    let harness = ReplayHarness::from_jsonl(REPLY, Duration::from_millis(50)).unwrap();
    let mut app = open_workspace(harness, SIZE, |store| {
        let mut failed = ThreadMeta::new(
            ThreadId::generate(),
            "Failed before the restart",
            HarnessId::new(ReplayHarness::ID),
            "/tmp/polar-unseen".into(),
        );
        failed.updated_at = 1;
        failed.unseen = Some(Unseen::Failure);
        store.save_meta(&failed).unwrap();
    });
    let window = app.window;
    let finished = |thread: &Entity<Thread>| {
        let thread = thread.clone();
        move |cx: &mut App| !thread.read(cx).state().transcript().is_turn_active()
    };
    let unseen = |app: &mut Harnessed, id: &ThreadId| {
        let listed = app.cx.update(|cx| {
            let threads = window.read(cx).threads();
            threads.iter().find(|meta| meta.id == *id).unwrap().unseen
        });
        let saved = app.store.list().unwrap();
        let saved = saved.iter().find(|meta| meta.id == *id).unwrap().unseen;
        assert_eq!(listed, saved, "the row and the file agree");
        listed
    };

    let (watched, _) = app.start_chat("Watched");
    app.wait_until("the watched turn ends", finished(&watched));
    let watched_id = app
        .cx
        .update(|cx| watched.read(cx).state().meta().id.clone());
    assert_eq!(unseen(&mut app, &watched_id), None);

    let (left, _) = app.start_chat("Left while it worked");
    let left_id = app.cx.update(|cx| left.read(cx).state().meta().id.clone());
    window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.new_chat(window, cx)
        })
        .unwrap();
    app.wait_until("the turn left alone ends", finished(&left));
    assert_eq!(unseen(&mut app, &left_id), Some(Unseen::Reply));
    app.save_snapshot("sidebar-unseen.png", SIZE);
    app.cx
        .update(|cx| crate::ui::apply_theme(crate::theme::Scheme::Light, cx));
    app.window
        .update(&mut app.cx, |_, _, cx| cx.notify())
        .unwrap();
    app.save_snapshot("sidebar-unseen-light.png", SIZE);

    window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.select(left_id.clone(), window, cx)
        })
        .unwrap();
    app.cx.run_until_parked();
    assert_eq!(unseen(&mut app, &left_id), None);
}

#[test]
fn a_press_anywhere_outside_settings_closes_it() {
    let mut app = open_workspace_with(two_harnesses(), (1100., 720.), |_| {});
    let window = app.window;
    let is_open = |app: &mut Harnessed| {
        app.cx
            .update(|cx| window.read(cx).dialog() == Some(Dialog::Settings))
    };

    for (x, y) in [(550., 20.), (550., 60.), (60., 400.), (1050., 700.)] {
        window
            .update(&mut app.cx, |workspace, window, cx| {
                workspace.open_settings(window, cx)
            })
            .unwrap();
        app.cx.run_until_parked();
        app.cx.capture_screenshot(window.into()).unwrap();
        app.click(550., 360.);
        assert!(is_open(&mut app), "a press inside it does not close it");
        app.click(x, y);
        assert!(!is_open(&mut app), "a press at {x}, {y} closes it");
    }
}

const WORKS_UNTIL_STOPPED: &str = r#"
{"type":"turn_started"}
{"type":"request_resolved","request_id":"never-asked"}
"#;

#[test]
fn chats_move_between_sections_with_the_latest_change_on_top() {
    const SIZE: (f32, f32) = (1100., 720.);
    let harness = ReplayHarness::from_jsonl(WORKS_UNTIL_STOPPED, Duration::ZERO).unwrap();
    let mut app = open_workspace(harness, SIZE, |store| {
        for (index, completed) in [(1, false), (2, false), (3, true)] {
            let mut meta = ThreadMeta::new(
                ThreadId::generate(),
                format!("Earlier {index}"),
                HarnessId::new(ReplayHarness::ID),
                "/tmp/polar-sections".into(),
            );
            meta.updated_at = index;
            meta.set_completed(completed);
            store.save_meta(&meta).unwrap();
        }
    });
    let window = app.window;
    let sections = |app: &mut Harnessed| app.cx.update(|cx| window.read(cx).section_titles(cx));
    let tick = || thread::sleep(Duration::from_millis(3));
    let start = |app: &mut Harnessed, title: &str| {
        tick();
        app.window
            .update(&mut app.cx, |workspace, window, cx| {
                workspace.new_chat(window, cx)
            })
            .unwrap();
        app.start_chat(title).0
    };
    let first = start(&mut app, "Started first");
    let second = start(&mut app, "Started second");
    start(&mut app, "Started third");
    assert_eq!(
        sections(&mut app),
        [
            vec!["Earlier 2", "Earlier 1"],
            vec!["Started third", "Started second", "Started first"],
            vec!["Earlier 3"],
        ]
    );
    app.save_snapshot("sidebar-sections.png", SIZE);

    let stop = |app: &mut Harnessed, thread: &Entity<Thread>| {
        tick();
        app.cx
            .update(|cx| thread.update(cx, |thread, cx| thread.interrupt(cx)));
        app.wait_until("the turn stops", |cx| {
            !thread.read(cx).state().transcript().is_turn_active()
        });
    };
    stop(&mut app, &second);
    stop(&mut app, &first);
    assert_eq!(
        sections(&mut app),
        [
            vec!["Started first", "Started second", "Earlier 2", "Earlier 1"],
            vec!["Started third"],
            vec!["Earlier 3"],
        ],
        "the last to finish is on top, though it started before the other"
    );

    let earlier = app.store.list().unwrap();
    let earlier = |title: &str| {
        let meta = earlier.iter().find(|meta| meta.title == title);
        meta.unwrap().id.clone()
    };
    for (title, completed) in [("Earlier 1", true), ("Earlier 3", false)] {
        tick();
        window
            .update(&mut app.cx, |workspace, _, cx| {
                workspace.set_completed(&earlier(title), completed, cx)
            })
            .unwrap();
    }
    assert_eq!(
        sections(&mut app),
        [
            vec!["Earlier 3", "Started first", "Started second", "Earlier 2"],
            vec!["Started third"],
            vec!["Earlier 1"],
        ],
        "a reopened chat is on top too"
    );
}

#[test]
fn a_chat_that_asks_is_ready_until_it_is_answered() {
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), (900., 600.), |_| {});
    let window = app.window;
    let (thread, _) = app.start_chat_without_its_events("Asks");
    let running = [vec![], vec!["Asks".to_owned()], vec![]];
    let ready = [vec!["Asks".to_owned()], vec![], vec![]];
    let sections = move |cx: &mut App| window.read(cx).section_titles(cx);
    let seen = Rc::new(RefCell::new(vec![app.cx.update(sections)]));
    let _changes = app.cx.update(|cx| {
        let seen = seen.clone();
        cx.subscribe(&thread, move |_, _: &ThreadEvent, cx| {
            let now = sections(cx);
            let mut seen = seen.borrow_mut();
            if seen.last() != Some(&now) {
                seen.push(now);
            }
        })
    });
    app.wait_until("it asks", |cx| {
        !thread.read(cx).state().transcript().requests().is_empty()
    });
    assert_eq!(*seen.borrow(), [running.clone(), ready.clone()]);
    app.cx.update(|cx| {
        thread.update(cx, |thread, cx| {
            let request = thread.state().transcript().requests()[0].id.clone();
            thread.respond(&request, Response::Decision(Decision::Accept), cx);
        })
    });
    app.wait_until("it finishes", |cx| {
        !thread.read(cx).state().transcript().is_turn_active()
    });
    assert_eq!(
        *seen.borrow(),
        [running.clone(), ready.clone(), running, ready],
        "it works again before it finishes"
    );
}

#[test]
fn running_chats_stay_in_view_under_a_long_ready_list() {
    const SIZE: (f32, f32) = (1100., 720.);
    let harness = ReplayHarness::from_jsonl(WORKS_UNTIL_STOPPED, Duration::ZERO).unwrap();
    let mut app = open_workspace(harness, SIZE, |store| {
        for index in 1..=30 {
            let mut meta = ThreadMeta::new(
                ThreadId::generate(),
                format!("Earlier {index}"),
                HarnessId::new(ReplayHarness::ID),
                "/tmp/polar-sections".into(),
            );
            meta.updated_at = index;
            meta.set_completed(index % 2 == 0);
            store.save_meta(&meta).unwrap();
        }
    });
    app.start_chat("Working");
    app.save_snapshot("sidebar-sections-long.png", SIZE);
    app.click(80., SIZE.1 - COMPLETED_HEADING_FROM_BOTTOM);
    app.save_snapshot("sidebar-sections-long-open.png", SIZE);
}

#[test]
fn only_the_latest_running_chats_show_until_the_section_is_opened() {
    const SIZE: (f32, f32) = (1100., 720.);
    let harness = ReplayHarness::from_jsonl(WORKS_UNTIL_STOPPED, Duration::ZERO).unwrap();
    let mut app = open_workspace(harness, SIZE, |store| {
        for index in 1..=8 {
            let mut meta = ThreadMeta::new(
                ThreadId::generate(),
                format!("Earlier {index}"),
                HarnessId::new(ReplayHarness::ID),
                "/tmp/polar-running".into(),
            );
            meta.updated_at = index;
            meta.set_completed(index % 2 == 0);
            store.save_meta(&meta).unwrap();
        }
    });
    let window = app.window;
    let shown = move |cx: &mut App| window.read(cx).running_titles_shown(cx);
    for index in 1..=7 {
        thread::sleep(Duration::from_millis(3));
        window
            .update(&mut app.cx, |workspace, window, cx| {
                workspace.new_chat(window, cx)
            })
            .unwrap();
        app.start_chat(&format!("Working {index}"));
    }
    assert_eq!(app.cx.update(shown), ["Working 7", "Working 6"]);
    app.save_snapshot("sidebar-sections-many-running.png", SIZE);

    app.click(80., SIZE.1 - RUNNING_HEADING_FROM_BOTTOM);
    assert_eq!(app.cx.update(shown).len(), 7);
    app.save_snapshot("sidebar-sections-many-running-open.png", SIZE);
}

#[test]
fn a_chat_is_completed_from_its_row_and_deleted_after_confirming() {
    const SIZE: (f32, f32) = (1100., 720.);
    const ROW_TOP: f32 = 157.;
    const ROW_PITCH: f32 = 54.;
    const COPY_LINK_IN_MENU: f32 = 136.;
    const DELETE_IN_MENU: f32 = 165.;
    let mut ids = Vec::new();
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |store| {
        for (title, updated_at) in [("First", 1), ("Second", 2), ("Third", 3)] {
            let mut meta = ThreadMeta::new(
                ThreadId::generate(),
                title,
                HarnessId::new(ReplayHarness::ID),
                "/tmp/polar-rows".into(),
            );
            meta.updated_at = updated_at;
            store.save_meta(&meta).unwrap();
            ids.push(meta.id);
        }
    });
    let window = app.window;
    let titles = |app: &mut Harnessed| -> Vec<(String, bool)> {
        app.cx.update(|cx| {
            window
                .read(cx)
                .threads()
                .iter()
                .map(|meta| (meta.title.clone(), meta.is_completed()))
                .collect()
        })
    };
    let at = |x: f32, row: usize| gpui::point(px(x), px(ROW_TOP + 19. + row as f32 * ROW_PITCH));
    let press = |app: &mut Harnessed, button: MouseButton, position| {
        app.mouse(MouseDownEvent {
            button,
            position,
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        });
        app.mouse(MouseUpEvent {
            button,
            position,
            modifiers: Modifiers::default(),
            click_count: 1,
        });
    };
    let hover = |app: &mut Harnessed, position| {
        app.mouse(MouseMoveEvent {
            position,
            pressed_button: None,
            modifiers: Modifiers::default(),
        })
    };

    hover(&mut app, at(100., 0));
    app.save_snapshot("sidebar-row-hover.png", SIZE);
    app.mouse(MouseDownEvent {
        button: MouseButton::Left,
        position: at(215., 0),
        modifiers: Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    });
    app.mouse(MouseMoveEvent {
        position: at(216., 0),
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::default(),
    });
    app.mouse(MouseUpEvent {
        button: MouseButton::Left,
        position: at(216., 0),
        modifiers: Modifiers::default(),
        click_count: 1,
    });
    assert!(app.active().is_none(), "completing does not open the chat");
    assert_eq!(
        titles(&mut app),
        [
            ("Third".into(), true),
            ("Second".into(), false),
            ("First".into(), false)
        ]
    );
    let saved = app.store.list().unwrap();
    assert!(
        saved
            .iter()
            .find(|meta| meta.id == ids[2])
            .unwrap()
            .is_completed()
    );

    press(&mut app, MouseButton::Left, at(100., 1));
    let first_open = app.active().expect("clicking a row opens it").0;
    app.cx.update(|cx| {
        assert_eq!(first_open.read(cx).state().meta().id, ids[0]);
    });

    press(&mut app, MouseButton::Right, at(100., 0));
    app.cx.update(|cx| {
        let offers = window.read(cx).row_menu_offers().unwrap();
        assert_eq!(
            offers,
            [
                "Complete",
                "Snooze\u{2026}",
                "Mark as unread",
                "Rename\u{2026}",
                "Copy link",
                "Delete"
            ]
        );
    });
    app.save_snapshot("sidebar-row-menu.png", SIZE);
    press(
        &mut app,
        MouseButton::Left,
        at(150., 0) + gpui::point(px(0.), px(COPY_LINK_IN_MENU)),
    );
    let copied = app.cx.update(|cx| cx.read_from_clipboard()).unwrap();
    assert_eq!(
        polar_core::linked_chat(&copied.text().unwrap()),
        Some(ids[1].clone())
    );
    press(&mut app, MouseButton::Right, at(100., 0));
    press(
        &mut app,
        MouseButton::Left,
        at(150., 0) + gpui::point(px(0.), px(DELETE_IN_MENU)),
    );
    app.cx
        .update(|cx| assert!(window.read(cx).asking_to_delete()));
    app.save_snapshot("delete-prompt.png", SIZE);
    app.press("escape");
    app.cx
        .update(|cx| assert!(!window.read(cx).asking_to_delete()));
    assert_eq!(titles(&mut app).len(), 3, "cancelling keeps the chat");

    press(&mut app, MouseButton::Right, at(100., 1));
    press(
        &mut app,
        MouseButton::Left,
        at(150., 1) + gpui::point(px(0.), px(DELETE_IN_MENU)),
    );
    app.press("enter");
    assert!(app.active().is_none(), "deleting the open chat goes home");
    assert_eq!(
        titles(&mut app),
        [("Third".into(), true), ("Second".into(), false)]
    );
    assert!(
        !app._data
            .path()
            .join("threads")
            .join(ids[0].as_str())
            .exists()
    );
    assert_eq!(app.store.list().unwrap().len(), 2);
    app.save_snapshot("sidebar-completed.png", SIZE);

    let heading = SIZE.1 - COMPLETED_HEADING_FROM_BOTTOM;
    let completed_heading = gpui::point(px(80.), px(heading));
    press(&mut app, MouseButton::Left, completed_heading);
    app.save_snapshot("sidebar-completed-open.png", SIZE);
    let completed_row = gpui::point(px(100.), px(heading - 22.));
    press(&mut app, MouseButton::Right, completed_row);
    press(
        &mut app,
        MouseButton::Left,
        completed_row + gpui::point(px(30.), px(-37.)),
    );
    assert_eq!(
        titles(&mut app),
        [("Third".into(), false), ("Second".into(), false)],
        "Reopen in the completed section's menu puts the chat back"
    );

    app.cx
        .update(|cx| crate::ui::apply_theme(crate::theme::Scheme::Light, cx));
    hover(&mut app, at(100., 0));
    hover(&mut app, at(215., 0));
    app.save_snapshot("sidebar-complete-hover-light.png", SIZE);
}

#[test]
fn a_chat_is_marked_unread_and_renamed_from_its_menu() {
    const SIZE: (f32, f32) = (1100., 720.);
    const ROW: f32 = 175.;
    const ROW_PITCH: f32 = 54.;
    const MARK_UNREAD_IN_MENU: f32 = 78.;
    const RENAME_IN_MENU: f32 = 107.;
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |store| {
        for (title, updated_at) in [("Second", 1), ("First", 2)] {
            let mut meta = ThreadMeta::new(
                ThreadId::generate(),
                title,
                HarnessId::new(ReplayHarness::ID),
                "/tmp/polar-unread".into(),
            );
            meta.updated_at = updated_at;
            store.save_meta(&meta).unwrap();
        }
    });
    let window = app.window;
    let chats = |app: &mut Harnessed| -> Vec<(String, Option<Unseen>)> {
        app.cx.update(|cx| {
            let threads = window.read(cx).threads().iter();
            threads
                .map(|meta| (meta.title.clone(), meta.unseen))
                .collect()
        })
    };
    let pick = |app: &mut Harnessed, row: f32, choice: f32| {
        app.mouse(MouseDownEvent {
            button: MouseButton::Right,
            position: point(px(80.), px(row)),
            click_count: 1,
            ..Default::default()
        });
        app.click(120., row + choice);
    };
    let marked = Some(Unseen::Marked);
    let named = |title: &str, unseen| (title.to_owned(), unseen);

    app.click(80., ROW);
    pick(&mut app, ROW, MARK_UNREAD_IN_MENU);
    app.cx.run_until_parked();
    assert_eq!(
        chats(&mut app),
        [named("First", marked), named("Second", None)],
        "the open chat keeps its mark"
    );
    app.save_snapshot("sidebar-unread.png", SIZE);
    app.mouse(MouseDownEvent {
        button: MouseButton::Right,
        position: point(px(80.), px(ROW)),
        click_count: 1,
        ..Default::default()
    });
    let offers = app.cx.update(|cx| window.read(cx).row_menu_offers());
    assert!(!offers.unwrap().contains(&"Mark as unread"));
    app.click(600., 300.);

    app.click(80., ROW + ROW_PITCH);
    assert_eq!(chats(&mut app)[0], named("First", marked));
    app.click(80., ROW);
    assert_eq!(
        chats(&mut app)[0],
        named("First", None),
        "opening it reads it"
    );

    pick(&mut app, ROW + ROW_PITCH, RENAME_IN_MENU);
    let is_asking = |app: &mut Harnessed| app.cx.update(|cx| window.read(cx).asking_to_rename());
    assert!(is_asking(&mut app));
    app.save_snapshot("rename.png", SIZE);
    app.press("backspace enter");
    assert!(is_asking(&mut app), "a chat needs a name");
    app.press("T w o enter");
    assert!(!is_asking(&mut app));
    assert_eq!(chats(&mut app)[1], named("Two", None));

    pick(&mut app, ROW + ROW_PITCH, RENAME_IN_MENU);
    app.press("N o escape");
    assert!(!is_asking(&mut app));
    assert_eq!(
        chats(&mut app)[1],
        named("Two", None),
        "Escape keeps the name"
    );
}

#[test]
fn the_title_of_the_open_chat_has_the_menu_of_its_row() {
    const SIZE: (f32, f32) = (1100., 720.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, search_store);
    let window = app.window;
    window
        .update(&mut app.cx, |workspace, window, cx| {
            let id = workspace.threads()[0].id.clone();
            workspace.select(id, window, cx);
        })
        .unwrap();
    app.cx.run_until_parked();
    app.save_snapshot("chat-title.png", SIZE);
    let (_, view) = app.active().unwrap();
    let more = app.cx.update(|cx| view.read(cx).menu_button_center());
    let offers = |app: &mut Harnessed| app.cx.update(|cx| window.read(cx).row_menu_offers());
    assert_eq!(offers(&mut app), None);

    app.click(f32::from(more.x), f32::from(more.y));
    assert_eq!(
        offers(&mut app).unwrap(),
        [
            "Complete",
            "Snooze\u{2026}",
            "Mark as unread",
            "Rename\u{2026}",
            "Copy link",
            "Delete"
        ]
    );
    app.save_snapshot("chat-title-menu.png", SIZE);

    app.click(f32::from(more.x), f32::from(more.y));
    assert_eq!(
        offers(&mut app),
        None,
        "a press on the button closes the menu and does not open it again"
    );
}

#[test]
fn a_chat_is_snoozed_from_its_row_and_comes_back_on_top_when_it_wakes() {
    const SIZE: (f32, f32) = (1100., 720.);
    const ROW: f32 = 175.;
    const ROW_PITCH: f32 = 54.;
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |store| {
        for (index, title) in ["Third", "Second", "First", "Its time came"]
            .into_iter()
            .enumerate()
        {
            let mut meta = ThreadMeta::new(
                ThreadId::generate(),
                title,
                HarnessId::new(ReplayHarness::ID),
                "/tmp/polar-snooze".into(),
            );
            meta.updated_at = index as u64;
            if title == "Its time came" {
                meta.set_snoozed(Some(Snooze::Until(now_millis())));
            }
            store.save_meta(&meta).unwrap();
        }
    });
    with_app_keys(&mut app);
    let window = app.window;
    let ready = |app: &mut Harnessed| {
        app.cx.update(|cx| {
            let [ready, ..] = window.read(cx).section_titles(cx);
            ready
        })
    };
    let snoozed = |app: &mut Harnessed| {
        let listed = app.cx.update(|cx| window.read(cx).snoozed_titles(cx));
        let saved = app.store.list().unwrap();
        let saved = saved
            .iter()
            .filter(|meta| meta.section(now_millis(), false) == Section::Snoozed);
        assert_eq!(
            saved.count(),
            listed.len(),
            "the sidebar and the files agree"
        );
        listed
    };
    let offers = |app: &mut Harnessed| app.cx.update(|cx| window.read(cx).row_menu_offers());
    let hover = |app: &mut Harnessed, x: f32, y: f32| {
        app.mouse(MouseMoveEvent {
            position: point(px(x), px(y)),
            ..Default::default()
        })
    };

    let everything = ["Its time came", "First", "Second", "Third"];
    assert_eq!(ready(&mut app), everything);
    app.save_snapshot("sidebar-woke-up.png", SIZE);
    app.click(80., ROW);
    let (woken, _) = app.active().expect("clicking the row opens it");
    app.cx
        .update(|cx| assert_eq!(woken.read(cx).state().meta().snoozed, None));
    assert_eq!(ready(&mut app), everything, "opening it does not move it");

    hover(&mut app, 80., ROW + ROW_PITCH);
    app.save_snapshot("sidebar-snooze-hover.png", SIZE);
    app.click(152., ROW + ROW_PITCH);
    let choices = offers(&mut app).expect("the clock opens the choices");
    let soonest = snooze_choices(&jiff::ZonedDateTime::now())[0].label;
    assert_eq!(choices.first(), Some(&soonest));
    assert_eq!(choices.last(), Some(&"Until you wake it"));
    app.save_snapshot("sidebar-snooze-menu.png", SIZE);
    app.click(200., ROW + ROW_PITCH + 45.);
    assert_eq!(offers(&mut app), None);
    assert_eq!(snoozed(&mut app), ["First"]);
    assert_eq!(ready(&mut app), ["Its time came", "Second", "Third"]);
    let (still_open, _) = app.active().unwrap();
    assert_eq!(still_open, woken, "snoozing does not open the chat");

    app.mouse(MouseDownEvent {
        button: MouseButton::Right,
        position: point(px(80.), px(ROW + ROW_PITCH)),
        click_count: 1,
        ..Default::default()
    });
    app.click(120., ROW + ROW_PITCH + 48.);
    assert_eq!(
        offers(&mut app).unwrap().last(),
        Some(&"Until you wake it"),
        "the menu's Snooze leads to the same choices"
    );
    app.press("cmd-k");
    window
        .update(&mut app.cx, |workspace, _, cx| {
            let second = workspace
                .threads()
                .iter()
                .find(|meta| meta.title == "Second");
            let second = second.unwrap().id.clone();
            workspace.set_snoozed(&second, Some(Snooze::UntilWoken), cx);
        })
        .unwrap();
    app.click(600., 300.);
    assert_eq!(offers(&mut app), None);
    assert_eq!(snoozed(&mut app), ["First", "Second"]);

    app.save_snapshot("sidebar-snoozed.png", SIZE);
    app.click(80., SIZE.1 - COMPLETED_HEADING_FROM_BOTTOM);
    app.save_snapshot("sidebar-snoozed-open.png", SIZE);
    let last_row = SIZE.1 - COMPLETED_HEADING_FROM_BOTTOM - 22.;
    app.cx
        .update(|cx| crate::ui::apply_theme(crate::theme::Scheme::Light, cx));
    hover(&mut app, 80., ROW + ROW_PITCH);
    hover(&mut app, 152., ROW + ROW_PITCH);
    app.save_snapshot("sidebar-snooze-hover-light.png", SIZE);
    hover(&mut app, 80., last_row);
    hover(&mut app, 215., last_row);
    app.save_snapshot("sidebar-wake-hover-light.png", SIZE);
    app.click(215., last_row);
    assert_eq!(snoozed(&mut app), ["First"]);
    assert_eq!(
        ready(&mut app),
        ["Second", "Its time came", "Third"],
        "a woken chat is on top"
    );

    app.press("cmd-k i r");
    let found = app.cx.update(|cx| window.read(cx).found().unwrap());
    let found: Vec<String> = found.into_iter().map(|(title, _)| title).collect();
    assert_eq!(found, ["Third", "First"], "snoozed chats are found last");
    app.save_snapshot("search-snoozed-light.png", SIZE);
}

#[test]
fn snoozed_and_completed_chats_share_the_bottom_of_the_sidebar() {
    for (name, size) in [
        ("sidebar-put-away-open.png", (1100., 720.)),
        ("sidebar-put-away-open-short.png", (1100., 480.)),
    ] {
        let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), size, |store| {
            for index in 1..=36 {
                let mut meta = ThreadMeta::new(
                    ThreadId::generate(),
                    format!("Earlier {index}"),
                    HarnessId::new(ReplayHarness::ID),
                    "/tmp/polar-put-away".into(),
                );
                meta.updated_at = index;
                match index % 3 {
                    0 => meta.set_completed(true),
                    1 => meta.set_snoozed(Some(Snooze::Until(now_millis() + index * 3_600_000))),
                    _ => false,
                };
                store.save_meta(&meta).unwrap();
            }
        });
        let completed = size.1 - COMPLETED_HEADING_FROM_BOTTOM;
        app.click(80., completed - 40.);
        app.save_snapshot(&format!("snoozed-only-{name}"), size);
        app.click(80., completed);
        app.save_snapshot(name, size);
    }
}

fn search_store(store: &ThreadStore) {
    let message = |id: usize, text: String| Item {
        id: format!("m{id}"),
        kind: match id % 2 {
            0 => ItemKind::UserMessage {
                text,
                attachments: Vec::new(),
                sent_from: None,
                steered: false,
                origin: None,
            },
            _ => ItemKind::AssistantMessage { text },
        },
    };
    for (title, age, completed, mention) in [
        ("Plan the lantern festival", 4, false, None),
        ("Weekend in the mountains", 3, false, Some(6)),
        ("Groceries", 2, false, None),
        ("Fix the lantern wiring", 1, true, None),
    ] {
        let mut meta = ThreadMeta::new(
            ThreadId::generate(),
            title,
            HarnessId::new(ReplayHarness::ID),
            "/tmp/polar-search".into(),
        );
        meta.updated_at = age;
        meta.set_completed(completed);
        store.save_meta(&meta).unwrap();
        for id in 0..40 {
            let text = match mention == Some(id) {
                true => "And remember to pack the lantern for the cabin, it has no power",
                false => "Nothing to see in this one",
            };
            store
                .append_item(&meta.id, &message(id, text.into()))
                .unwrap();
        }
    }
}

#[test]
fn chats_are_searched_by_title_and_by_what_was_said() {
    const SIZE: (f32, f32) = (1100., 720.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, search_store);
    with_app_keys(&mut app);
    let window = app.window;
    let found = |app: &mut Harnessed| -> Option<Vec<String>> {
        app.cx.update(|cx| {
            let found = window.read(cx).found()?;
            Some(found.into_iter().map(|(title, _)| title).collect())
        })
    };
    let settle = |app: &mut Harnessed| {
        app.cx.advance_clock(Duration::from_millis(100));
        app.wait_until("the messages are read", |cx| {
            !window.read(cx).is_reading_messages()
        });
    };
    let title = |app: &mut Harnessed| {
        let (thread, _) = app.active().expect("a chat is open");
        app.cx
            .update(|cx| thread.read(cx).state().meta().title.clone())
    };
    app.save_snapshot("search-rest.png", SIZE);

    app.press("cmd-k");
    app.save_snapshot("search-focused.png", SIZE);
    app.press("L a n t e r n");
    assert_eq!(
        found(&mut app).unwrap(),
        ["Plan the lantern festival", "Fix the lantern wiring"],
        "titles answer at once"
    );
    settle(&mut app);
    assert_eq!(
        found(&mut app).unwrap(),
        [
            "Plan the lantern festival",
            "Weekend in the mountains",
            "Fix the lantern wiring"
        ]
    );
    app.press("down");
    app.save_snapshot("search-results.png", SIZE);

    app.press("enter");
    assert_eq!(title(&mut app), "Weekend in the mountains");
    app.save_snapshot("search-opened.png", SIZE);
    let (_, view) = app.active().unwrap();
    app.cx.update(|cx| {
        assert_eq!(view.read(cx).top_row(), 6, "it opens on the message");
    });
    app.press("o k");
    app.cx.update(|cx| {
        assert_eq!(view.read(cx).input_text(cx), "ok", "the composer has focus");
    });
    assert!(found(&mut app).is_some(), "the results stay to try another");

    app.press("cmd-k down down down down enter");
    assert_eq!(title(&mut app), "Fix the lantern wiring");
    assert_eq!(
        found(&mut app).map(|found| found.len()),
        Some(3),
        "opening another result keeps them too"
    );
    app.cx
        .update(|cx| crate::ui::apply_theme(crate::theme::Scheme::Light, cx));
    app.cx.capture_screenshot(window.into()).unwrap();
    app.save_snapshot("search-opened-light.png", SIZE);

    app.press("cmd-k z z z");
    settle(&mut app);
    assert!(found(&mut app).unwrap().is_empty());
    app.save_snapshot("search-nothing-light.png", SIZE);
    app.press("escape");
    assert_eq!(found(&mut app), None, "Escape brings the list back");

    app.press("cmd-k f e s t cmd-n h i enter");
    assert_eq!(found(&mut app), None, "a chat just started is in the list");
}

#[test]
fn a_press_beside_the_search_closes_it() {
    const SIZE: (f32, f32) = (1100., 720.);
    const PAGE: (f32, f32) = (800., 200.);
    const RESULT: (f32, f32) = (100., 165.);
    const BELOW_THE_RESULTS: (f32, f32) = (100., 500.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, search_store);
    with_app_keys(&mut app);
    let window = app.window;
    let state = |app: &mut Harnessed| {
        window
            .update(&mut app.cx, |workspace, window, cx| {
                let found = workspace.found().map(|found| found.len());
                (workspace.search_focused(window, cx), found)
            })
            .unwrap()
    };
    let search = |app: &mut Harnessed| {
        app.press("cmd-k L a n t e r n");
        app.cx.advance_clock(Duration::from_millis(100));
        app.wait_until("the messages are read", |cx| {
            !window.read(cx).is_reading_messages()
        });
        app.cx.capture_screenshot(window.into()).unwrap();
        assert_eq!(state(app), (true, Some(3)));
    };

    app.press("cmd-k");
    app.cx.capture_screenshot(window.into()).unwrap();
    app.click(PAGE.0, PAGE.1);
    assert_eq!(state(&mut app), (false, None), "an empty field lets go too");
    app.press("o k");
    let home = app.home();
    app.cx.update(|cx| {
        let input = home.read(cx).input();
        assert_eq!(input.read(cx).text(cx), "ok", "the composer has focus");
    });

    for (x, y) in [PAGE, BELOW_THE_RESULTS] {
        search(&mut app);
        app.click(x, y);
        assert_eq!(state(&mut app), (false, None));
    }

    search(&mut app);
    app.click(RESULT.0, RESULT.1);
    assert!(app.active().is_some(), "a result still opens");
    assert_eq!(
        state(&mut app),
        (false, Some(3)),
        "the results stay to try another"
    );
}

#[test]
fn the_empty_parts_of_the_sidebar_move_the_window() {
    const SIZE: (f32, f32) = (1100., 720.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, search_store);
    with_app_keys(&mut app);
    app.save_snapshot("sidebar-empty-space.png", SIZE);
    let moves = |app: &mut Harnessed, x: f32, y: f32| {
        let before = crate::ui::window_moves();
        app.click(x, y);
        crate::ui::window_moves() - before
    };
    for (part, x, y) in [
        ("the title", 180., 24.),
        ("below the chats", 130., 450.),
        ("beside the bottom buttons", 220., 695.),
    ] {
        assert_eq!(moves(&mut app, x, y), 1, "{part}");
    }
    for (part, x, y) in [
        ("the search's icon", 24., 104.),
        ("the search's text", 100., 104.),
        ("a chat", 100., 165.),
        ("new chat", 100., 66.),
    ] {
        assert_eq!(moves(&mut app, x, y), 0, "{part}");
    }
}

#[test]
fn searching_with_the_sidebar_hidden_slides_it_out() {
    use crate::workspace::Peek;

    const SIZE: (f32, f32) = (1100., 720.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, search_store);
    with_app_keys(&mut app);
    let window = app.window;
    let peek = |app: &mut Harnessed| app.cx.update(|cx| window.read(cx).peek());
    let focused = |app: &mut Harnessed| {
        window
            .update(&mut app.cx, |workspace, window, cx| {
                workspace.search_focused(window, cx)
            })
            .unwrap()
    };
    let point = |x: f32| MouseMoveEvent {
        position: gpui::point(px(x), px(300.)),
        pressed_button: None,
        modifiers: Modifiers::default(),
    };
    let wait = |app: &mut Harnessed| {
        app.cx.advance_clock(Duration::from_millis(160));
        app.cx.run_until_parked();
        app.cx.advance_clock(Duration::from_millis(160));
        app.cx.run_until_parked();
        app.cx.capture_screenshot(window.into()).unwrap();
        app.cx.run_until_parked();
    };

    app.press("cmd-s");
    app.mouse(point(700.));
    app.press("cmd-k");
    assert_eq!(peek(&mut app), Peek::Open);
    assert!(focused(&mut app));
    app.press("f e s t");
    app.mouse(point(720.));
    wait(&mut app);
    assert_eq!(peek(&mut app), Peek::Open, "it stays while searching");
    app.cx.update(|cx| cx.refresh_windows());
    app.save_snapshot("search-peek.png", SIZE);

    app.press("enter");
    app.cx.capture_screenshot(window.into()).unwrap();
    wait(&mut app);
    assert_eq!(peek(&mut app), Peek::Closed, "opening a chat puts it away");
    assert!(app.active().is_some());

    app.press("cmd-k");
    app.cx.capture_screenshot(window.into()).unwrap();
    app.press("cmd-s cmd-s");
    app.cx.capture_screenshot(window.into()).unwrap();
    app.cx.run_until_parked();
    assert!(
        !focused(&mut app),
        "a hidden field does not keep the keyboard"
    );
}

fn with_app_keys(app: &mut Harnessed) {
    let workspace = app
        .window
        .update(&mut app.cx, |_, _, cx| cx.weak_entity())
        .unwrap();
    let window = app.window.into();
    app.cx.update(|cx| {
        crate::bind_keys(cx);
        crate::handle_workspace_actions(workspace, window, cx);
    });
}

fn open_terminal(app: &mut Harnessed) -> Entity<crate::terminal_view::TerminalView> {
    app.press("cmd-j");
    let window = app.window;
    let (panel, open) = app
        .cx
        .update(|cx| window.read(cx).active_panel())
        .expect("a chat is open");
    assert!(open, "Cmd+J opens the panel");
    app.press("t");
    let terminal = app
        .cx
        .update(|cx| panel.read(cx).terminal())
        .expect("T starts a terminal");
    app.wait_until("the shell prints its greeting", |cx| {
        terminal
            .read(cx)
            .terminal()
            .text()
            .contains("hello from the shell")
    });
    terminal
}

#[test]
fn the_panel_opens_a_terminal_beside_the_chat_and_takes_the_keyboard() {
    const SIZE: (f32, f32) = (1280., 720.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |_| {});
    with_app_keys(&mut app);
    let (thread, view) = app.start_chat("Show me the demo");
    app.wait_until("the approval request opens", |cx| {
        !thread.read(cx).state().transcript().requests().is_empty()
    });

    app.press("cmd-j");
    app.save_snapshot("panel.png", SIZE);
    app.press("cmd-j");
    app.cx.update(|cx| {
        assert!(
            view.read(cx).input_text(cx).is_empty(),
            "T is not typed anywhere while the panel is closed"
        )
    });

    let terminal = open_terminal(&mut app);
    app.press("e c h o space h i enter");
    app.wait_until("cat echoes the line back", |cx| {
        terminal
            .read(cx)
            .terminal()
            .text()
            .contains("echo hi\necho hi")
    });
    app.cx.update(|cx| {
        assert!(
            view.read(cx).input_text(cx).is_empty(),
            "keys typed into the terminal stay out of the composer"
        )
    });
    app.save_snapshot("terminal.png", SIZE);
    app.cx
        .update(|cx| crate::ui::apply_theme(crate::theme::Scheme::Light, cx));
    app.cx.run_until_parked();
    app.cx.capture_screenshot(app.window.into()).unwrap();
    app.save_snapshot("terminal-light.png", SIZE);
    app.cx
        .update(|cx| crate::ui::apply_theme(crate::theme::Scheme::Dark, cx));

    app.press("ctrl-d");
    let window = app.window;
    app.wait_until(
        "the shell exits and the panel offers a terminal again",
        |cx| {
            let (panel, _) = window.read(cx).active_panel().unwrap();
            panel.read(cx).terminal().is_none()
        },
    );

    app.press("cmd-j");
    app.press("o k");
    app.cx.update(|cx| {
        assert_eq!(
            view.read(cx).input_text(cx),
            "ok",
            "closing the panel gives the composer the keyboard"
        )
    });
}

#[test]
fn tab_goes_to_the_shell_and_leaves_the_keyboard_in_the_terminal() {
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), (1280., 720.), |_| {});
    with_app_keys(&mut app);
    app.start_chat("Show me the demo");
    let terminal = open_terminal(&mut app);

    app.press("a tab b shift-tab c enter");
    app.wait_until("the shell echoes both", |cx| {
        let text = terminal.read(cx).terminal().text();
        text.contains("a       b^[[Zc")
    });
}

#[test]
fn the_keyboard_stays_in_an_open_dialog() {
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), (1100., 720.), |_| {});
    with_app_keys(&mut app);
    let (_, view) = app.start_chat("hi");
    let window = app.window;
    let dialog = |app: &mut Harnessed| app.cx.update(|cx| window.read(cx).dialog());
    let typed_behind =
        |app: &mut Harnessed| app.cx.update(|cx| view.read(cx).input_text(cx).to_string());

    for leave in ["tab tab tab", "shift-tab shift-tab", "cmd-n", "cmd-j"] {
        window
            .update(&mut app.cx, |workspace, window, cx| {
                workspace.open_settings(window, cx)
            })
            .unwrap();
        app.cx.run_until_parked();
        app.press(leave);
        app.press("x");
        assert!(app.active().is_some(), "{leave} leaves the chat on screen");
        assert_eq!(typed_behind(&mut app), "", "after {leave}");
        assert_eq!(dialog(&mut app), Some(Dialog::Settings));
        app.press("escape");
        assert_eq!(dialog(&mut app), None, "Escape still works after {leave}");
    }

    let id = app.cx.update(|cx| window.read(cx).threads()[0].id.clone());
    window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.ask_to_delete(id, window, cx)
        })
        .unwrap();
    app.press("tab tab x");
    assert_eq!(typed_behind(&mut app), "", "after a question");
    app.press("escape");
    app.cx
        .update(|cx| assert!(!window.read(cx).asking_to_delete()));
}

#[test]
fn the_control_with_the_keyboard_has_a_border_and_a_pressed_one_has_none() {
    const SIZE: (f32, f32) = (1100., 720.);
    const DELETE_QUESTION: (Range<u32>, Range<u32>) = (380..720, 270..450);
    for (scheme, name) in [
        (crate::theme::Scheme::Dark, "dark"),
        (crate::theme::Scheme::Light, "light"),
    ] {
        let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |store| {
            for (age, title) in [(2, "Map the coast"), (1, "Pack the sledge")] {
                let mut meta = ThreadMeta::new(
                    ThreadId::generate(),
                    title,
                    HarnessId::new(ReplayHarness::ID),
                    "/tmp/polar-focus".into(),
                );
                meta.updated_at = age;
                store.save_meta(&meta).unwrap();
            }
        });
        with_app_keys(&mut app);
        app.cx.update(|cx| crate::ui::apply_theme(scheme, cx));
        app.press("tab");
        app.save_snapshot(&format!("focus-attach-{name}.png"), SIZE);
        app.press("tab tab");
        app.save_snapshot(&format!("focus-send-{name}.png"), SIZE);
        app.press("tab");
        app.save_snapshot(&format!("focus-picker-{name}.png"), SIZE);
        app.press("tab tab tab tab tab tab tab");
        app.save_snapshot(&format!("focus-row-{name}.png"), SIZE);

        let accent = crate::theme::accent();
        let id = app
            .cx
            .update(|cx| app.window.read(cx).threads()[0].id.clone());
        app.window
            .update(&mut app.cx, |workspace, window, cx| {
                workspace.ask_to_delete(id, window, cx);
            })
            .unwrap();
        app.cx.run_until_parked();
        let (across, down) = DELETE_QUESTION;
        assert!(!app.shows(accent, across.clone(), down.clone()));
        app.press("tab");
        app.save_snapshot(&format!("focus-question-{name}.png"), SIZE);
        assert!(app.shows(accent, across, down));
    }
}

#[test]
fn a_button_without_words_shows_its_name_under_the_pointer() {
    const SIZE: (f32, f32) = (1100., 720.);
    const ATTACH: (f32, f32) = (414., 387.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |_| {});
    let below = |app: &mut Harnessed| app.shows(crate::theme::text(), 416..480, 406..424);
    assert!(!below(&mut app));
    app.mouse(MouseMoveEvent {
        position: point(px(ATTACH.0), px(ATTACH.1)),
        ..Default::default()
    });
    app.cx.advance_clock(Duration::from_secs(1));
    app.cx.run_until_parked();
    app.save_snapshot("tooltip-attach.png", SIZE);
    assert!(below(&mut app));
}

#[test]
fn a_selection_in_the_terminal_is_added_to_the_chat() {
    const SIZE: (f32, f32) = (1280., 720.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |_| {});
    with_app_keys(&mut app);
    let (thread, view) = app.start_chat("Show me the demo");
    app.wait_until("the approval request opens", |cx| {
        !thread.read(cx).state().transcript().requests().is_empty()
    });
    let terminal = open_terminal(&mut app);

    let at = |app: &mut Harnessed, column: u16, right_half: bool| {
        app.cx
            .update(|cx| terminal.read(cx).point_in_cell(column, 0, right_half))
    };
    let start = at(&mut app, 0, false);
    let end = at(&mut app, 4, true);
    let outside = gpui::point(end.x, px(SIZE.1 - 4.));
    app.mouse(MouseDownEvent {
        button: MouseButton::Left,
        position: start,
        modifiers: Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    });
    app.mouse(MouseMoveEvent {
        position: end,
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::default(),
    });
    app.mouse(MouseUpEvent {
        button: MouseButton::Left,
        position: end,
        modifiers: Modifiers::default(),
        click_count: 1,
    });
    app.mouse(MouseMoveEvent {
        position: outside,
        pressed_button: None,
        modifiers: Modifiers::default(),
    });
    app.cx.update(|cx| {
        assert_eq!(
            terminal.read(cx).terminal().selection_text().as_deref(),
            Some("hello")
        )
    });
    app.save_snapshot("terminal-selection.png", SIZE);

    app.press("cmd-l");
    app.cx.update(|cx| {
        assert_eq!(view.read(cx).input_text(cx), "```\nhello\n```\n");
        assert_eq!(
            terminal.read(cx).terminal().selection_text(),
            None,
            "the selection is spent"
        );
    });
    app.press("w h y ?");
    app.cx.update(|cx| {
        assert_eq!(
            view.read(cx).input_text(cx),
            "```\nhello\n```\nwhy?",
            "the composer has the keyboard after adding"
        )
    });
}

#[test]
fn the_panel_width_is_dragged_and_saved() {
    const SIZE: (f32, f32) = (1280., 720.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |_| {});
    with_app_keys(&mut app);
    app.start_chat("Show me the demo");
    app.press("cmd-j");
    let window = app.window;
    let width = |app: &mut Harnessed| app.cx.update(|cx| window.read(cx).panel_width());
    let edge = SIZE.0 - width(&mut app) + 2.;
    let y = px(400.);
    app.mouse(MouseDownEvent {
        button: MouseButton::Left,
        position: gpui::point(px(edge), y),
        modifiers: Modifiers::default(),
        click_count: 1,
        first_mouse: false,
    });
    app.mouse(MouseMoveEvent {
        position: gpui::point(px(SIZE.0 - 600.), y),
        pressed_button: Some(MouseButton::Left),
        modifiers: Modifiers::default(),
    });
    app.mouse(MouseUpEvent {
        button: MouseButton::Left,
        position: gpui::point(px(SIZE.0 - 600.), y),
        modifiers: Modifiers::default(),
        click_count: 1,
    });
    assert_eq!(width(&mut app), 600.);
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(app._data.path().join("settings.json")).unwrap())
            .unwrap();
    assert_eq!(saved["panel_width"], serde_json::json!(600.0));
}

#[test]
fn the_panel_holds_a_terminal_and_a_browser_in_tabs() {
    const SIZE: (f32, f32) = (1280., 720.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |_| {});
    with_app_keys(&mut app);
    let (thread, view) = app.start_chat("Show me the demo");
    app.wait_until("the approval request opens", |cx| {
        !thread.read(cx).state().transcript().requests().is_empty()
    });
    open_terminal(&mut app);

    let window = app.window;
    let panel = app
        .cx
        .update(|cx| window.read(cx).active_panel())
        .unwrap()
        .0;
    app.window
        .update(&mut app.cx, |_, window, cx| {
            panel.update(cx, |panel, cx| panel.show_picker(window, cx))
        })
        .unwrap();
    app.press("b");
    app.cx.update(|cx| {
        let panel = panel.read(cx);
        assert_eq!(
            panel.tab_count(),
            2,
            "the terminal stays open beside the browser"
        );
        assert!(panel.browser().is_some(), "B opens a browser tab");
    });
    app.save_snapshot("panel-tabs.png", SIZE);

    app.window
        .update(&mut app.cx, |_, window, cx| {
            panel.update(cx, |panel, cx| panel.activate(0, window, cx))
        })
        .unwrap();
    let terminal = app
        .cx
        .update(|cx| panel.read(cx).terminal())
        .expect("the first tab is the terminal");
    app.press("o k enter");
    app.wait_until("the terminal takes the keys again", |cx| {
        terminal.read(cx).terminal().text().contains("ok\nok")
    });
    app.cx
        .update(|cx| assert!(view.read(cx).input_text(cx).is_empty()));

    app.window
        .update(&mut app.cx, |_, window, cx| {
            panel.update(cx, |panel, cx| panel.close(1, window, cx))
        })
        .unwrap();
    app.cx.update(|cx| {
        let panel = panel.read(cx);
        assert_eq!(panel.tab_count(), 1);
        assert!(
            panel.terminal().is_some(),
            "closing the browser leaves the terminal"
        );
    });
}

struct Toolbox {
    _sockets: tempfile::TempDir,
    socket: PathBuf,
    chat: ThreadId,
    token: String,
}

impl Toolbox {
    fn of(server: polar_core::ToolServer, sockets: tempfile::TempDir, chat: ThreadId) -> Self {
        let after = |flag: &str| {
            let at = server.args.iter().position(|arg| arg == flag).unwrap();
            server.args[at + 1].clone()
        };
        Self {
            _sockets: sockets,
            socket: after("--socket").into(),
            token: after("--token"),
            chat,
        }
    }

    fn call(
        &self,
        app: &mut Harnessed,
        tool: &str,
        arguments: serde_json::Value,
    ) -> polar_mcp::ToolOutput {
        let request = polar_mcp::Request {
            chat: self.chat.to_string(),
            token: self.token.clone(),
            tool: tool.to_owned(),
            arguments,
        };
        let socket = self.socket.clone();
        let asking = thread::spawn(move || polar_mcp::call(&socket, &request).unwrap());
        app.wait_until("the tool call is answered", |_| asking.is_finished());
        asking.join().unwrap()
    }

    fn open_file(&self, app: &mut Harnessed, arguments: serde_json::Value) -> (bool, String) {
        let output = self.call(app, "file_open", arguments);
        (output.is_error, text_of(&output))
    }
}

fn text_of(output: &polar_mcp::ToolOutput) -> String {
    match output.content.as_slice() {
        [polar_mcp::Content::Text { text }] => text.clone(),
        content => panic!("one text answer, not {content:?}"),
    }
}

fn open_chat_with_tools(window_size: (f32, f32)) -> (Harnessed, Toolbox) {
    let sockets = tempfile::tempdir().unwrap();
    let socket = sockets.path().join("tools.sock");
    let tools = polar_engine::AppTools::start_at(socket.clone(), "/Applications/Polar Code".into())
        .unwrap();
    let mut app = open_workspace_changed(
        vec![Arc::new(ReplayHarness::demo(Duration::ZERO))],
        window_size,
        |_| {},
        |options| options.app_tools = Some(tools),
    );
    app.work_in_the_base_folder();
    let (thread, _) = app.start_chat("Show me the demo");
    let chat = app
        .cx
        .update(|cx| thread.read(cx).state().meta().id.clone());
    let server = app
        .window
        .update(&mut app.cx, |workspace, _, _| {
            workspace.tool_server_for(&chat)
        })
        .unwrap()
        .expect("an open chat is offered the tools");
    assert_eq!(server.command, PathBuf::from("/Applications/Polar Code"));
    let token = server.args.iter().position(|arg| arg == "--token").unwrap() + 1;
    let toolbox = Toolbox {
        _sockets: sockets,
        socket,
        chat,
        token: server.args[token].clone(),
    };
    (app, toolbox)
}

fn panel_of(app: &mut Harnessed) -> (Entity<crate::panel::Panel>, bool) {
    let window = app.window;
    app.cx
        .update(|cx| window.read(cx).active_panel())
        .expect("a chat is open")
}

fn file_of(app: &mut Harnessed) -> Entity<crate::file_view::FileView> {
    let (panel, open) = panel_of(app);
    assert!(open, "the panel is open");
    app.cx
        .update(|cx| panel.read(cx).file())
        .expect("a file is in front")
}

fn document_of(app: &mut Harnessed) -> Entity<crate::ui::Document> {
    let file = file_of(app);
    app.wait_until("the file is read", |cx| file.read(cx).document().is_some());
    app.cx.update(|cx| file.read(cx).document()).unwrap()
}

fn source_of(app: &mut Harnessed) -> Entity<crate::ui::SourceView> {
    let file = file_of(app);
    app.wait_until("the file is read", |cx| file.read(cx).source().is_some());
    app.cx.update(|cx| file.read(cx).source()).unwrap()
}

#[test]
fn an_agent_reaches_its_own_chats_browser_through_the_tool_socket() {
    let (mut app, toolbox) = open_chat_with_tools((1280., 720.));
    let stranger = Toolbox {
        _sockets: tempfile::tempdir().unwrap(),
        socket: toolbox.socket.clone(),
        chat: toolbox.chat.clone(),
        token: "not-the-token".into(),
    };
    for tool in ["browser_snapshot", "file_open"] {
        let refused = stranger.call(&mut app, tool, serde_json::json!({"path": "report.md"}));
        assert!(refused.is_error);
        assert_eq!(
            text_of(&refused),
            "The request did not carry this chat's token."
        );
    }
    assert!(!panel_of(&mut app).1, "a refused call opens nothing");

    let answered = toolbox.call(&mut app, "browser_snapshot", serde_json::json!({}));
    assert!(answered.is_error, "the off-screen window has no web view");
    let text = text_of(&answered);
    assert!(text.contains("The browser could not start"), "{text}");
    let (panel, open) = panel_of(&mut app);
    assert!(open, "the agent's call shows the panel");
    app.cx.update(|cx| {
        assert!(
            panel.read(cx).browser().is_some(),
            "with a browser tab in it"
        );
    });
}

const REPORT: &str = include_str!("../../../fixtures/report.md");

#[test]
fn an_agent_shows_a_file_beside_its_chat_and_it_follows_the_file() {
    const SIZE: (f32, f32) = (1280., 720.);
    let (mut app, toolbox) = open_chat_with_tools(SIZE);
    with_app_keys(&mut app);
    let (_, view) = app.active().unwrap();

    let (is_error, answer) = toolbox.open_file(&mut app, serde_json::json!({"path": "report.md"}));
    assert!(is_error);
    assert!(
        answer.ends_with("report.md was not opened. There is no file here."),
        "{answer}"
    );
    assert!(
        !panel_of(&mut app).1,
        "a file that is not there opens nothing"
    );

    let report = app.write_file("workspace/report.md", REPORT.as_bytes());
    let (is_error, answer) = toolbox.open_file(&mut app, serde_json::json!({"path": "report.md"}));
    assert!(!is_error, "{answer}");
    assert!(
        answer.ends_with("report.md is open in the panel beside the chat."),
        "{answer}"
    );
    let document = document_of(&mut app);
    app.save_snapshot("file.png", SIZE);
    app.press("o k");
    app.cx.update(|cx| {
        assert_eq!(
            view.read(cx).input_text(cx),
            "ok",
            "the composer keeps the keyboard"
        );
    });
    app.mouse(gpui::ScrollEvent {
        position: point(px(1000.), px(400.)),
        delta: ScrollDelta::Pixels(point(px(0.), px(-900.))),
        ..Default::default()
    });
    app.save_snapshot("file-scrolled.png", SIZE);
    let place = |app: &mut Harnessed| app.cx.update(|cx| document.read(cx).scroll_top(cx));
    let before = place(&mut app);
    assert!(before.item_ix > 0, "the wheel scrolls the report");

    let edited = REPORT.replace(
        "## How to check it",
        "Written a moment later.\n\n## How to check it",
    );
    std::fs::write(&report, edited).unwrap();
    app.cx.advance_clock(crate::file_view::LOOK_AGAIN);
    app.wait_until("the change is shown", |cx| {
        document
            .read(cx)
            .text(cx)
            .contains("Written a moment later.")
    });
    app.cx.capture_screenshot(app.window.into()).unwrap();
    let after = place(&mut app);
    assert_eq!(
        (after.item_ix, after.offset_in_item),
        (before.item_ix, before.offset_in_item),
        "the reader keeps the place"
    );

    let (panel, _) = panel_of(&mut app);
    toolbox.open_file(&mut app, serde_json::json!({"path": report}));
    app.cx.update(|cx| {
        assert_eq!(panel.read(cx).tab_count(), 1, "a file has one tab");
    });

    std::fs::remove_file(&report).unwrap();
    app.cx.advance_clock(crate::file_view::LOOK_AGAIN);
    let file = file_of(&mut app);
    app.wait_until("the file is reported gone", |cx| {
        file.read(cx).problem().is_some()
    });
    app.save_snapshot("file-gone.png", SIZE);
    std::fs::write(&report, REPORT).unwrap();
    app.cx.advance_clock(crate::file_view::LOOK_AGAIN);
    document_of(&mut app);
}

#[test]
fn an_agent_does_not_take_the_tab_the_user_types_in() {
    const SIZE: (f32, f32) = (1280., 720.);
    let (mut app, toolbox) = open_chat_with_tools(SIZE);
    with_app_keys(&mut app);
    open_terminal(&mut app);
    app.write_file("workspace/report.md", REPORT.as_bytes());

    let (is_error, answer) = toolbox.open_file(&mut app, serde_json::json!({"path": "report.md"}));
    assert!(!is_error, "{answer}");
    assert!(
        answer.ends_with("behind the one the user is typing in."),
        "{answer}"
    );
    let (panel, _) = panel_of(&mut app);
    app.cx.update(|cx| {
        let panel = panel.read(cx);
        assert_eq!(panel.tab_count(), 2);
        assert!(panel.terminal().is_some(), "the terminal stays in front");
    });
    app.save_snapshot("file-behind.png", SIZE);
}

#[test]
fn a_picture_is_shown_and_a_file_of_another_kind_is_refused() {
    const SIZE: (f32, f32) = (1280., 720.);
    let (mut app, toolbox) = open_chat_with_tools(SIZE);
    app.write_file("workspace/data.bin", &[0, 1, 2, 3]);
    let (is_error, answer) = toolbox.open_file(&mut app, serde_json::json!({"path": "data.bin"}));
    assert!(is_error);
    assert!(
        answer.ends_with("This file is neither text nor an image."),
        "{answer}"
    );

    app.write_file("workspace/polar bear.png", PICTURE);
    let (is_error, answer) =
        toolbox.open_file(&mut app, serde_json::json!({"path": "polar bear.png"}));
    assert!(!is_error, "{answer}");
    let file = file_of(&mut app);
    app.wait_until("the picture is read", |cx| file.read(cx).can_add_to_chat());
    app.save_snapshot("file-picture.png", SIZE);

    app.write_file("workspace/report.md", REPORT.as_bytes());
    toolbox.open_file(&mut app, serde_json::json!({"path": "report.md"}));
    document_of(&mut app);
    app.cx
        .update(|cx| crate::ui::apply_theme(crate::theme::Scheme::Light, cx));
    app.cx.run_until_parked();
    app.cx.capture_screenshot(app.window.into()).unwrap();
    app.save_snapshot("file-light.png", SIZE);
}

#[test]
fn a_file_opens_at_a_line_and_its_text_is_added_to_the_chat() {
    const SIZE: (f32, f32) = (1280., 720.);
    let (mut app, toolbox) = open_chat_with_tools(SIZE);
    with_app_keys(&mut app);
    let (_, view) = app.active().unwrap();
    let code: String = (1..=400)
        .map(|line| format!("fn step_{line}() {{}}\n"))
        .collect();
    app.write_file("workspace/steps.rs", code.as_bytes());
    app.write_file("workspace/report.md", REPORT.as_bytes());

    toolbox.open_file(
        &mut app,
        serde_json::json!({"path": "steps.rs", "line": 200}),
    );
    let source = source_of(&mut app);
    for _ in 0..4 {
        app.cx.capture_screenshot(app.window.into()).unwrap();
        app.cx.run_until_parked();
    }
    app.save_snapshot("file-source.png", SIZE);
    app.cx.update(|cx| {
        assert_eq!(source.read(cx).selection(cx), "fn step_200() {}");
    });
    app.cx.update(|cx| {
        let visible = source.read(cx).visible_lines(cx).unwrap();
        let above = 199 - visible.start;
        assert!(
            (5..30).contains(&above) && visible.end > 210,
            "line 200 has lines around it in {visible:?}"
        );
    });
    let (panel, _) = panel_of(&mut app);
    app.window
        .update(&mut app.cx, |_, window, cx| {
            panel.update(cx, |panel, cx| panel.focus(window, cx))
        })
        .unwrap();
    app.cx.run_until_parked();
    app.press("x cmd-l");
    app.cx.update(|cx| {
        assert_eq!(source.read(cx).text(cx), code, "a file is only read");
        assert_eq!(
            view.read(cx).input_text(cx),
            "From `steps.rs`:\n\n```\nfn step_200() {}\n```\n"
        );
    });

    toolbox.open_file(&mut app, serde_json::json!({"path": "report.md"}));
    let document = document_of(&mut app);
    app.window
        .update(&mut app.cx, |_, window, cx| {
            panel.update(cx, |panel, cx| panel.focus(window, cx))
        })
        .unwrap();
    app.press("cmd-l");
    app.cx.update(|cx| {
        assert!(
            view.read(cx).input_text(cx).ends_with("`report.md`\n"),
            "with nothing selected the file is named"
        );
        document.update(cx, |document, cx| document.select_all(cx));
    });
    app.window
        .update(&mut app.cx, |_, window, cx| {
            panel.update(cx, |panel, cx| panel.focus(window, cx))
        })
        .unwrap();
    app.press("cmd-l");
    app.cx.update(|cx| {
        let text = view.read(cx).input_text(cx);
        assert!(text.contains("From `report.md`:\n\n> "), "{text}");
    });
}

fn a_finished_turn(items: &[serde_json::Value]) -> ReplayHarness {
    let mut script = vec![serde_json::json!({"type": "turn_started"}).to_string()];
    script.extend(
        items
            .iter()
            .map(|item| serde_json::json!({"type": "item_completed", "item": item}).to_string()),
    );
    script.push(
        serde_json::json!({"type": "turn_ended", "outcome": {"status": "completed"}}).to_string(),
    );
    ReplayHarness::from_jsonl(&script.join("\n"), Duration::ZERO).unwrap()
}

#[test]
fn files_a_chat_names_or_changed_open_in_the_panel() {
    const SIZE: (f32, f32) = (1280., 720.);
    let edit = serde_json::json!({
        "id": "edit", "kind": "tool_call", "name": "Write", "input": "docs/report.md",
        "output": "Done", "status": "succeeded",
        "changes": [{"path": "docs/report.md", "diff": "@@ -0,0 +1 @@\n+# Report"}],
    });
    let gone = serde_json::json!({
        "id": "gone", "kind": "tool_call", "name": "Write", "input": "docs/gone.md",
        "output": "Done", "status": "succeeded",
        "changes": [{"path": "docs/gone.md", "diff": "@@ -0,0 +1 @@\n+# Gone"}],
    });
    let reply = serde_json::json!({
        "id": "reply", "kind": "assistant_message",
        "text": "`docs/report.md` has the details, and `docs/missing.md` does not exist.\n\n[The code](src/steps.rs#L30) is [on the web](https://example.com) too.",
    });
    let mut app = open_workspace(a_finished_turn(&[edit, gone, reply]), SIZE, |_| {});
    with_app_keys(&mut app);
    for folder in ["workspace/docs", "workspace/src"] {
        std::fs::create_dir_all(app._data.path().join(folder)).unwrap();
    }
    app.write_file("workspace/docs/report.md", REPORT.as_bytes());
    let code: String = (1..=60)
        .map(|line| format!("fn step_{line}() {{}}\n"))
        .collect();
    app.write_file("workspace/src/steps.rs", code.as_bytes());
    app.work_in_the_base_folder();
    let (thread, view) = app.start_chat("write the report");
    app.wait_until("the turn ends", |cx| {
        !thread.read(cx).state().transcript().is_turn_active()
    });
    app.save_snapshot("file-links.png", SIZE);

    let shown = |app: &mut Harnessed| {
        let file = file_of(app);
        app.cx.update(|cx| file.read(cx).label().to_string())
    };
    app.click(463., 192.);
    assert_eq!(shown(&mut app), "report.md");
    document_of(&mut app);
    app.press("cmd-l");
    app.cx.update(|cx| {
        assert_eq!(
            view.read(cx).input_text(cx),
            "`docs/report.md`\n",
            "the opened file has the keyboard"
        );
    });
    app.click(341., 246.);
    assert_eq!(shown(&mut app), "steps.rs");
    let source = source_of(&mut app);
    for _ in 0..4 {
        app.cx.capture_screenshot(app.window.into()).unwrap();
        app.cx.run_until_parked();
    }
    app.save_snapshot("file-from-link.png", SIZE);
    app.cx.update(|cx| {
        assert_eq!(source.read(cx).selection(cx), "fn step_30() {}");
    });

    let (panel, _) = panel_of(&mut app);
    app.window
        .update(&mut app.cx, |_, window, cx| {
            panel.update(cx, |panel, cx| panel.show_picker(window, cx))
        })
        .unwrap();
    app.save_snapshot("panel-changed-files.png", SIZE);
    app.click(930., 576.);
    assert_eq!(shown(&mut app), "report.md");
    app.cx
        .update(|cx| assert_eq!(panel.read(cx).tab_count(), 2, "its tab is used again"));

    app.cx
        .update(|cx| view.update(cx, |view, cx| view.open_everything(cx)));
    app.cx.run_until_parked();
    app.save_snapshot("file-step.png", SIZE);
}

#[test]
fn a_sent_message_is_copied_and_edited_from_the_menu_under_it() {
    const SIZE: (f32, f32) = (1100., 720.);
    const RIGHT: f32 = 1034.;
    const ACTIONS_Y: f32 = 126.;
    const COPY_X: f32 = RIGHT - 40.;
    const EDIT_X: f32 = RIGHT - 12.;
    const FIRST: &str = "run the app so i can test dragging";

    let script = [
        r#"{"type":"turn_started"}"#,
        r#"{"type":"item_completed","item":{"id":"m","kind":"assistant_message","text":"Done."}}"#,
        r#"{"type":"turn_ended","outcome":{"status":"completed"}}"#,
    ]
    .join("\n");
    let harness = ReplayHarness::from_jsonl(&script, Duration::ZERO).unwrap();
    let mut app = open_workspace(harness, SIZE, |_| {});
    with_app_keys(&mut app);
    let (thread, view) = app.start_chat(FIRST);
    let settled = |app: &mut Harnessed| {
        app.wait_until("the turn ends", |cx| {
            !thread.read(cx).state().transcript().is_turn_active()
        });
    };
    settled(&mut app);
    let submit = |app: &mut Harnessed, text: &str| {
        app.window
            .update(&mut app.cx, |_, window, cx| {
                view.update(cx, |view, cx| view.type_and_submit(text, window, cx));
            })
            .unwrap();
    };
    submit(&mut app, "and then this");
    settled(&mut app);
    let said = |app: &mut Harnessed| -> Vec<String> {
        app.cx.update(|cx| {
            let runtime = thread.read(cx).state();
            let texts = runtime.transcript().items().iter();
            texts
                .filter_map(|item| match &item.kind {
                    ItemKind::UserMessage { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        })
    };
    let clipboard = |app: &mut Harnessed| {
        app.cx
            .update(|cx| cx.read_from_clipboard().and_then(|item| item.text()))
    };
    let point_at = |app: &mut Harnessed, x: f32, y: f32| {
        app.mouse(MouseMoveEvent {
            position: point(px(x), px(y)),
            ..Default::default()
        });
    };
    let window = app.window;
    let asking = |app: &mut Harnessed| app.cx.update(|cx| window.read(cx).asking_to_edit());

    app.save_snapshot("message-at-rest.png", SIZE);
    point_at(&mut app, RIGHT - 60., 91.);
    app.save_snapshot("message-hover.png", SIZE);
    app.click(COPY_X, ACTIONS_Y);
    assert_eq!(clipboard(&mut app).as_deref(), Some(FIRST));
    app.save_snapshot("message-copied.png", SIZE);
    app.cx.advance_clock(Duration::from_secs(3));

    app.click(EDIT_X, ACTIONS_Y);
    assert!(asking(&mut app));
    app.save_snapshot("edit-prompt.png", SIZE);
    app.press("escape");
    assert!(!asking(&mut app));
    assert_eq!(said(&mut app), [FIRST, "and then this"]);

    let second = app.cx.update(|cx| {
        let runtime = thread.read(cx).state();
        let items = runtime.transcript().items();
        items[3].id.clone()
    });
    app.window
        .update(&mut app.cx, |_, window, cx| {
            view.update(cx, |view, cx| view.edit(&second, window, cx));
        })
        .unwrap();
    assert_eq!(said(&mut app), [FIRST]);
    app.cx
        .update(|cx| assert_eq!(view.read(cx).input_text(cx), "and then this"));
    app.save_snapshot("message-back-in-composer.png", SIZE);

    point_at(&mut app, RIGHT - 60., 91.);
    app.click(EDIT_X, ACTIONS_Y);
    app.press("enter");
    assert_eq!(said(&mut app), Vec::<String>::new());
    app.cx.update(|cx| {
        assert_eq!(
            view.read(cx).input_text(cx),
            format!("and then this\n\n{FIRST}"),
            "what was typed is kept"
        );
    });
    app.press("! enter");
    settled(&mut app);
    assert_eq!(said(&mut app), [format!("and then this\n\n{FIRST}!")]);
    app.save_snapshot("message-edited.png", SIZE);
}

#[test]
fn a_reply_is_copied_and_dated_from_the_row_under_it() {
    const SIZE: (f32, f32) = (1100., 720.);
    const COPY: (f32, f32) = (324., 176.);
    const TIME: (f32, f32) = (367., 176.);
    const REPLY: &str = "`main` is now the **only** branch.";
    let day_ago = now_millis() - 24 * 60 * MINUTE;
    let time_id = format!(
        "{:08x}-{:04x}-7000-8000-000000000000",
        day_ago >> 16,
        day_ago & 0xffff
    );
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |store| {
        let id = ThreadId::generate();
        let harness = HarnessId::new(ReplayHarness::ID);
        let meta = ThreadMeta::new(id.clone(), "Branches", harness, "/tmp/branches".into());
        store.save_meta(&meta).unwrap();
        let said = ItemKind::UserMessage {
            text: "clean up the branches".into(),
            attachments: Vec::new(),
            sent_from: None,
            steered: false,
            origin: None,
        };
        let reply = ItemKind::AssistantMessage { text: REPLY.into() };
        for (id_of_item, kind) in [
            ("said", said),
            ("reply", reply),
            (&time_id, ItemKind::TurnTime { millis: 900 }),
        ] {
            let item = Item {
                id: id_of_item.into(),
                kind,
            };
            store.append_item(&id, &item).unwrap();
        }
    });
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            let id = workspace.threads()[0].id.clone();
            workspace.select(id, window, cx);
        })
        .unwrap();
    let point_at = |app: &mut Harnessed, x: f32, y: f32| {
        app.mouse(MouseMoveEvent {
            position: point(px(x), px(y)),
            ..Default::default()
        });
        app.cx.advance_clock(Duration::from_millis(600));
        app.cx.run_until_parked();
        app.cx.capture_screenshot(app.window.into()).unwrap();
    };

    let fill = crate::theme::text();
    let hint_under = |app: &mut Harnessed| app.shows(fill, 325..480, 194..214);

    app.save_snapshot("reply-at-rest.png", SIZE);
    let ink = crate::theme::muted();
    assert!(!app.shows(ink, 316..400, 166..186), "the row is hidden");
    point_at(&mut app, 500., 151.);
    app.save_snapshot("reply-hover.png", SIZE);
    assert!(app.shows(ink, 316..334, 166..186), "copy is shown");
    assert!(app.shows(ink, 338..400, 166..186), "the time is shown");
    assert!(!hint_under(&mut app));

    point_at(&mut app, TIME.0, TIME.1);
    app.save_snapshot("reply-time-hint.png", SIZE);
    assert!(hint_under(&mut app), "the time says exactly when");

    point_at(&mut app, 500., 151.);
    point_at(&mut app, COPY.0, COPY.1);
    app.save_snapshot("reply-copy-hint.png", SIZE);
    assert!(hint_under(&mut app), "copy says what it does");
    app.click(COPY.0, COPY.1);
    let copied = app
        .cx
        .update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_deref(), Some(REPLY));
    app.save_snapshot("reply-copied.png", SIZE);
}

#[test]
fn each_block_of_code_in_a_reply_has_its_own_copy_button() {
    const SIZE: (f32, f32) = (1100., 720.);
    const COPY_X: f32 = 1017.;
    const FIRST_Y: f32 = 193.;
    const SECOND_Y: f32 = 274.;

    let long = format!("cargo test {}", "--package polar-code ".repeat(8));
    let reply = format!(
        "Run it from the worktree:\n\n```sh\ncd ~/git/polar-code && cargo run\n```\n\nThen:\n\n```sh\n{long}\ngit status\n```\n\nThat is all."
    );
    let script = [
        r#"{"type":"turn_started"}"#.to_owned(),
        serde_json::json!({
            "type": "item_completed",
            "item": {"id": "m", "kind": "assistant_message", "text": reply},
        })
        .to_string(),
        r#"{"type":"turn_ended","outcome":{"status":"completed"}}"#.to_owned(),
    ]
    .join("\n");
    let harness = ReplayHarness::from_jsonl(&script, Duration::ZERO).unwrap();
    let mut app = open_workspace(harness, SIZE, |_| {});
    let (thread, _) = app.start_chat("how do i run it");
    app.wait_until("the turn ends", |cx| {
        !thread.read(cx).state().transcript().is_turn_active()
    });
    let clipboard = |app: &mut Harnessed| {
        app.cx
            .update(|cx| cx.read_from_clipboard().and_then(|item| item.text()))
    };

    app.save_snapshot("code-blocks.png", SIZE);
    app.click(COPY_X, FIRST_Y);
    assert_eq!(
        clipboard(&mut app).as_deref(),
        Some("cd ~/git/polar-code && cargo run")
    );
    app.save_snapshot("code-block-copied.png", SIZE);
    app.click(COPY_X, SECOND_Y);
    assert_eq!(clipboard(&mut app), Some(format!("{long}\ngit status")));
}

#[test]
fn dragging_over_a_sent_message_selects_its_text() {
    const SIZE: (f32, f32) = (1100., 504.);
    const RIGHT: f32 = 1044.;
    const TEXT_Y: f32 = 88.;
    const SAID: &str = "run the app so i can test dragging";
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |_| {});
    app.start_chat(SAID);
    let window = app.window;

    for (scheme, name) in [
        (crate::theme::Scheme::Dark, "message-selected.png"),
        (crate::theme::Scheme::Light, "message-selected-light.png"),
    ] {
        app.cx.update(|cx| {
            crate::ui::apply_theme(scheme, cx);
            cx.write_to_clipboard(ClipboardItem::new_string("nothing yet".into()));
        });
        app.cx.run_until_parked();
        app.cx.capture_screenshot(window.into()).unwrap();
        let mut mouse = |event: gpui::PlatformInput| {
            app.cx
                .update_window(window.into(), |_, window, cx| {
                    window.dispatch_event(event, cx);
                })
                .unwrap();
            app.cx.run_until_parked();
            app.cx.capture_screenshot(window.into()).unwrap()
        };
        let at = |left_of_edge: f32| point(px(RIGHT - left_of_edge), px(TEXT_Y));
        let drag = |left_of_edge: f32| MouseMoveEvent {
            position: at(left_of_edge),
            pressed_button: Some(MouseButton::Left),
            ..Default::default()
        };
        mouse(
            MouseDownEvent {
                button: MouseButton::Left,
                position: at(60.),
                click_count: 1,
                ..Default::default()
            }
            .to_platform_input(),
        );
        mouse(drag(120.).to_platform_input());
        mouse(drag(190.).to_platform_input());
        let image = mouse(
            MouseUpEvent {
                button: MouseButton::Left,
                position: at(190.),
                click_count: 1,
                ..Default::default()
            }
            .to_platform_input(),
        );
        let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/snapshots");
        std::fs::create_dir_all(&folder).unwrap();
        image.save(folder.join(name)).unwrap();

        let copied = app
            .cx
            .update_window(window.into(), |_, window, cx| {
                window.dispatch_keystroke(Keystroke::parse("cmd-c").unwrap(), cx);
                cx.read_from_clipboard().and_then(|item| item.text())
            })
            .unwrap()
            .unwrap_or_default();
        assert!(
            copied.len() > 5 && copied.len() < SAID.len() && SAID.contains(&copied),
            "copied {copied:?}"
        );
    }
}

fn dictate(app: &mut Harnessed) -> polar_speech::Session {
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.toggle_dictation(window, cx)
        })
        .unwrap();
    app.cx.run_until_parked();
    app.microphone.session()
}

fn says(app: &mut Harnessed, session: &polar_speech::Session, events: &[polar_speech::Event]) {
    for event in events {
        session.send(event.clone());
    }
    app.cx.run_until_parked();
}

fn dictation_line(app: &mut Harnessed, input: &Entity<MessageInput>) -> Option<String> {
    app.cx.update(|cx| input.read(cx).dictation_text())
}

fn typed(app: &mut Harnessed, input: &Entity<MessageInput>) -> String {
    app.cx.update(|cx| input.read(cx).text(cx))
}

#[test]
fn what_is_dictated_shows_as_it_is_heard_and_lands_in_the_draft_or_is_sent() {
    use polar_speech::{Event, Stop};

    let size = (1100., 720.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), size, |_| {});
    let home = app.home();
    let input = app.cx.update(|cx| home.read(cx).input());

    let session = dictate(&mut app);
    assert_eq!(
        app.microphone.started.lock().unwrap()[0].1,
        ["GPUI", "jobradar"]
    );
    says(&mut app, &session, &[Event::Listening]);
    assert_eq!(
        dictation_line(&mut app, &input).unwrap(),
        "Listening. Return sends, Escape discards."
    );
    app.press("h i");
    says(
        &mut app,
        &session,
        &[Event::Heard("Fix the login bug in".into())],
    );
    app.save_snapshot("dictation.png", size);
    assert_eq!(typed(&mut app, &input), "hi");
    assert_eq!(session.stop(), None);

    dictate(&mut app);
    assert_eq!(session.stop(), Some(Stop::Finish));
    says(
        &mut app,
        &session,
        &[
            Event::Finishing,
            Event::Finished("Fix the login bug in jobradar.".into()),
        ],
    );
    assert_eq!(typed(&mut app, &input), "hi Fix the login bug in jobradar.");
    assert_eq!(dictation_line(&mut app, &input), None);
    assert!(app.active().is_none());

    let session = dictate(&mut app);
    says(&mut app, &session, &[Event::Listening]);
    app.press("enter");
    assert_eq!(session.stop(), Some(Stop::Finish));
    assert!(app.active().is_none());
    says(
        &mut app,
        &session,
        &[Event::Finished("Then test it.".into())],
    );
    let (thread, _) = app.active().expect("the message was sent");
    let sent = app
        .cx
        .update(|cx| thread.read(cx).state().transcript().items()[0].kind.clone());
    assert!(
        format!("{sent:?}").contains("hi Fix the login bug in jobradar. Then test it."),
        "{sent:?}"
    );
}

#[test]
fn dictation_is_discarded_by_escape_finished_by_leaving_and_says_what_went_wrong() {
    use polar_speech::{Event, Stop};

    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), (1100., 720.), |_| {});
    let (_, view) = app.start_chat("hello");
    let input = app.cx.update(|cx| view.read(cx).input());

    let session = dictate(&mut app);
    says(&mut app, &session, &[Event::Listening]);
    app.press("escape");
    assert_eq!(session.stop(), Some(Stop::Cancel));
    says(&mut app, &session, &[Event::Finished("too late".into())]);
    assert_eq!(typed(&mut app, &input), "");
    assert_eq!(dictation_line(&mut app, &input), None);

    let session = dictate(&mut app);
    says(&mut app, &session, &[Event::Listening]);
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.new_chat(window, cx)
        })
        .unwrap();
    assert_eq!(session.stop(), Some(Stop::Finish));
    says(&mut app, &session, &[Event::Finished("Look later".into())]);
    assert_eq!(typed(&mut app, &input), "Look later");

    let home = app.home();
    let input = app.cx.update(|cx| home.read(cx).input());
    let session = dictate(&mut app);
    says(
        &mut app,
        &session,
        &[Event::Downloading {
            received: 120_400_000,
            total: 731_357_568,
        }],
    );
    assert_eq!(
        dictation_line(&mut app, &input).unwrap(),
        "Downloading the speech model, this once: 120 of 731 MB"
    );
    says(&mut app, &session, &[Event::Downloaded]);
    assert_eq!(
        dictation_line(&mut app, &input).unwrap(),
        "The speech model is ready. Press the microphone to dictate."
    );

    let session = dictate(&mut app);
    says(
        &mut app,
        &session,
        &[Event::Failed("No microphone.".into())],
    );
    assert_eq!(dictation_line(&mut app, &input), None);
    let problem = app.cx.update(|cx| input.read(cx).problem());
    assert_eq!(problem.unwrap(), "No microphone.");
}

#[test]
fn dictation_words_are_edited_in_settings_and_used_at_once() {
    let size = (1100., 720.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), size, |_| {});
    let settings = app
        .window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.open_settings(window, cx);
            workspace.settings()
        })
        .unwrap();
    app.save_snapshot("settings-dictation.png", size);
    let words = app.cx.update(|cx| settings.read(cx).words_input());
    app.window
        .update(&mut app.cx, |_, window, cx| {
            words.update(cx, |words, cx| {
                words.append(", serde,, Better Auth", window, cx)
            })
        })
        .unwrap();
    app.cx.run_until_parked();
    let saved = std::fs::read_to_string(app._data.path().join("settings.json")).unwrap();
    let saved: serde_json::Value = serde_json::from_str(&saved).unwrap();
    assert_eq!(
        saved["dictation_words"],
        serde_json::json!(["GPUI", "serde", "Better Auth"])
    );
    app.press("escape");
    dictate(&mut app);
    assert_eq!(
        app.microphone.started.lock().unwrap()[0].1,
        ["GPUI", "serde", "Better Auth", "jobradar"]
    );
}

#[test]
fn the_quran_opens_beside_any_chat_and_keeps_its_place() {
    const SIZE: (f32, f32) = (1280., 720.);
    const PLACE: VerseKey = VerseKey {
        surah: 7,
        verse: 24,
    };
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |_| {});
    with_app_keys(&mut app);
    let window = app.window;
    let quran = |app: &mut Harnessed| app.cx.update(|cx| window.read(cx).open_quran());

    app.press("cmd-shift-r");
    let reader = quran(&mut app).expect("the Quran opens beside the home screen");
    app.wait_until("the Quran is open", |cx| reader.read(cx).is_open());
    app.save_snapshot("quran-home.png", SIZE);
    app.press("cmd-shift-r");
    assert!(quran(&mut app).is_none(), "the same keys close it");

    let (thread, view) = app.start_chat("Show me the demo");
    app.wait_until("the approval request opens", |cx| {
        !thread.read(cx).state().transcript().requests().is_empty()
    });
    let terminal = open_terminal(&mut app);
    app.press("cmd-shift-r");
    assert!(
        quran(&mut app) == Some(reader.clone()),
        "every chat shows the one reader"
    );
    app.press("x");
    app.cx.update(|cx| {
        assert!(view.read(cx).input_text(cx).is_empty());
        assert!(!terminal.read(cx).terminal().text().contains('x'));
    });
    app.save_snapshot("quran.png", SIZE);

    app.cx.update(|cx| {
        reader.update(cx, |reader, cx| reader.open_place(PLACE, cx));
        assert_eq!(reader.read(cx).place(), PLACE);
    });
    app.cx.run_until_parked();
    app.cx.advance_clock(Duration::from_secs(2));
    app.cx.run_until_parked();
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(app._data.path().join("settings.json")).unwrap())
            .unwrap();
    assert_eq!(saved["quran_verse"], "7:24");

    app.press("cmd-j");
    assert!(quran(&mut app).is_none(), "Cmd+J closes what is beside");
    let (_, panel_open) = app.cx.update(|cx| window.read(cx).active_panel()).unwrap();
    assert!(panel_open, "the chat's own panel is still there");
}

#[test]
fn the_quran_is_enlarged_from_the_side_and_goes_back_there() {
    const SIZE: (f32, f32) = (1280., 720.);
    const PLACE: VerseKey = VerseKey {
        surah: 7,
        verse: 24,
    };
    const ENLARGE: (f32, f32) = (1218., 24.);
    const SHRINK: (f32, f32) = (1046., 61.);
    let (mut app, reader) = open_quran_at(SIZE, crate::theme::Scheme::Dark, PLACE);
    let window = app.window;
    let is_large = |app: &mut Harnessed| {
        let dialog = app.cx.update(|cx| window.read(cx).dialog());
        matches!(dialog, Some(crate::workspace::Dialog::Quran))
    };
    let is_open = |app: &mut Harnessed| app.cx.update(|cx| window.read(cx).open_quran()).is_some();
    app.save_snapshot("quran-side.png", SIZE);

    assert!(!is_large(&mut app), "it opens at the side");
    app.click(ENLARGE.0, ENLARGE.1);
    assert!(is_large(&mut app));
    app.settle_quran();
    app.save_snapshot("quran-large.png", SIZE);
    app.mouse(MouseMoveEvent {
        position: point(px(921.), px(192.)),
        ..Default::default()
    });
    app.settle_quran();
    app.save_snapshot("quran-large-word.png", SIZE);
    let pointed = app.cx.update(|cx| reader.read(cx).pointed());
    assert_eq!(
        pointed.map(|(key, _)| (key.verse, key.word)),
        Some((PLACE, 1))
    );
    app.cx
        .update(|cx| assert_eq!(reader.read(cx).place(), PLACE));

    window
        .update(&mut app.cx, |_, window, cx| {
            reader.update(cx, |reader, cx| reader.toggle_index(window, cx));
        })
        .unwrap();
    app.settle_quran();
    app.save_snapshot("quran-large-index.png", SIZE);
    app.press("escape");
    assert!(is_large(&mut app), "Escape closes the list of surahs first");
    app.settle_quran();
    app.press("escape");
    assert!(!is_large(&mut app));
    assert!(is_open(&mut app), "it goes back to the side");
    app.settle_quran();
    app.cx
        .update(|cx| assert_eq!(reader.read(cx).place(), PLACE));

    app.click(ENLARGE.0, ENLARGE.1);
    app.settle_quran();
    app.click(SHRINK.0, SHRINK.1);
    assert!(!is_large(&mut app) && is_open(&mut app));

    app.click(ENLARGE.0, ENLARGE.1);
    app.press("cmd-shift-r");
    assert!(!is_large(&mut app) && !is_open(&mut app));
    app.press("cmd-shift-r");
    assert!(!is_large(&mut app), "it opens at the side again");
    assert!(is_open(&mut app));
}

struct Shelf {
    keys: Option<Keys>,
    saved_days_ago: Option<u64>,
    problem: Option<Problem>,
    missing: HashSet<FontName>,
    refreshes: usize,
    played: Vec<String>,
    library: Option<Arc<Library>>,
}

struct StandInQuran(Mutex<Shelf>);

impl Default for StandInQuran {
    fn default() -> Self {
        Self(Mutex::new(Shelf {
            keys: Keys::new("reader", "right"),
            saved_days_ago: Some(0),
            problem: None,
            missing: HashSet::new(),
            refreshes: 0,
            played: Vec::new(),
            library: None,
        }))
    }
}

impl StandInQuran {
    fn shelf(&self) -> std::sync::MutexGuard<'_, Shelf> {
        self.0.lock().unwrap()
    }

    fn library(&self) -> Option<Arc<Library>> {
        self.shelf().library.clone()
    }

    fn copy_from(days_ago: u64) -> Saved {
        let day = Duration::from_secs(24 * 60 * 60);
        let synced_at = std::time::SystemTime::now() - day * days_ago as u32;
        Saved::new(made_up::quran(), String::new(), synced_at)
    }
}

impl QuranSource for StandInQuran {
    fn saved(&self) -> Option<Saved> {
        match self.library() {
            Some(library) => library.saved(),
            None => self.shelf().saved_days_ago.map(Self::copy_from),
        }
    }

    fn refresh(&self) -> Result<Saved, Problem> {
        if let Some(library) = self.library() {
            return library.refresh();
        }
        let mut shelf = self.shelf();
        shelf.refreshes += 1;
        match (&shelf.problem, &shelf.keys) {
            (Some(problem), _) => Err(problem.clone()),
            (None, None) => Err(Problem::NoKeys),
            (None, Some(_)) => {
                shelf.saved_days_ago = Some(0);
                Ok(Self::copy_from(0))
            }
        }
    }

    fn save_keys(&self, keys: &Keys) -> Result<(), Problem> {
        if keys.secret() != "right" {
            return Err(Problem::KeysRefused);
        }
        self.shelf().keys = Some(keys.clone());
        Ok(())
    }

    fn missing_fonts(&self) -> HashSet<FontName> {
        match self.library() {
            Some(library) => library.missing_fonts(),
            None => self.shelf().missing.clone(),
        }
    }

    fn font(&self, name: FontName) -> Option<Font> {
        match self.library() {
            Some(library) => library.font(name),
            None => Font::read(std::fs::read("/System/Library/Fonts/Supplemental/Arial.ttf").ok()?),
        }
    }

    fn download_font(&self, name: FontName) -> Result<(), Problem> {
        if let Some(library) = self.library() {
            return library.download_font(name);
        }
        let mut shelf = self.shelf();
        match shelf.problem.clone() {
            Some(problem) => Err(problem),
            None => {
                shelf.missing.remove(&name);
                Ok(())
            }
        }
    }

    fn recording(&self, word: WordKey) -> Result<Arc<[u8]>, Problem> {
        match self.shelf().problem.clone() {
            Some(problem) => Err(problem),
            None => Ok(format!("{}:{}", word.verse, word.word).into_bytes().into()),
        }
    }

    fn play(&self, recording: Arc<[u8]>) {
        let word = String::from_utf8(recording.to_vec()).unwrap();
        self.shelf().played.push(word);
    }
}

fn quran_reader(
    size: (f32, f32),
    scheme: crate::theme::Scheme,
    prepare: impl FnOnce(&mut Shelf),
) -> (Harnessed, Entity<QuranView>) {
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), size, |_| {});
    prepare(&mut app.quran.shelf());
    with_app_keys(&mut app);
    app.cx.update(|cx| crate::ui::apply_theme(scheme, cx));
    app.press("cmd-shift-r");
    let window = app.window;
    let reader = app.cx.update(|cx| window.read(cx).open_quran()).unwrap();
    app.settle_quran();
    (app, reader)
}

fn open_quran_at(
    size: (f32, f32),
    scheme: crate::theme::Scheme,
    place: VerseKey,
) -> (Harnessed, Entity<QuranView>) {
    let (mut app, reader) = quran_reader(size, scheme, |_| {});
    app.wait_until("the Quran is open", |cx| reader.read(cx).is_open());
    app.cx
        .update(|cx| reader.update(cx, |reader, cx| reader.open_place(place, cx)));
    app.settle_quran();
    (app, reader)
}

impl Harnessed {
    fn settle_quran(&mut self) {
        for _ in 0..3 {
            self.cx.run_until_parked();
            self.cx.capture_screenshot(self.window.into()).unwrap();
        }
    }

    fn read_quran(&mut self, reader: &Entity<QuranView>, reading: Reading) {
        self.cx
            .update(|cx| reader.update(cx, |reader, cx| reader.choose_reading(reading, cx)));
        self.settle_quran();
    }
}

#[test]
fn a_saved_quran_is_renewed_while_the_reader_stays_closed() {
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), (1280., 900.), |_| {});
    let window = app.window;
    let _workspace = app.cx.update(|cx| window.workspace(cx));
    window
        .update(&mut app.cx, |_, window, _| window.remove_window())
        .unwrap();
    app.cx.run_until_parked();
    for (saved_days_ago, refreshes) in [(None, 0), (Some(0), 0), (Some(2), 1)] {
        app.quran.shelf().saved_days_ago = saved_days_ago;
        app.cx.advance_clock(crate::quran_view::LOOK_AGAIN);
        app.cx.run_until_parked();
        assert_eq!(app.quran.shelf().refreshes, refreshes, "{saved_days_ago:?}");
    }
}

#[test]
fn the_quran_keeps_its_verse_from_one_reading_to_the_next() {
    const SIZE: (f32, f32) = (1280., 900.);
    let place = VerseKey {
        surah: 7,
        verse: 24,
    };
    let (mut app, reader) = open_quran_at(SIZE, crate::theme::Scheme::Dark, place);
    for (reading, name) in [
        (Reading::Arabic, "quran-arabic.png"),
        (Reading::English, "quran-english.png"),
        (Reading::Both, "quran-both.png"),
    ] {
        app.read_quran(&reader, reading);
        app.save_snapshot(name, SIZE);
        let (kept, top) = app
            .cx
            .update(|cx| (reader.read(cx).place(), reader.read(cx).top_verse()));
        assert_eq!((kept, top), (place, 24), "{reading:?}");
    }
    let saved = std::fs::read_to_string(app._data.path().join("settings.json")).unwrap();
    assert!(saved.contains(r#""quran_reading": "both""#), "{saved}");

    app.read_quran(&reader, Reading::Arabic);
    app.cx
        .update(|cx| reader.update(cx, |reader, cx| reader.scroll(700., cx)));
    app.settle_quran();
    let further = app.cx.update(|cx| reader.read(cx).place().verse);
    assert!(further > 24, "scrolling moves the place, not {further}");
    app.read_quran(&reader, Reading::English);
    assert_eq!(app.cx.update(|cx| reader.read(cx).top_verse()), further);
}

#[test]
fn the_quran_is_found_by_surah_or_verse_and_drawn_in_both_themes() {
    const SIZE: (f32, f32) = (1500., 900.);
    let (mut app, reader) = open_quran_at(SIZE, crate::theme::Scheme::Light, VerseKey::START);
    app.save_snapshot("quran-light.png", SIZE);
    app.cx.update(|cx| {
        reader.update(cx, |reader, cx| reader.toggle_tajweed_key(cx));
    });
    app.save_snapshot("quran-light-key.png", SIZE);
    app.cx.update(|cx| {
        reader.update(cx, |reader, cx| reader.toggle_tajweed_key(cx));
    });
    app.window
        .update(&mut app.cx, |_, window, cx| {
            reader.update(cx, |reader, cx| reader.toggle_index(window, cx))
        })
        .unwrap();
    app.save_snapshot("quran-light-index.png", SIZE);
    app.press("k a h f");
    app.press("enter");
    app.settle_quran();
    assert_eq!(
        app.cx.update(|cx| reader.read(cx).place()),
        VerseKey {
            surah: 18,
            verse: 1
        }
    );
    app.read_quran(&reader, Reading::Arabic);
    app.save_snapshot("quran-light-arabic.png", SIZE);
}

#[test]
fn the_quran_shows_a_verses_notes_and_ends_with_its_sources() {
    const SIZE: (f32, f32) = (1000., 900.);
    let last = VerseKey {
        surah: 112,
        verse: 4,
    };
    let (mut app, reader) = open_quran_at(SIZE, crate::theme::Scheme::Dark, last);
    let place = |app: &mut Harnessed| app.cx.update(|cx| reader.read(cx).place());
    app.cx
        .update(|cx| reader.update(cx, |reader, cx| reader.toggle_notes(1, 1, cx)));
    app.press("up up up up up up up up up up up up");
    app.settle_quran();
    app.save_snapshot("quran-notes.png", SIZE);
    assert_eq!(place(&mut app).verse, 1, "the arrow keys move the place");
    for _ in 0..5 {
        app.press("space");
        app.settle_quran();
    }
    app.save_snapshot("quran-end.png", SIZE);
    assert_eq!(place(&mut app).surah, 112, "scrolling stays in the surah");
}

#[test]
fn a_word_shows_its_meaning_under_the_pointer_and_is_heard_when_pressed() {
    const SIZE: (f32, f32) = (1280., 900.);
    let place = VerseKey {
        surah: 18,
        verse: 1,
    };
    let point_at = |app: &mut Harnessed, x: f32, y: f32| {
        app.mouse(MouseMoveEvent {
            position: point(px(x), px(y)),
            ..Default::default()
        });
        app.settle_quran();
    };
    for (scheme, reading, name) in [
        (
            crate::theme::Scheme::Dark,
            Reading::Both,
            "quran-word-both.png",
        ),
        (
            crate::theme::Scheme::Light,
            Reading::Arabic,
            "quran-word-arabic.png",
        ),
    ] {
        let (mut app, reader) = open_quran_at(SIZE, scheme, place);
        app.read_quran(&reader, reading);
        let pointed = |app: &mut Harnessed| app.cx.update(|cx| reader.read(cx).pointed());
        assert_eq!(pointed(&mut app), None);

        let right = SIZE.0 - 40.;
        let words = (120..500).step_by(8).find_map(|y| {
            point_at(&mut app, right, y as f32);
            pointed(&mut app).filter(|(key, _)| key.verse == place)
        });
        let (first, bounds) = words.expect("a word of the first verse is under the pointer");
        assert_eq!(first.word, 1, "a verse starts at the right");
        app.save_snapshot(name, SIZE);

        let y = f32::from(bounds.center().y);
        point_at(&mut app, f32::from(bounds.left()) - 12., y);
        let (second, bounds) = pointed(&mut app).expect("the next word is to its left");
        assert_eq!((second.verse, second.word), (place, 2));

        let x = f32::from(bounds.center().x);
        app.click(x, y);
        app.settle_quran();
        assert_eq!(app.quran.shelf().played, ["18:1:2"]);

        app.quran.shelf().problem = Some(Problem::Offline);
        app.click(x, y);
        app.settle_quran();
        let problem = app.cx.update(|cx| reader.read(cx).word_problem());
        assert_eq!(problem, Some(Problem::Offline));
        app.save_snapshot(&name.replace(".png", "-offline.png"), SIZE);
        assert_eq!(app.quran.shelf().played.len(), 1);

        app.cx
            .update(|cx| reader.update(cx, |reader, cx| reader.scroll(40., cx)));
        app.settle_quran();
        assert_eq!(pointed(&mut app), None, "a word that moved away is let go");
        point_at(&mut app, 300., 450.);
        assert_eq!(pointed(&mut app), None);
    }
}

#[test]
fn without_keys_the_reader_asks_for_them_and_opens_once_they_are_right() {
    const SIZE: (f32, f32) = (1280., 720.);
    let (mut app, reader) = quran_reader(SIZE, crate::theme::Scheme::Dark, |shelf| {
        shelf.keys = None;
        shelf.saved_days_ago = None;
    });
    app.wait_until("the reader asks for keys", |cx| {
        reader.read(cx).keys_form().is_some()
    });
    app.settle_quran();
    app.save_snapshot("quran-keys.png", SIZE);
    let form = app.cx.update(|cx| reader.read(cx).keys_form()).unwrap();
    let save = |app: &mut Harnessed, secret: &str| {
        app.window
            .update(&mut app.cx, |_, window, cx| {
                form.update(cx, |form, cx| form.fill("reader", secret, window, cx));
            })
            .unwrap();
    };
    save(&mut app, "");
    app.cx
        .update(|cx| assert!(form.read(cx).problem().unwrap().contains("Paste both")));
    save(&mut app, "wrong");
    app.wait_until("the keys are refused", |cx| {
        form.read(cx)
            .problem()
            .is_some_and(|problem| problem.contains("refused"))
    });
    app.settle_quran();
    app.save_snapshot("quran-keys-refused.png", SIZE);
    assert!(app.quran.shelf().keys.is_none(), "wrong keys are not kept");
    save(&mut app, "right");
    app.wait_until("the Quran is open", |cx| reader.read(cx).is_open());
    assert!(app.cx.update(|cx| reader.read(cx).keys_form().is_none()));
}

#[test]
fn a_copy_without_keys_can_be_read_for_a_week_and_no_longer() {
    const SIZE: (f32, f32) = (1280., 720.);
    let without_keys = |days_ago| {
        move |shelf: &mut Shelf| {
            shelf.keys = None;
            shelf.saved_days_ago = Some(days_ago);
        }
    };
    let (mut app, reader) = quran_reader(SIZE, crate::theme::Scheme::Light, without_keys(2));
    app.wait_until("the copy is open", |cx| reader.read(cx).is_open());
    app.settle_quran();
    assert!(app.cx.update(|cx| reader.read(cx).keys_form().is_none()));
    app.save_snapshot("quran-reminder.png", SIZE);
    app.window
        .update(&mut app.cx, |_, window, cx| {
            reader.update(cx, |reader, cx| reader.add_keys(window, cx));
        })
        .unwrap();
    app.settle_quran();
    app.save_snapshot("quran-add-keys.png", SIZE);

    let (mut app, reader) = quran_reader(SIZE, crate::theme::Scheme::Dark, without_keys(8));
    app.wait_until("the reader asks for keys", |cx| {
        reader.read(cx).keys_form().is_some()
    });

    let (mut app, reader) = quran_reader(SIZE, crate::theme::Scheme::Dark, |shelf| {
        shelf.saved_days_ago = Some(30);
        shelf.problem = Some(Problem::Offline);
    });
    app.wait_until("an old copy is open offline", |cx| {
        reader.read(cx).is_open()
    });
    app.settle_quran();
    assert!(app.cx.update(|cx| reader.read(cx).keys_form().is_none()));
}

#[test]
fn a_lost_connection_is_said_and_can_be_tried_again() {
    const SIZE: (f32, f32) = (1280., 720.);
    let (mut app, reader) = quran_reader(SIZE, crate::theme::Scheme::Dark, |shelf| {
        shelf.saved_days_ago = None;
        shelf.problem = Some(Problem::Offline);
    });
    let shelf = app.quran.clone();
    app.wait_until("it was tried", |_| shelf.shelf().refreshes == 1);
    app.settle_quran();
    app.save_snapshot("quran-offline.png", SIZE);
    {
        let mut shelf = app.quran.shelf();
        shelf.problem = None;
        shelf.missing = (1..=PAGES).map(FontName::Page).collect();
    }
    app.cx
        .update(|cx| reader.update(cx, |reader, cx| reader.refresh(cx)));
    app.wait_until("the text and its fonts are here", |cx| {
        reader.read(cx).is_open()
    });
    assert!(app.quran.shelf().missing.is_empty());
}

#[test]
#[ignore = "downloads the Quran with the keys in this Mac's Keychain, or uses POLAR_CODE_QURAN"]
fn live_the_quran_is_drawn_as_it_is_printed() {
    let empty = tempfile::tempdir().unwrap();
    let folder = std::env::var_os("POLAR_CODE_QURAN").map_or(empty.path().into(), PathBuf::from);
    let library = Arc::new(Library::new(folder));
    let shots = [
        (
            "dark-arabic",
            crate::theme::Scheme::Dark,
            Reading::Arabic,
            (1280., 1100.),
            (7, 24),
        ),
        (
            "dark-both",
            crate::theme::Scheme::Dark,
            Reading::Both,
            (1280., 1100.),
            (7, 24),
        ),
        (
            "light-opening",
            crate::theme::Scheme::Light,
            Reading::Arabic,
            (1280., 900.),
            (1, 1),
        ),
        (
            "light-both",
            crate::theme::Scheme::Light,
            Reading::Both,
            (1280., 1100.),
            (2, 1),
        ),
        (
            "light-end",
            crate::theme::Scheme::Light,
            Reading::Arabic,
            (1500., 1100.),
            (112, 1),
        ),
        (
            "dark-marks",
            crate::theme::Scheme::Dark,
            Reading::Both,
            (1280., 900.),
            (13, 1),
        ),
        (
            "light-narrow",
            crate::theme::Scheme::Light,
            Reading::Arabic,
            (900., 900.),
            (27, 28),
        ),
        (
            "dark-english",
            crate::theme::Scheme::Dark,
            Reading::English,
            (1280., 900.),
            (4, 11),
        ),
        (
            "dark-notes",
            crate::theme::Scheme::Dark,
            Reading::English,
            (1280., 1100.),
            (44, 1),
        ),
    ];
    for (name, scheme, reading, size, (surah, verse)) in shots {
        let (mut app, reader) = quran_reader(size, scheme, |shelf| {
            shelf.library = Some(library.clone());
        });
        let minute = Duration::from_secs(60);
        app.wait_at_most(minute, "the Quran is open", |cx| reader.read(cx).is_open());
        app.cx.update(|cx| {
            reader.update(cx, |reader, cx| {
                reader.choose_reading(reading, cx);
                reader.open_place(VerseKey { surah, verse }, cx);
                if reading == Reading::English {
                    reader.toggle_notes(verse, 1, cx);
                }
            })
        });
        app.settle_quran();
        app.save_snapshot(&format!("quran-live-{name}.png"), size);
        if reading != Reading::English {
            app.mouse(MouseMoveEvent {
                position: point(px(size.0 - 160.), px(size.1 / 2.)),
                ..Default::default()
            });
            app.settle_quran();
            app.save_snapshot(&format!("quran-live-{name}-word.png"), size);
        }
    }
}

fn queued(app: &mut Harnessed, thread: &Entity<Thread>) -> Vec<(String, bool)> {
    app.cx.update(|cx| {
        let queue = thread.read(cx).state().queue().iter();
        queue
            .map(|entry| (entry.text.clone(), entry.steering))
            .collect()
    })
}

fn wait_for_a_request(app: &mut Harnessed, thread: &Entity<Thread>) -> String {
    let mut open = None;
    app.wait_until("the harness asks", |cx| {
        let requests = thread.read(cx).state().transcript().requests();
        open = requests.first().map(|request| request.id.clone());
        open.is_some()
    });
    open.unwrap()
}

fn allow(app: &mut Harnessed, thread: &Entity<Thread>) {
    let request = wait_for_a_request(app, thread);
    app.cx.update(|cx| {
        thread.update(cx, |thread, cx| {
            thread.respond(&request, Response::Decision(Decision::Accept), cx)
        })
    });
    app.wait_until("the answer is taken", |cx| {
        let requests = thread.read(cx).state().transcript().requests();
        requests.iter().all(|open| open.id != request)
    });
}

fn said(app: &mut Harnessed, thread: &Entity<Thread>) -> Vec<String> {
    app.cx.update(|cx| {
        let items = thread.read(cx).state().transcript().items().iter();
        items
            .filter_map(|item| match &item.kind {
                ItemKind::UserMessage { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    })
}

#[test]
fn return_steers_the_running_turn_and_command_return_queues() {
    const SIZE: (f32, f32) = (1100., 720.);
    const OTHER_WAY: (f32, f32) = (962., 660.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |_| {});
    let (thread, view) = app.start_chat("first");
    wait_for_a_request(&mut app, &thread);

    app.press("a l s o enter");
    app.press("l a t e r cmd-enter");
    assert_eq!(
        queued(&mut app, &thread),
        [("also".into(), true), ("later".into(), false)]
    );

    let settings = app
        .window
        .update(&mut app.cx, |workspace, _, _| workspace.settings())
        .unwrap();
    app.cx
        .update(|cx| settings.update(cx, |it, cx| it.choose_follow_up(FollowUp::Queue, cx)));
    app.press("l a s t enter");
    app.press("n o w cmd-enter");
    let waiting = queued(&mut app, &thread);
    assert_eq!(waiting[2..], [("last".into(), false), ("now".into(), true)]);
    assert_eq!(app.cx.update(|cx| view.read(cx).input_text(cx)), "");

    app.press("d r a f t");
    app.save_snapshot("queue.png", SIZE);
    app.click(OTHER_WAY.0, OTHER_WAY.1);
    let last = |waiting: Vec<(String, bool)>| waiting.last().cloned();
    assert_eq!(
        last(queued(&mut app, &thread)),
        Some(("draft".into(), true)),
        "the button does what the setting does not"
    );

    for _ in 0..3 {
        allow(&mut app, &thread);
    }
    app.wait_until("the queue is empty and the last turn is over", |cx| {
        let runtime = thread.read(cx).state();
        runtime.queue().is_empty() && !runtime.transcript().is_turn_active()
    });
    assert_eq!(
        said(&mut app, &thread),
        ["first", "also", "now", "draft", "later", "last"]
    );
}

#[test]
fn stopping_keeps_the_queue_for_the_user_to_send_edit_or_remove() {
    const SIZE: (f32, f32) = (1100., 720.);
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |_| {});
    let (thread, view) = app.start_chat("first");
    wait_for_a_request(&mut app, &thread);
    for text in ["one", "two", "three"] {
        app.cx.update(|cx| {
            thread.update(cx, |thread, cx| {
                thread.submit(text.into(), FollowUp::Queue, cx);
            });
        });
    }
    app.cx
        .update(|cx| thread.update(cx, |thread, cx| thread.interrupt(cx)));
    app.wait_until("the turn has stopped", |cx| {
        !thread.read(cx).state().transcript().is_turn_active()
    });
    assert_eq!(queued(&mut app, &thread).len(), 3);
    app.save_snapshot("queue-paused.png", SIZE);

    const SEND: f32 = 980.;
    const EDIT: f32 = 1018.;
    const REMOVE: f32 = 1046.;
    const LAST_ROW: f32 = 602.;
    const ROW_ABOVE: f32 = 570.;
    app.click(REMOVE, LAST_ROW);
    app.click(EDIT, ROW_ABOVE);
    assert_eq!(queued(&mut app, &thread), [("two".into(), false)]);
    assert_eq!(app.cx.update(|cx| view.read(cx).input_text(cx)), "one");
    app.click(SEND, LAST_ROW);
    assert_eq!(queued(&mut app, &thread), []);
    allow(&mut app, &thread);
    app.wait_until("the turn ends", |cx| {
        !thread.read(cx).state().transcript().is_turn_active()
    });
    assert_eq!(said(&mut app, &thread), ["first", "two"]);
}

#[derive(Clone, Default)]
struct Tester {
    events: Arc<Mutex<Option<async_channel::Sender<HarnessEvent>>>>,
}

impl Tester {
    fn emit(&self, events: impl IntoIterator<Item = HarnessEvent>) {
        let sender = self.events.lock().unwrap().clone().unwrap();
        for event in events {
            sender.try_send(event).unwrap();
        }
    }

    fn listed(tasks: &[(&str, &str)]) -> HarnessEvent {
        HarnessEvent::BackgroundChanged {
            tasks: tasks
                .iter()
                .map(|(id, label)| BackgroundTask {
                    id: (*id).into(),
                    label: (*label).into(),
                    ..BackgroundTask::default()
                })
                .collect(),
        }
    }

    fn turn(id: &str, text: &str) -> [HarnessEvent; 4] {
        let completed = |id: String, kind| HarnessEvent::ItemCompleted {
            item: Item { id, kind },
        };
        [
            HarnessEvent::TurnStarted,
            completed(
                format!("{id}-tool"),
                ItemKind::ToolCall {
                    name: "Bash".into(),
                    input: "cargo test".into(),
                    description: None,
                    output: None,
                    status: ToolStatus::Succeeded,
                    changes: Vec::new(),
                    images: Vec::new(),
                },
            ),
            completed(
                id.to_owned(),
                ItemKind::AssistantMessage { text: text.into() },
            ),
            HarnessEvent::TurnEnded {
                outcome: TurnOutcome::Completed,
            },
        ]
    }
}

impl Harness for Tester {
    fn id(&self) -> HarnessId {
        HarnessId::new("tester")
    }

    fn name(&self) -> &str {
        "Tester"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            background: true,
            plan: true,
            ..Capabilities::default()
        }
    }

    fn start(&self, _: SessionOptions) -> anyhow::Result<SessionHandle> {
        let (events, receiver) = async_channel::unbounded();
        *self.events.lock().unwrap() = Some(events);
        Ok(SessionHandle {
            session: Box::new(self.clone()),
            events: receiver,
        })
    }
}

impl Session for Tester {
    fn send(&mut self, _: &Message) -> anyhow::Result<()> {
        self.emit([Self::listed(&[
            ("tests", "Run the workspace tests"),
            ("clippy", "Check the whole workspace with clippy"),
        ])]);
        self.emit(Self::turn("first", "The fix is in. The tests still run."));
        Ok(())
    }

    fn stop_background(&mut self, id: &str) -> anyhow::Result<()> {
        assert_eq!(id, "clippy");
        self.emit([Self::listed(&[("tests", "Run the workspace tests")])]);
        Ok(())
    }

    fn respond(&mut self, _: &str, _: Response) -> anyhow::Result<()> {
        Ok(())
    }

    fn interrupt(&mut self) -> anyhow::Result<()> {
        Ok(())
    }

    fn set_permission_mode(&mut self, _: PermissionMode) -> anyhow::Result<()> {
        Ok(())
    }
}

#[test]
fn a_plan_stands_at_the_end_of_the_chat_until_its_turn_is_over() {
    const SIZE: (f32, f32) = (900., 480.);
    let tester = Tester::default();
    let mut app = open_workspace(tester.clone(), SIZE, |_| {});
    let (thread, view) = app.start_chat("Fix the log");
    app.wait_until("the first turn is over", |cx| {
        !thread.read(cx).state().transcript().is_turn_active()
    });

    let plan = |steps: &[&str], current: usize| HarnessEvent::PlanChanged {
        steps: steps
            .iter()
            .enumerate()
            .map(|(index, text)| PlanStep {
                text: (*text).into(),
                status: match index.cmp(&current) {
                    std::cmp::Ordering::Less => PlanStatus::Done,
                    std::cmp::Ordering::Equal => PlanStatus::Working,
                    std::cmp::Ordering::Greater => PlanStatus::Pending,
                },
            })
            .collect(),
    };
    let steps = [
        "Find what writes the log",
        "Reproduce the cut-off line",
        "Read the log back from its end",
        "Skip a line that ends too early",
        "Test it with a damaged file",
        "Run the workspace tests",
    ];
    let [started, tool, answer, ended] = Tester::turn("second", "The log is whole again.");
    tester.emit([started, plan(&steps[..1], 0)]);
    let shown = |cx: &App| thread.read(cx).state().transcript().plan().len();
    app.wait_until("the first plan is there", |cx| shown(cx) == 1);
    app.save_snapshot("plan-first.png", SIZE);
    let before = app.cx.update(|cx| view.read(cx).scroll_place());

    tester.emit([plan(&steps, 2)]);
    app.wait_until("the longer plan is there", |cx| shown(cx) == steps.len());
    app.save_snapshot("plan.png", SIZE);
    let after = app.cx.update(|cx| view.read(cx).scroll_place());
    assert_ne!(before, after, "the chat makes room for a longer plan");

    tester.emit([tool]);
    app.wait_until("a step is under way", |cx| {
        view.read(cx).now() == Some(polar_core::Now::Step)
    });
    app.save_snapshot("plan-step.png", SIZE);

    tester.emit([answer, ended]);
    app.wait_until("the plan went with its turn", |cx| shown(cx) == 0);
    app.save_snapshot("plan-over.png", SIZE);
}

#[test]
fn background_work_is_shown_and_stopped_until_the_harness_reports_back() {
    const SIZE: (f32, f32) = (1100., 720.);
    const LAST_STOP_ABOVE_BOTTOM: f32 = 90.;
    let tester = Tester::default();
    let mut app = open_workspace(tester.clone(), SIZE, |_| {});
    let (thread, _) = app.start_chat("Fix the log");
    let count = |cx: &App| thread.read(cx).state().background().running().count();
    app.wait_until("the turn is over", |cx| {
        count(cx) == 2 && !thread.read(cx).state().transcript().is_turn_active()
    });
    app.save_snapshot("background.png", SIZE);
    let window = app.window;
    let sections = |app: &mut Harnessed| app.cx.update(|cx| window.read(cx).section_titles(cx));
    let running = [vec![], vec!["Fix the log".to_owned()], vec![]];
    assert_eq!(sections(&mut app), running, "its work goes on");

    app.click(1036., SIZE.1 - LAST_STOP_ABOVE_BOTTOM);
    app.wait_until("one is stopped", |cx| count(cx) == 1);

    tester.emit([Tester::listed(&[])]);
    tester.emit(Tester::turn("second", "All the tests pass."));
    app.wait_until("the harness reported back", |cx| {
        count(cx) == 0 && thread.read(cx).state().transcript().items().len() == 7
    });
    let ready = [vec!["Fix the log".to_owned()], vec![], vec![]];
    assert_eq!(sections(&mut app), ready);
    app.save_snapshot("background-over.png", SIZE);
}

#[test]
fn background_work_is_followed_in_the_panel_until_after_it_ended() {
    const SIZE: (f32, f32) = (1280., 720.);
    let tester = Tester::default();
    let mut app = open_workspace(tester.clone(), SIZE, |_| {});
    with_app_keys(&mut app);
    let (thread, _) = app.start_chat("Fix the log");
    let running = |cx: &App| thread.read(cx).state().background().running().count();
    app.wait_until("the turn is over", |cx| {
        running(cx) == 2 && !thread.read(cx).state().transcript().is_turn_active()
    });

    let log: String = (1..=80)
        .map(|test| format!("test storage::case_{test} ... \u{1b}[32mok\u{1b}[0m\n"))
        .collect();
    let output = app.write_file("tests.output", log.as_bytes());
    let empty = app.write_file("clippy.output", b"");
    let detailed = |id: &str, label: &str, command: &str, output: &PathBuf| BackgroundTask {
        id: id.into(),
        label: label.into(),
        command: Some(command.into()),
        output: Some(output.clone()),
    };
    let tests = detailed(
        "tests",
        "Run the workspace tests",
        "cargo test --workspace 2>&1 | tail -200",
        &output,
    );
    let clippy = detailed(
        "clippy",
        "Check the whole workspace with clippy",
        "cargo clippy --workspace --all-targets",
        &empty,
    );
    tester.emit([HarnessEvent::BackgroundChanged {
        tasks: vec![tests, clippy.clone()],
    }]);
    app.save_snapshot("background-row.png", SIZE);

    app.click(600., SIZE.1 - 122.);
    let (panel, open) = panel_of(&mut app);
    assert!(open, "a click on the work opens the panel");
    let work = app
        .cx
        .update(|cx| panel.read(cx).background())
        .expect("the background tab is in front");
    let first = 1;
    let shows = |cx: &App, text: &str| {
        let output = work.read(cx).output(first);
        output.is_some_and(|output| output.contains(text))
    };
    app.wait_until("the output is read", |cx| {
        shows(cx, "test storage::case_80 ... ok")
    });
    app.cx.capture_screenshot(app.window.into()).unwrap();
    app.save_snapshot("background-panel.png", SIZE);

    std::fs::write(&output, format!("{log}test storage::case_81 ... FAILED\n")).unwrap();
    app.cx.advance_clock(crate::background_view::LOOK_AGAIN);
    app.wait_until("the new output is shown", |cx| {
        shows(cx, "case_81 ... FAILED")
    });

    tester.emit([
        HarnessEvent::BackgroundEnded {
            id: "tests".into(),
            outcome: BackgroundOutcome::Failed,
        },
        HarnessEvent::BackgroundChanged {
            tasks: vec![clippy],
        },
    ]);
    app.wait_until("the tests ended", |cx| running(cx) == 1);
    app.cx.capture_screenshot(app.window.into()).unwrap();
    app.save_snapshot("background-ended.png", SIZE);
    app.cx.update(|cx| {
        assert!(
            shows(cx, "case_81 ... FAILED"),
            "its output is still there to read"
        );
    });

    app.click(1210., 339.);
    app.cx.update(|cx| {
        let file = panel.read(cx).file().expect("the output opens as a file");
        assert_eq!(file.read(cx).label(), "tests.output");
    });

    app.window
        .update(&mut app.cx, |_, window, cx| {
            panel.update(cx, |panel, cx| panel.show_picker(window, cx))
        })
        .unwrap();
    app.save_snapshot("panel-background.png", SIZE);
    app.press("w");
    app.cx.update(|cx| {
        let panel = panel.read(cx);
        assert!(panel.background().is_some(), "W brings its tab back");
        assert_eq!(panel.tab_count(), 2);
    });
    app.cx.capture_screenshot(app.window.into()).unwrap();
    app.click(1243., 103.);
    app.wait_until("clippy is stopped from its row", |cx| {
        let work = thread.read(cx).state().background();
        work.finished().any(|run| run.task.id == "clippy")
    });
}
