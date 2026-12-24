use std::io::BufReader;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use polar_core::{Choices, FileLink, GitRoute, Image as Picture, Load, Machine, ModelPick};
use polar_remote::{
    BUILD, Connector, Found, Host, HostKey, HostOptions, KnownHost, Link, Look, SetUp, Ssh, Wire,
};
use serde_json::json;

use super::chats::{Crew, chat_beside, open_chat};
use super::*;
use crate::add_machine_view::AddMachineView;
use crate::settings_view::SettingsEvent;

const SIZE: (f32, f32) = (1100., 720.);

const PC_LOAD: Load = Load {
    cores: 16,
    busy_cores: 0.5,
    memory: 64 << 30,
    free_memory: 50 << 30,
};

pub(super) struct Pc {
    pub(super) dir: tempfile::TempDir,
    host: Host,
    plugged: Mutex<Vec<UnixStream>>,
    is_out: AtomicBool,
    load: Arc<Mutex<Option<Load>>>,
    is_slow: Arc<AtomicBool>,
}

pub(super) struct NoSsh;

impl SetUp for NoSsh {
    fn known_hosts(&self) -> Vec<KnownHost> {
        Vec::new()
    }

    fn route(&self, _: &Ssh) -> GitRoute {
        GitRoute::local()
    }

    fn look(&self, ssh: &Ssh) -> anyhow::Result<Look> {
        anyhow::bail!("{} cannot be reached from a test", ssh.host())
    }

    fn trust(&self, _: &Ssh, _: &HostKey) -> anyhow::Result<()> {
        anyhow::bail!("a test trusts nobody")
    }

    fn install(&self, _: &Ssh, _: &Found) -> anyhow::Result<()> {
        anyhow::bail!("a test installs nothing")
    }
}

pub(super) struct Unboxed {
    is_known: AtomicBool,
    build: Mutex<Option<String>>,
    pub(super) installs: Mutex<usize>,
}

impl Unboxed {
    pub(super) fn with_build(build: Option<&str>) -> Arc<Self> {
        Arc::new(Self {
            is_known: AtomicBool::new(false),
            build: Mutex::new(build.map(str::to_owned)),
            installs: Mutex::new(0),
        })
    }
}

impl SetUp for Unboxed {
    fn known_hosts(&self) -> Vec<KnownHost> {
        [("pc", Some("pc.local")), ("attic", None)]
            .map(|(alias, address)| KnownHost {
                alias: alias.into(),
                address: address.map(str::to_owned),
            })
            .into()
    }

    fn route(&self, _: &Ssh) -> GitRoute {
        GitRoute::local()
    }

    fn look(&self, _: &Ssh) -> anyhow::Result<Look> {
        if !self.is_known.load(Ordering::SeqCst) {
            return Ok(Look::UnknownKey(HostKey {
                kind: "ED25519".into(),
                fingerprint: "SHA256:uNiVztksCsDhcc0u9e8BgrJXVGDaO6JmXH5+3NlvEeY".into(),
                lines: "pc ssh-ed25519 AAAA\n".into(),
            }));
        }
        Ok(Look::Found(Found {
            system: "Linux x86_64".into(),
            build: self.build.lock().unwrap().clone(),
            has_git: true,
        }))
    }

    fn trust(&self, _: &Ssh, _: &HostKey) -> anyhow::Result<()> {
        self.is_known.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn install(&self, _: &Ssh, _: &Found) -> anyhow::Result<()> {
        *self.build.lock().unwrap() = Some(BUILD.to_owned());
        *self.installs.lock().unwrap() += 1;
        Ok(())
    }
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
        let load = Arc::new(Mutex::new(Some(PC_LOAD)));
        let is_slow = Arc::new(AtomicBool::new(false));
        let (measured, waits) = (load.clone(), is_slow.clone());
        let options = HostOptions {
            load: Arc::new(move || {
                while waits.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(2));
                }
                let load = *measured.lock().unwrap();
                load.ok_or_else(|| anyhow::anyhow!("this machine cannot say how busy it is"))
            }),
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
            load,
            is_slow,
        })
    }

    fn set_load(&self, load: Option<Load>) {
        *self.load.lock().unwrap() = load;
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
                host_build: None,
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

fn adding(app: &mut Harnessed) -> Entity<AddMachineView> {
    let window = app.window;
    app.cx
        .update(|cx| window.read(cx).adding_machine())
        .expect("a machine is being added")
}

fn in_dialog(
    app: &mut Harnessed,
    act: impl FnOnce(&mut AddMachineView, &mut gpui::Context<AddMachineView>),
) {
    let view = adding(app);
    app.cx.update(|cx| view.update(cx, act));
}

fn open_settings(app: &mut Harnessed) {
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.open_settings(window, cx);
        })
        .unwrap();
}

