use std::io::BufReader;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use polar_core::{Choices, FileLink, Image as Picture, Machine, ModelPick};
use polar_remote::{Connector, Host, HostOptions, Link, Wire};
use serde_json::json;

use super::chats::{Crew, open_chat};
use super::*;
use crate::settings_view::SettingsEvent;

const SIZE: (f32, f32) = (1100., 720.);

pub(super) struct Pc {
    pub(super) dir: tempfile::TempDir,
    host: Host,
    plugged: Mutex<Vec<UnixStream>>,
    is_out: AtomicBool,
}

struct Cable(Arc<Pc>);

impl Connector for Cable {
    fn connect(&self) -> anyhow::Result<Wire> {
        if self.0.is_out.load(Ordering::SeqCst) {
            anyhow::bail!("ssh: connect to host pc port 22: Operation timed out");
        }
        let (here, there) = UnixStream::pair()?;
        self.0.host.serve(there)?;
        self.0.plugged.lock().unwrap().push(here.try_clone()?);
        Ok(Wire {
            reader: Box::new(BufReader::new(here.try_clone()?)),
            writer: Box::new(here.try_clone()?),
            starts_after: None,
            hang_up: Box::new(move || {
                here.shutdown(Shutdown::Both).ok();
                None
            }),
        })
    }
}

impl Pc {
    pub(super) fn new(crew: &Crew) -> Arc<Self> {
        Self::with(Arc::new(crew.clone()))
    }

    pub(super) fn with(harness: Arc<dyn Harness>) -> Arc<Self> {
        Self::with_tools(harness, |_| None)
    }

    fn with_tools(
        harness: Arc<dyn Harness>,
        tools: impl FnOnce(
            &Path,
        ) -> Option<(
            polar_engine::AppTools,
            async_channel::Receiver<polar_mcp::Call>,
        )>,
    ) -> Arc<Self> {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("git/radio")).unwrap();
        let options = HostOptions {
            store: ThreadStore::open(&dir.path().join("data")).unwrap(),
            discover: Box::new(move || {
                let mut harnesses = HarnessRegistry::default();
                harnesses.register(harness.clone());
                harnesses
            }),
            tools: tools(dir.path()),
            home: dir.path().to_owned(),
        };
        Arc::new(Self {
            host: Host::start(options).unwrap().0,
            dir,
            plugged: Mutex::default(),
            is_out: AtomicBool::new(false),
        })
    }

    fn connect(self: &Arc<Self>) -> crate::workspace::Connect {
        let pc = self.clone();
        Rc::new(move |_, greeting| Ok(Link::open(Cable(pc.clone()), greeting)))
    }

    pub(super) fn known(self: &Arc<Self>) -> impl FnOnce(&mut WorkspaceOptions) + use<> {
        let connect = self.connect();
        move |options| {
            options.connect = connect;
            options.machines = vec![Machine {
                name: "pc".into(),
                ssh: "me@pc".into(),
                folder: "~/git".into(),
                browser: false,
            }];
        }
    }

    pub(super) fn unplug(&self) {
        self.is_out.store(true, Ordering::SeqCst);
        for stream in self.plugged.lock().unwrap().drain(..) {
            stream.shutdown(Shutdown::Both).ok();
        }
    }

    fn plug_in(&self) {
        self.is_out.store(false, Ordering::SeqCst);
    }

    fn store(&self) -> ThreadStore {
        ThreadStore::open(&self.dir.path().join("data")).unwrap()
    }
}

fn status(app: &mut Harnessed) -> String {
    let window = app.window;
    app.cx
        .update(|cx| window.read(cx).machine_status("pc"))
        .unwrap_or_default()
}

pub(super) fn wait_for_status(app: &mut Harnessed, wanted: &str) {
    let window = app.window;
    app.wait_until(&format!("the machine is {wanted}"), |cx| {
        let status = window.read(cx).machine_status("pc");
        status.is_some_and(|status| status.contains(wanted))
    });
}

fn open_beside(pc: &Arc<Pc>) -> Harnessed {
    let demo = Arc::new(ReplayHarness::demo(Duration::ZERO));
    let mut app = open_workspace_changed(vec![demo], SIZE, |_| {}, pc.known());
    wait_for_status(&mut app, "Connected");
    app
}

fn go_there(app: &mut Harnessed) {
    let home = app.home();
    app.cx
        .update(|cx| home.update(cx, |home, cx| home.select_machine(Some("pc"), cx)));
    app.wait_until("the folders there are listed", |cx| {
        home.read(cx).repos() == ["radio"]
    });
}