#[test]
fn a_side_chat_and_the_folder_of_a_chat_there_are_shown_here() {
    let crew = Crew::default();
    let pc = Pc::new(&crew);
    let radio = pc.dir.path().join("git/radio");
    std::fs::write(radio.join("dial.rs"), "fn dial() {}\n").unwrap();
    git(&radio, &["init", "-q", "-b", "main"]);
    git(&radio, &["add", "."]);
    git(&radio, &["commit", "-q", "-m", "First"]);
    std::fs::write(radio.join("dial.rs"), "fn dial() { turn() }\n").unwrap();

    let mut app = open_beside(&pc);
    with_app_keys(&mut app);
    go_there(&mut app);
    let home = app.home();
    app.cx
        .update(|cx| home.update(cx, |home, cx| home.pick_repo(Some("radio"), cx)));
    let (thread, _) = start_there(&mut app, "Tune the radio");
    sent_first(&mut app, &crew);
    crew.reply(0, "It is tuned to 98.2.");
    wait_for_reply(&mut app, &thread, "It is tuned to 98.2.");

    app.press("cmd-shift-g");
    let (panel, _) = panel_of(&mut app);
    let changes = app.cx.update(|cx| panel.read(cx).changes()).unwrap();
    app.wait_until("the changes there are shown", |cx| {
        let told = changes.read(cx).told();
        told.contains(&"fn dial() { turn() }".to_owned())
    });
    app.press("cmd-shift-f");
    let files = app.cx.update(|cx| panel.read(cx).files()).unwrap();
    app.wait_until("the files there are listed", |cx| {
        files.read(cx).told() == ["dial.rs"]
    });

    app.press("cmd-;");
    let side = chat_beside(&mut app).unwrap();
    app.save_snapshot("machines-side-chat-empty.png", SIZE);
    assert_eq!(pc.store().list().unwrap().len(), 1, "nothing is kept yet");
    app.press("w h y enter");
    app.wait_until("it has started there", |_| {
        let members = crew.0.lock().unwrap();
        members.len() == 2 && !members[1].sent.is_empty()
    });
    let sent = crew.sent_to(1).remove(0);
    assert_eq!(sent.text, "why");
    let history = sent.history.unwrap_or_default();
    assert!(history.contains("It is tuned to 98.2."), "{history}");
    assert_eq!(crew.0.lock().unwrap()[1].options.working_dir, radio);
    crew.reply(1, "Because of the noise.");
    let window = app.window;
    let side = app.cx.update(|cx| {
        let chat = side.read(cx).chat(cx);
        window.read(cx).thread(&chat).unwrap()
    });
    wait_for_reply(&mut app, &side, "Because of the noise.");
    app.wait_until("both are listed", |cx| window.read(cx).threads().len() == 2);
    app.save_snapshot("machines-side-chat.png", SIZE);
}

#[test]
fn a_machine_is_set_up_from_the_settings_and_removed_again() {
    const TALL: (f32, f32) = (1100., 1500.);
    let crew = Crew::default();
    let pc = Pc::new(&crew);
    std::fs::create_dir_all(pc.dir.path().join("music")).unwrap();
    let connect = pc.connect();
    let set_up = Unboxed::with_build(None);
    let demo = Arc::new(ReplayHarness::demo(Duration::ZERO));
    let mut app = open_workspace_changed(
        vec![demo],
        TALL,
        |_| {},
        |options| {
            options.connect = connect;
            options.set_up = set_up.clone();
        },
    );
    open_settings(&mut app);
    tell_settings(&mut app, SettingsEvent::MachineWanted);
    let view = adding(&mut app);
    app.wait_until("the machines ssh knows are listed", |cx| {
        view.read(cx).offered_hosts() == ["pc", "attic"]
    });
    app.save_snapshot("machines-add.png", SIZE);
    in_dialog(&mut app, |view, cx| {
        view.connect_with("-oProxyCommand=evil", cx);
        assert!(view.problem().unwrap().contains("not the name"));
    });
    app.save_snapshot("machines-add-refused.png", SIZE);

    in_dialog(&mut app, |view, cx| view.connect_with("me@pc", cx));
    app.wait_until("its key is shown", |cx| view.read(cx).asks_about_key());
    assert_eq!(*set_up.installs.lock().unwrap(), 0);
    app.save_snapshot("machines-add-key.png", SIZE);
    in_dialog(&mut app, AddMachineView::accept_key);
    let git = pc.dir.path().join("git");
    app.wait_until("the usual folder is open", |cx| {
        view.read(cx).folder() == Some(git.as_path())
    });
    assert_eq!(*set_up.installs.lock().unwrap(), 1);
    app.save_snapshot("machines-add-folder.png", SIZE);
    in_dialog(&mut app, AddMachineView::use_folder);
    wait_for_status(&mut app, "Connected");

    let scroll_down = |app: &mut Harnessed| {
        app.mouse(gpui::ScrollEvent {
            position: point(px(550.), px(750.)),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-2000.))),
            ..Default::default()
        });
    };
    scroll_down(&mut app);
    app.save_snapshot("machines-settings.png", TALL);
    pc.unplug();
    wait_for_status(&mut app, "timed out");
    scroll_down(&mut app);
    app.save_snapshot("machines-settings-offline.png", TALL);

    let file = app._data.path().join("settings.json");
    let saved = || std::fs::read_to_string(&file).unwrap();
    assert!(saved().contains("me@pc") && saved().contains("~/git"));
    assert!(saved().contains(BUILD));

    tell_settings(&mut app, SettingsEvent::MachineWanted);
    in_dialog(&mut app, |view, cx| {
        view.connect_with("me@pc", cx);
        assert!(view.problem().unwrap().contains("already added as pc"));
    });
    app.press("escape");
    tell_settings(&mut app, SettingsEvent::MachineRemoved("pc".into()));
    assert!(!saved().contains("me@pc"));
    assert_eq!(status(&mut app), "");
}