fn start_there(app: &mut Harnessed, text: &str) -> (Entity<Thread>, Entity<ThreadView>) {
    let (home, window) = (app.home(), app.window);
    window
        .update(&mut app.cx, |_, window, cx| {
            home.update(cx, |home, cx| home.type_and_submit(text, window, cx));
        })
        .unwrap();
    app.wait_until("the chat is on screen", |cx| {
        window.read(cx).active_thread().is_some()
    });
    let (thread, view) = app.active().unwrap();
    app.wait_until("the chat is read", |cx| !thread.read(cx).is_unread());
    (thread, view)
}

fn sent_first(app: &mut Harnessed, crew: &Crew) -> Message {
    app.wait_until("the message is there", |_| {
        let members = crew.0.lock().unwrap();
        members
            .first()
            .is_some_and(|member| !member.sent.is_empty())
    });
    crew.sent_to(0).remove(0)
}

fn wait_for_reply(app: &mut Harnessed, thread: &Entity<Thread>, wanted: &str) {
    app.wait_until(wanted, |cx| {
        let items = thread.read(cx).state().transcript().items();
        items
            .iter()
            .any(|item| matches!(&item.kind, ItemKind::AssistantMessage { text } if text == wanted))
    });
}

fn tell_settings(app: &mut Harnessed, event: SettingsEvent) {
    let window = app.window;
    app.cx.update(|cx| {
        let settings = window.read(cx).settings();
        settings.update(cx, |_, cx| cx.emit(event));
    });
    app.cx.run_until_parked();
}

fn id_of(app: &mut Harnessed, thread: &Entity<Thread>) -> ThreadId {
    app.cx
        .update(|cx| thread.read(cx).state().meta().id.clone())
}

#[test]
fn a_chat_runs_on_another_machine_with_what_was_attached_here() {
    let crew = Crew::default();
    let pc = Pc::new(&crew);
    let mut app = open_beside(&pc);
    let home = app.home();
    app.save_snapshot("machines-home-here.png", SIZE);
    go_there(&mut app);
    app.cx.update(|cx| {
        home.update(cx, |home, cx| {
            home.pick_repo(Some("radio"), cx);
            home.open(Some(HomeMenu::Machine), cx);
        });
    });
    app.save_snapshot("machines-home-menu.png", SIZE);
    app.cx
        .update(|cx| home.update(cx, |home, cx| home.open(None, cx)));
    app.save_snapshot("machines-home-there.png", SIZE);

    let picture = app.write_file("bear.png", PICTURE);
    let notes = app.write_file("notes.txt", b"walk north");
    let input = app.cx.update(|cx| home.read(cx).input());
    app.window
        .update(&mut app.cx, |_, window, cx| {
            input.update(cx, |input, cx| {
                input.attach_paths(&[picture, notes.clone()], window, cx);
            });
        })
        .unwrap();
    let (thread, _) = start_there(&mut app, "Where does it walk?");

    let sent = sent_first(&mut app, &crew);
    let files: Vec<&Path> = sent.files().collect();
    assert_eq!(files.len(), 1);
    assert!(files[0].starts_with(pc.dir.path()), "{files:?}");
    assert_ne!(files[0], notes);
    assert_eq!(std::fs::read(files[0]).unwrap(), b"walk north");
    let folder = crew.0.lock().unwrap()[0].options.working_dir.clone();
    assert_eq!(folder, pc.dir.path().join("git/radio"));

    let id = id_of(&mut app, &thread);
    assert!(app.store.list().unwrap().is_empty(), "nothing is kept here");
    assert_eq!(pc.store().list().unwrap()[0].id, id);
    let attached = sent_attachments(&mut app, &thread);
    let Attachment::Image { file, .. } = attached[0][0].clone() else {
        panic!("the picture is an image");
    };
    app.wait_until("the picture is back on this machine", |cx| {
        thread.read(cx).state().image_path(&file).is_some()
    });

    let blue = Picture::Inline {
        media_type: "image/png".into(),
        data: polar_core::message::encoded(&solid_png(40, 20, [0, 0, 255, 255])),
    };
    let item = Item {
        id: "chart".into(),
        kind: ItemKind::ToolCall {
            name: "Bash".into(),
            input: "plot route.csv".into(),
            status: ToolStatus::Succeeded,
            description: None,
            output: None,
            changes: Vec::new(),
            images: vec![blue],
        },
    };
    crew.emit(
        0,
        [
            HarnessEvent::ItemStarted { item: item.clone() },
            HarnessEvent::ItemCompleted { item },
        ],
    );
    crew.ask(0);
    app.wait_until("it asks here", |cx| {
        !thread.read(cx).state().transcript().requests().is_empty()
    });
    app.save_snapshot("machines-chat-asks.png", SIZE);
    app.cx.update(|cx| {
        thread.update(cx, |thread, cx| {
            let request = thread.state().transcript().requests()[0].id.clone();
            thread.respond(&request, Response::Decision(Decision::Accept), cx);
        });
    });
    app.wait_until("the answer has arrived", |cx| {
        thread.read(cx).state().transcript().requests().is_empty()
    });
    crew.reply(0, "It walks **north**.");
    app.wait_until("the turn ends", |cx| !thread.read(cx).state().is_working());
    wait_for_reply(&mut app, &thread, "It walks **north**.");
    app.save_snapshot("machines-chat.png", SIZE);
    let settings = std::fs::read_to_string(app._data.path().join("settings.json")).unwrap();
    assert!(settings.contains("\"last_machine\": \"pc\""), "{settings}");
}