#[test]
fn a_host_that_somebody_else_updated_is_only_replaced_when_asked() {
    let crew = Crew::default();
    let pc = Pc::new(&crew);
    let set_up = Unboxed::with_build(Some("from another Mac"));
    set_up.is_known.store(true, Ordering::SeqCst);
    let demo = Arc::new(ReplayHarness::demo(Duration::ZERO));
    let mut app = open_workspace_changed(
        vec![demo],
        SIZE,
        |_| {},
        |options| {
            options.connect = pc.connect();
            options.set_up = set_up.clone();
        },
    );
    open_settings(&mut app);
    tell_settings(&mut app, SettingsEvent::MachineWanted);
    let view = adding(&mut app);
    in_dialog(&mut app, |view, cx| view.connect_with("pc", cx));
    app.wait_until("it asks first", |cx| view.read(cx).offers_update());
    assert_eq!(*set_up.installs.lock().unwrap(), 0);
    app.save_snapshot("machines-add-other-version.png", SIZE);
    in_dialog(&mut app, AddMachineView::accept_update);
    app.wait_until("the folders are listed", |cx| {
        view.read(cx).folder().is_some()
    });
    assert_eq!(*set_up.installs.lock().unwrap(), 1);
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
        brings: None,
        any_machine: false,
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

fn take_jobradar_there(app: &mut Harnessed) {
    let home = app.home();
    app.cx.update(|cx| {
        home.update(cx, |home, cx| {
            home.pick_repo(Some("jobradar"), cx);
            home.select_machine(Some("pc"), cx);
        });
    });
}

fn open_with_repo_here(pc: &Arc<Pc>) -> (Harnessed, PathBuf) {
    let demo = Arc::new(ReplayHarness::demo(Duration::ZERO));
    let known = pc.known();
    let mut app = open_workspace_changed(
        vec![demo],
        SIZE,
        |_| {},
        |options| {
            known(options);
            options.set_up = Arc::new(NoSsh);
        },
    );
    wait_for_status(&mut app, "Connected");
    let repo = make_repository(app._data.path());
    (app, repo)
}

fn send(app: &mut Harnessed, text: &str) {
    let home = app.home();
    app.window
        .update(&mut app.cx, |_, window, cx| {
            home.update(cx, |home, cx| home.type_and_submit(text, window, cx));
        })
        .unwrap();
}

fn wait_for_place(app: &mut Harnessed, wanted: &str) {
    let home = app.home();
    app.wait_until(wanted, |cx| home.read(cx).place_shown() == wanted);
}

#[test]
fn a_repo_only_this_mac_has_is_copied_with_the_first_message() {
    let crew = Crew::default();
    let pc = Pc::new(&crew);
    let (mut app, repo) = open_with_repo_here(&pc);
    std::fs::write(repo.join("notes.txt"), "not committed").unwrap();
    std::fs::write(repo.join(".gitignore"), ".env\n").unwrap();
    std::fs::write(repo.join(".worktreeinclude"), ".env\n").unwrap();
    std::fs::write(repo.join(".env"), "KEY=1").unwrap();
    take_jobradar_there(&mut app);
    wait_for_place(&mut app, "Will be copied to pc");
    let home = app.home();
    app.cx
        .update(|cx| assert_eq!(home.read(cx).repo(), Some("jobradar")));
    app.save_snapshot("machines-repo-missing.png", SIZE);

    send(&mut app, "Fix the radar");
    let window = app.window;
    app.wait_until("it asks what to send", |cx| {
        window.read(cx).is_asking_what_to_send()
    });
    app.save_snapshot("machines-repo-question.png", SIZE);
    let there = pc.dir.path().join("git/jobradar");
    assert!(!there.exists(), "nothing is sent before the answer");
    app.press("escape");
    app.cx.update(|cx| {
        assert_eq!(home.read(cx).input_text(cx), "Fix the radar");
        assert!(home.read(cx).problem().is_none());
    });

    app.press("enter");
    app.wait_until("it asks again", |cx| {
        window.read(cx).is_asking_what_to_send()
    });
    app.window
        .update(&mut app.cx, |workspace, _, cx| {
            workspace.send_changes_too(cx)
        })
        .unwrap();
    app.press("enter");
    assert_eq!(sent_first(&mut app, &crew).text, "Fix the radar");
    let folder = crew.0.lock().unwrap()[0].options.working_dir.clone();
    assert_eq!(folder, there);
    let read = |name: &str| std::fs::read_to_string(there.join(name)).unwrap();
    assert_eq!(read("notes.txt"), "not committed");
    assert_eq!(read(".env"), "KEY=1");
    assert_eq!(
        git(&there, &["rev-parse", "HEAD"]),
        git(&repo, &["rev-parse", "HEAD"])
    );
}

#[test]
fn a_repo_both_have_gets_the_commits_from_here_and_gives_the_work_back() {
    let crew = Crew::default();
    let pc = Pc::new(&crew);
    let (mut app, repo) = open_with_repo_here(&pc);
    let there = pc.dir.path().join("git/jobradar");
    let (from, to) = (repo.display().to_string(), there.display().to_string());
    git(pc.dir.path(), &["clone", "-q", &from, &to]);
    git(&there, &["remote", "remove", "origin"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "Second"]);

    take_jobradar_there(&mut app);
    wait_for_place(&mut app, "New worktree from main on this Mac");
    app.save_snapshot("machines-repo-there.png", SIZE);
    send(&mut app, "Fix the radar");
    sent_first(&mut app, &crew);
    let folder = crew.0.lock().unwrap()[0].options.working_dir.clone();
    assert_ne!(folder, there);
    assert_eq!(git(&folder, &["log", "-1", "--format=%s"]), "Second");
    assert_eq!(git(&there, &["log", "-1", "--format=%s"]), "First");

    git(&folder, &["commit", "-q", "--allow-empty", "-m", "Fixed"]);
    let window = app.window;
    app.wait_until("the chat is on screen", |cx| {
        window.read(cx).active_thread().is_some()
    });
    let (thread, _) = app.active().unwrap();
    app.wait_until("the chat is read", |cx| !thread.read(cx).is_unread());
    let id = id_of(&mut app, &thread);
    app.window
        .update(&mut app.cx, |workspace, _, cx| {
            workspace.bring_back_now(&id, cx)
        })
        .unwrap();
    app.wait_until("the branch is here", |cx| {
        let notice = window.read(cx).notice();
        notice.is_some_and(|notice| notice.contains("It is now the branch"))
    });
    app.save_snapshot("machines-brought-back.png", SIZE);
    let branch = git(&folder, &["branch", "--show-current"]);
    assert_eq!(git(&repo, &["log", "-1", "--format=%s", &branch]), "Fixed");
    assert_eq!(git(&repo, &["log", "-1", "--format=%s", "main"]), "Second");
}

#[test]
fn any_machine_takes_back_a_repo_that_was_to_be_copied() {
    let crew = Crew::default();
    let pc = Pc::new(&crew);
    let (mut app, _) = open_with_repo_here(&pc);
    take_jobradar_there(&mut app);
    wait_for_place(&mut app, "Will be copied to pc");
    let home = app.home();
    app.cx.update(|cx| {
        home.update(cx, |home, cx| home.select_any_machine(cx));
        let home = home.read(cx);
        assert!(home.is_for_any_machine());
        assert_eq!((home.machine(), home.repo()), (None, Some("jobradar")));
        assert_eq!(
            home.said_of(Some("pc")).as_deref(),
            Some("jobradar is not there.")
        );
    });
}

const IDLE: Load = Load {
    cores: 8,
    busy_cores: 0.,
    memory: 16 << 30,
    free_memory: 16 << 30,
};

fn open_for_any_machine(
    pc: &Arc<Pc>,
    crew: &Crew,
    change: impl FnOnce(&mut WorkspaceOptions),
) -> Harnessed {
    let known = pc.known();
    let here: Arc<dyn Harness> = Arc::new(crew.clone());
    let mut app = open_workspace_changed(
        vec![here],
        SIZE,
        |_| {},
        |options| {
            known(options);
            change(options);
        },
    );
    wait_for_status(&mut app, "Connected");
    let home = app.home();
    app.cx
        .update(|cx| home.update(cx, |home, cx| home.select_any_machine(cx)));
    app.wait_until("both machines are ready", |cx| {
        let home = home.read(cx);
        home.offered() == ["jobradar", "radio"]
            && home.knows_models_of(None)
            && home.knows_models_of(Some("pc"))
    });
    app
}

fn send_from_home(app: &mut Harnessed, text: &str) {
    let (home, window) = (app.home(), app.window);
    window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.new_chat(window, cx);
            home.update(cx, |home, cx| home.type_and_submit(text, window, cx));
        })
        .unwrap();
}