#[test]
fn a_chat_goes_on_while_its_machine_cannot_be_reached() {
    let crew = Crew::default();
    let pc = Pc::new(&crew);
    let mut app = open_beside(&pc);
    go_there(&mut app);
    let (thread, view) = start_there(&mut app, "Walk to the coast");
    sent_first(&mut app, &crew);
    crew.say(0, "I am on my way.");
    wait_for_reply(&mut app, &thread, "I am on my way.");

    pc.unplug();
    wait_for_status(&mut app, "timed out");
    app.type_in_chat(&view, "Are you there?");
    app.cx.update(|cx| {
        let text = view.read(cx).input_text(cx);
        assert_eq!(text, "Are you there?", "a message that cannot go is kept");
        let problem = thread.read(cx).problem().unwrap();
        assert_eq!(problem, "pc is not connected right now.");
    });
    app.save_snapshot("machines-offline.png", SIZE);
    crew.reply(0, "I am at the coast.");
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.new_chat(window, cx);
        })
        .unwrap();
    app.save_snapshot("machines-home-offline.png", SIZE);

    pc.plug_in();
    tell_settings(&mut app, SettingsEvent::MachineRetried("pc".into()));
    wait_for_status(&mut app, "Connected");
    wait_for_reply(&mut app, &thread, "I am at the coast.");
    app.cx.update(|cx| {
        assert_eq!(view.read(cx).input_text(cx), "Are you there?");
        assert!(!thread.read(cx).state().is_working());
    });
    let id = id_of(&mut app, &thread);
    open_chat(&mut app, &id);
    app.press("enter");
    app.wait_until("the kept message is sent", |_| crew.sent_to(0).len() == 2);
}

#[test]
fn chats_from_before_are_listed_searched_changed_and_deleted_there() {
    let crew = Crew::default();
    let pc = Pc::new(&crew);
    let mut app = open_beside(&pc);
    go_there(&mut app);
    let (thread, _) = start_there(&mut app, "Tune the radio");
    sent_first(&mut app, &crew);
    crew.reply(0, "It plays seventeen megahertz.");
    wait_for_reply(&mut app, &thread, "It plays seventeen megahertz.");
    let id = id_of(&mut app, &thread);
    drop((thread, app));

    let mut app = open_beside(&pc);
    let window = app.window;
    let titles = |cx: &mut App| {
        let threads = window.read(cx).threads();
        threads
            .iter()
            .map(|meta| (meta.title.clone(), meta.machine.clone()))
            .collect::<Vec<_>>()
    };
    let there = Some("pc".to_owned());
    app.cx
        .update(|cx| assert_eq!(titles(cx), [("Tune the radio".into(), there.clone())]));
    with_app_keys(&mut app);
    app.press("cmd-k M e g a h e r t z");
    app.cx.advance_clock(Duration::from_millis(100));
    app.wait_until("the words are found there", |cx| {
        window
            .read(cx)
            .found()
            .is_some_and(|found| found.len() == 1)
    });
    app.save_snapshot("machines-search.png", SIZE);

    let (thread, _) = open_chat(&mut app, &id);
    wait_for_reply(&mut app, &thread, "It plays seventeen megahertz.");
    app.window
        .update(&mut app.cx, |workspace, _, cx| {
            workspace.set_completed(&id, true, cx);
        })
        .unwrap();
    app.wait_until("the change is listed", |cx| {
        window.read(cx).threads()[0].is_completed()
    });
    assert!(pc.store().list().unwrap()[0].is_completed());

    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.ask_to_delete(id, window, cx);
        })
        .unwrap();
    app.save_snapshot("machines-delete.png", SIZE);
    app.press("enter");
    app.wait_until("the chat is gone", |cx| titles(cx).is_empty());
    assert!(pc.store().list().unwrap().is_empty());
    assert!(app.active().is_none(), "the home screen is back");
}