fn folder_of_chat(app: &mut Harnessed, crew: &Crew, at: usize) -> PathBuf {
    let home = app.home();
    app.wait_until("the chat has started", |cx| {
        let members = crew.0.lock().unwrap();
        let is_sent = members
            .get(at)
            .is_some_and(|member| !member.sent.is_empty());
        is_sent && !home.read(cx).is_starting()
    });
    crew.0.lock().unwrap()[at].options.working_dir.clone()
}

fn starts_on_pc(app: &mut Harnessed, crew: &Crew, pc: &Pc, text: &str) -> bool {
    let at = crew.0.lock().unwrap().len();
    send_from_home(app, text);
    let folder = folder_of_chat(app, crew, at);
    let window = app.window;
    app.wait_until("the chat is at work", |cx| {
        let workspace = window.read(cx);
        workspace.chats_working_on(None, cx) + workspace.chats_working_on(Some("pc"), cx) > at
    });
    folder.starts_with(pc.dir.path())
}

#[test]
fn a_chat_for_any_machine_starts_where_there_is_the_most_room() {
    let crew = Crew::default();
    let pc = Pc::new(&crew);
    let mut app = open_for_any_machine(&pc, &crew, |_| {});
    let home = app.home();
    app.cx
        .update(|cx| home.update(cx, |home, cx| home.open_machines(cx)));
    app.save_frame("machines-home-any-measuring.png", SIZE);
    app.wait_until("both say how busy they are", |cx| {
        let home = home.read(cx);
        home.load_of(None) == Some(MAC_LOAD) && home.load_of(Some("pc")) == Some(PC_LOAD)
    });
    app.save_snapshot("machines-home-any-menu.png", SIZE);
    app.cx
        .update(|cx| home.update(cx, |home, cx| home.open(None, cx)));
    app.save_snapshot("machines-home-any.png", SIZE);

    assert!(starts_on_pc(&mut app, &crew, &pc, "Tune the radio"));
    let settings = std::fs::read_to_string(app._data.path().join("settings.json")).unwrap();
    assert!(settings.contains("\"any_machine\": true"), "{settings}");
    assert!(settings.contains("\"last_machine\": \"pc\""), "{settings}");
    assert!(app.store.list().unwrap().is_empty(), "nothing is kept here");

    pc.set_load(Some(Load {
        busy_cores: 15.5,
        ..PC_LOAD
    }));
    assert!(!starts_on_pc(&mut app, &crew, &pc, "Feed the bear"));
    assert_eq!(app.store.list().unwrap().len(), 1);

    pc.set_load(None);
    assert!(
        !starts_on_pc(&mut app, &crew, &pc, "Count the fish"),
        "one that cannot say how busy it is comes last"
    );
}