#[test]
fn a_file_there_is_shown_here_and_the_browser_stays_shut() {
    let crew = Crew::default();
    let sockets = tempfile::tempdir().unwrap();
    let socket = sockets.path().join("pc.sock");
    let pc = Pc::with_tools(Arc::new(crew.clone()), |_| {
        Some(polar_engine::AppTools::start_at(socket, "/usr/bin/false".into()).unwrap())
    });
    std::fs::write(pc.dir.path().join("git/plan.md"), "# The plan\n\nWalk.").unwrap();
    let mut app = open_beside(&pc);
    go_there(&mut app);
    let (home, base) = (app.home(), pc.dir.path().join("git"));
    app.cx
        .update(|cx| home.update(cx, |home, cx| home.pick_folder(Some(&base), cx)));
    let (thread, _) = start_there(&mut app, "Make a plan");
    sent_first(&mut app, &crew);
    let chat = id_of(&mut app, &thread);
    let server = crew.0.lock().unwrap()[0].options.tools.clone().unwrap();
    let toolbox = Toolbox::of(server, sockets, chat);

    let shown = toolbox.call(&mut app, "file_open", json!({ "path": "plan.md" }));
    assert!(!shown.is_error, "{}", text_of(&shown));
    let window = app.window;
    app.wait_until("the plan is shown", |cx| {
        let panel = window.read(cx).active_panel();
        let file = panel.and_then(|(panel, _)| panel.read(cx).file());
        file.is_some_and(|file| file.read(cx).document().is_some())
    });
    app.save_snapshot("machines-file.png", SIZE);

    let refused = toolbox.call(
        &mut app,
        "browser_navigate",
        json!({ "url": "http://localhost:3000" }),
    );
    assert!(refused.is_error);
    let why = text_of(&refused);
    assert!(why.contains("off for chats on pc"), "{why}");

    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            let link = FileLink {
                path: "/etc/hosts-that-is-not-there".into(),
                line: None,
            };
            workspace.open_file(link, window, cx);
        })
        .unwrap();
    app.wait_until("the missing file is a problem", |cx| {
        let panel = window.read(cx).active_panel();
        let file = panel.and_then(|(panel, _)| panel.read(cx).file());
        file.is_some_and(|file| file.read(cx).problem().is_some())
    });
}

#[test]
fn a_machine_is_added_and_removed_in_the_settings() {
    const TALL: (f32, f32) = (1100., 1500.);
    let crew = Crew::default();
    let pc = Pc::new(&crew);
    let connect = pc.connect();
    let demo = Arc::new(ReplayHarness::demo(Duration::ZERO));
    let mut app = open_workspace_changed(
        vec![demo],
        TALL,
        |_| {},
        |options| {
            options.connect = connect;
        },
    );
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.open_settings(window, cx);
        })
        .unwrap();
    let window = app.window;
    let settings = app.cx.update(|cx| window.read(cx).settings());
    let add = |app: &mut Harnessed, ssh: &str| {
        app.window
            .update(&mut app.cx, |_, window, cx| {
                settings.update(cx, |settings, cx| {
                    settings.type_machine(ssh, "~/git", window, cx);
                });
            })
            .unwrap();
        app.cx.run_until_parked();
    };
    let scroll_down = |app: &mut Harnessed| {
        app.mouse(gpui::ScrollEvent {
            position: point(px(550.), px(750.)),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-2000.))),
            ..Default::default()
        });
    };
    add(&mut app, "-oProxyCommand=evil");
    assert_eq!(status(&mut app), "");
    scroll_down(&mut app);
    app.save_snapshot("machines-settings-refused.png", TALL);
    add(&mut app, "me@pc");
    wait_for_status(&mut app, "Connected");
    scroll_down(&mut app);
    app.save_snapshot("machines-settings.png", TALL);
    pc.unplug();
    wait_for_status(&mut app, "timed out");
    scroll_down(&mut app);
    app.save_snapshot("machines-settings-offline.png", TALL);

    let file = app._data.path().join("settings.json");
    let saved = || std::fs::read_to_string(&file).unwrap();
    assert!(saved().contains("me@pc"));
    tell_settings(&mut app, SettingsEvent::MachineRemoved("pc".into()));
    assert!(!saved().contains("me@pc"));
    assert_eq!(status(&mut app), "");
}