#[test]
fn a_chat_at_work_counts_before_the_load_shows_it() {
    let crew = Crew::default();
    let pc = Pc::new(&crew);
    pc.set_load(Some(IDLE));
    let mut app = open_for_any_machine(&pc, &crew, |options| {
        options.read_load = Arc::new(|| Ok(IDLE));
    });
    assert!(
        !starts_on_pc(&mut app, &crew, &pc, "One"),
        "this Mac comes first when both have the same room"
    );
    assert!(
        starts_on_pc(&mut app, &crew, &pc, "Two"),
        "this Mac has a chat at work now"
    );
    assert!(!starts_on_pc(&mut app, &crew, &pc, "Three"));
}

#[test]
fn a_chat_for_any_machine_only_starts_where_its_repo_is() {
    let crew = Crew::default();
    let pc = Pc::new(&crew);
    let mut app = open_for_any_machine(&pc, &crew, |_| {});
    let home = app.home();
    app.cx.update(|cx| {
        home.update(cx, |home, cx| home.pick_repo(Some("jobradar"), cx));
        let said = home.read(cx).said_of(Some("pc"));
        assert_eq!(said.as_deref(), Some("jobradar is not there."));
    });
    assert!(
        !starts_on_pc(&mut app, &crew, &pc, "Find a job"),
        "pc has more room, but no such repo"
    );
    let here = app._data.path().join("workspace/jobradar");
    assert_eq!(crew.0.lock().unwrap()[0].options.working_dir, here);

    pc.set_load(Some(Load {
        busy_cores: 15.5,
        ..PC_LOAD
    }));
    app.cx.update(|cx| {
        home.update(cx, |home, cx| home.pick_repo(Some("radio"), cx));
        let home = home.read(cx);
        assert_eq!((home.machine(), home.repo()), (Some("pc"), Some("radio")));
        assert!(home.is_for_any_machine());
        assert_eq!(home.said_of(None).as_deref(), Some("radio is not there."));
    });
    assert!(
        starts_on_pc(&mut app, &crew, &pc, "Tune it"),
        "pc is busy, but only it has the repo"
    );
    let there = pc.dir.path().join("git/radio");
    assert_eq!(crew.0.lock().unwrap()[1].options.working_dir, there);
}

#[test]
fn any_machine_leaves_out_one_that_cannot_be_reached() {
    let crew = Crew::default();
    let pc = Pc::new(&crew);
    let mut app = open_for_any_machine(&pc, &crew, |options| {
        options.any_machine = true;
        options.last_machine = Some("pc".into());
    });
    let home = app.home();
    app.cx.update(|cx| {
        let home = home.read(cx);
        assert!(
            home.is_for_any_machine(),
            "it was the choice of the last chat"
        );
        assert_eq!(home.machine(), None, "pc was not connected yet");
    });
    app.cx
        .update(|cx| home.update(cx, |home, cx| home.pick_repo(Some("radio"), cx)));
    app.cx
        .update(|cx| assert_eq!(home.read(cx).machine(), Some("pc")));

    pc.unplug();
    wait_for_status(&mut app, "timed out");
    app.cx.update(|cx| {
        let home = home.read(cx);
        assert!(home.is_for_any_machine());
        assert_eq!((home.machine(), home.repo()), (None, None));
        assert_eq!(home.offered(), ["jobradar"]);
    });
    app.save_snapshot("machines-home-any-offline.png", SIZE);
    assert!(!starts_on_pc(&mut app, &crew, &pc, "Anyone there?"));
}

#[test]
fn a_machine_that_does_not_answer_in_time_is_passed_over() {
    let crew = Crew::default();
    let pc = Pc::new(&crew);
    let mut app = open_for_any_machine(&pc, &crew, |_| {});
    let home = app.home();
    pc.is_slow.store(true, Ordering::SeqCst);
    send_from_home(&mut app, "Hello?");
    app.wait_until("this Mac has answered", |cx| home.read(cx).is_starting());
    app.cx.run_until_parked();
    assert!(crew.0.lock().unwrap().is_empty(), "it still waits for pc");
    app.save_snapshot("machines-home-looking.png", SIZE);

    app.cx.advance_clock(crate::home_view::ROOM_IS_KNOWN_WITHIN);
    let folder = folder_of_chat(&mut app, &crew, 0);
    pc.is_slow.store(false, Ordering::SeqCst);
    assert!(folder.starts_with(app._data.path()), "{folder:?}");
}

#[test]
fn a_draft_for_any_machine_reopens_for_any_machine() {
    let crew = Crew::default();
    let pc = Pc::new(&crew);
    let mut app = open_for_any_machine(&pc, &crew, |_| {});
    let home = app.home();
    app.press("t u n e");
    new_chat(&mut app);
    app.cx
        .update(|cx| home.update(cx, |home, cx| home.select_machine(Some("pc"), cx)));
    app.cx
        .update(|cx| assert!(!home.read(cx).is_for_any_machine()));

    open_draft(&mut app, "tune");
    app.cx.update(|cx| {
        let home = home.read(cx);
        assert!(home.is_for_any_machine());
        assert_eq!(home.machine(), None);
    });
    let kept = Drafts::open(app._data.path()).unwrap();
    assert!(kept.iter().next().unwrap().choices.any_machine);
    app.press("enter");
    let folder = folder_of_chat(&mut app, &crew, 0);
    assert!(folder.starts_with(pc.dir.path()), "pc has the most room");
}

#[test]
fn a_message_that_mentions_a_chat_stays_on_that_chats_machine() {
    let crew = Crew::default();
    let pc = Pc::new(&crew);
    let mut app = open_for_any_machine(&pc, &crew, |_| {});
    let (home, window) = (app.home(), app.window);
    let input = app.cx.update(|cx| home.read(cx).input());
    let mentioned = ChatRef {
        id: ThreadId::generate(),
        title: "Old plans".into(),
    };
    let message = Message {
        text: "Go on from there".into(),
        uploads: vec![polar_core::Upload::Chat(mentioned)],
        ..Message::default()
    };
    window
        .update(&mut app.cx, |_, window, cx| {
            input.update(cx, |input, cx| {
                input.put_back(message, window, cx);
                input.submit(cx);
            });
        })
        .unwrap();
    let folder = folder_of_chat(&mut app, &crew, 0);
    assert!(
        folder.starts_with(app._data.path()),
        "pc has more room, but the chat that is mentioned is here"
    );
}