fn new_chat(app: &mut Harnessed) {
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.new_chat(window, cx)
        })
        .unwrap();
    app.cx.run_until_parked();
}

fn open_draft(app: &mut Harnessed, title: &str) {
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            let id = workspace.draft_called(title, cx).expect("it is listed");
            workspace.open_draft(&id, window, cx);
        })
        .unwrap();
    app.cx.run_until_parked();
}

fn draft_for(machine: &str, folder: &Path) -> Choices {
    Choices {
        harness: Some(HarnessId::new("claude")),
        pick: ModelPick::default(),
        permission_mode: PermissionMode::Plan,
        folder: Some(folder.to_owned()),
        repo: None,
        new_worktree: false,
        machine: Some(machine.into()),
    }
}

#[test]
fn a_draft_reopens_on_the_machine_it_was_written_for() {
    let crew = Crew::default();
    let pc = Pc::new(&crew);
    let mut app = open_beside(&pc);
    let home = app.home();
    go_there(&mut app);
    app.cx
        .update(|cx| home.update(cx, |home, cx| home.pick_repo(Some("radio"), cx)));
    app.press("t u n e");
    new_chat(&mut app);
    app.cx
        .update(|cx| home.update(cx, |home, cx| home.select_machine(None, cx)));

    open_draft(&mut app, "tune");
    app.wait_until("the folders there are listed", |cx| {
        home.read(cx).repos() == ["radio"]
    });
    app.cx.update(|cx| {
        let home = home.read(cx);
        assert_eq!((home.machine(), home.repo()), (Some("pc"), Some("radio")));
    });
    app.save_snapshot("machines-draft.png", SIZE);
    app.press("enter");
    assert_eq!(sent_first(&mut app, &crew).text, "tune");
    let folder = crew.0.lock().unwrap()[0].options.working_dir.clone();
    assert_eq!(folder, pc.dir.path().join("git/radio"));
    let window = app.window;
    app.wait_until("the draft is gone", |cx| {
        window.read(cx).draft_titles(cx).is_empty()
    });
}

#[test]
fn a_draft_keeps_its_choices_until_its_machine_can_be_reached() {
    let crew = Crew::default();
    let pc = Pc::new(&crew);
    pc.unplug();
    let waits = ThreadId::generate();
    let radio = pc.dir.path().join("git/radio");
    let (there, gone) = (radio.clone(), Path::new("/attic/git/radio"));
    let demo = Arc::new(ReplayHarness::demo(Duration::ZERO));
    let known = pc.known();
    let mut app = open_workspace_changed(
        vec![demo],
        SIZE,
        |_| {},
        |options| {
            known(options);
            for (id, text, machine, folder) in [
                (waits.clone(), "Tune the radio", "pc", there.as_path()),
                (ThreadId::generate(), "Old plans", "attic", gone),
            ] {
                let choices = draft_for(machine, folder);
                options.drafts.keep(&id, &text.into(), choices).unwrap();
            }
        },
    );
    wait_for_status(&mut app, "timed out");
    let home = app.home();

    open_draft(&mut app, "Old plans");
    app.cx.update(|cx| {
        let home = home.read(cx);
        assert_eq!((home.machine(), home.repo()), (None, None));
        let problem = home.problem().unwrap();
        assert!(problem.contains("attic was removed"), "{problem}");
    });
    app.save_snapshot("machines-draft-removed.png", SIZE);

    open_draft(&mut app, "Tune the radio");
    new_chat(&mut app);
    let kept = Drafts::open(app._data.path()).unwrap();
    assert_eq!(kept.get(&waits).unwrap().choices, draft_for("pc", &radio));

    open_draft(&mut app, "Tune the radio");
    pc.plug_in();
    tell_settings(&mut app, SettingsEvent::MachineRetried("pc".into()));
    wait_for_status(&mut app, "Connected");
    app.cx.update(|cx| {
        let home = home.read(cx);
        assert_eq!((home.machine(), home.repo()), (Some("pc"), Some("radio")));
        assert_eq!(home.permission_mode(), PermissionMode::Plan);
    });
    app.press("enter");
    assert_eq!(sent_first(&mut app, &crew).text, "Tune the radio");
}
