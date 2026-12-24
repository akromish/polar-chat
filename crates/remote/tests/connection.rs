use std::collections::HashSet;
use std::io::{self, BufReader, Read};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use async_channel::Receiver;
use polar_core::{
    Cancel, ChatState, FollowUp, GitRoute, HarnessId, HarnessRegistry, Item, ItemKind, Load,
    Luggage, Message, Snapshot, ThreadId, ThreadMeta, ThreadStore, files,
};
use polar_engine::{Action, Taken};
use polar_harness_replay::ReplayHarness;
use polar_mcp::ToolOutput;
use polar_remote::wire::{ActReply, KeptFile, ToApp};
use polar_remote::{
    Ask, Bring, Connector, Greeting, Host, HostOptions, Link, LinkEvent, Naming, PROTOCOL,
    RemoteChat, Standing, Welcome, Wire, remote_harnesses, take_along,
};
use serde_json::{Value, json};

const PATIENCE: Duration = Duration::from_secs(10);
const LOAD: Load = Load {
    cores: 16,
    busy_cores: 0.5,
    memory: 64 << 30,
    free_memory: 50 << 30,
};
const REPLIES: usize = 3;
const PIECES: usize = 40;

fn long_turn() -> String {
    let mut lines = vec![json!({ "type": "turn_started" })];
    for reply in 0..REPLIES {
        let id = format!("msg-{reply}");
        let piece = |piece: usize| format!("{reply}.{piece} é ");
        let text: String = (0..PIECES).map(piece).collect();
        let item = |text: &str| json!({ "id": id, "kind": "assistant_message", "text": text });
        lines.push(json!({ "type": "item_started", "item": item("") }));
        lines.extend(
            (0..PIECES)
                .map(|at| json!({ "type": "text_delta", "item_id": id, "delta": piece(at) })),
        );
        lines.push(json!({ "type": "item_completed", "item": item(&text) }));
    }
    lines.push(json!({ "type": "turn_ended", "outcome": { "status": "completed" } }));
    let lines: Vec<String> = lines.iter().map(Value::to_string).collect();
    lines.join("\n")
}

struct Pc {
    dir: tempfile::TempDir,
    host: Mutex<Host>,
    script: String,
    delay: Duration,
}

fn started(dir: &tempfile::TempDir, script: &str, delay: Duration) -> Host {
    let script = script.to_owned();
    let options = HostOptions {
        store: ThreadStore::open(dir.path()).unwrap(),
        discover: Box::new(move || {
            let mut harnesses = HarnessRegistry::default();
            harnesses.register(Arc::new(
                ReplayHarness::from_jsonl(&script, delay)
                    .unwrap()
                    .with_title("A long story"),
            ));
            harnesses
        }),
        tools: None,
        home: dir.path().to_owned(),
        load: Arc::new(|| Ok(LOAD)),
    };
    Host::start(options).unwrap().0
}

impl Pc {
    fn new(script: &str, delay: Duration) -> Arc<Self> {
        let dir = tempfile::tempdir().unwrap();
        Arc::new(Self {
            host: Mutex::new(started(&dir, script, delay)),
            dir,
            script: script.to_owned(),
            delay,
        })
    }

    fn restart(&self) {
        *self.host.lock().unwrap() = started(&self.dir, &self.script, self.delay);
    }

    fn items(&self, chat: &ThreadId) -> Vec<Item> {
        let store = ThreadStore::open(self.dir.path()).unwrap();
        store.load_items(chat).unwrap()
    }

    fn new_chat(&self) -> ThreadMeta {
        ThreadMeta::new(
            ThreadId::generate(),
            "New chat",
            HarnessId::new(ReplayHarness::ID),
            self.dir.path().join("work"),
        )
    }
}

#[derive(Clone)]
struct Cable {
    pc: Arc<Pc>,
    plugged: Arc<Mutex<Option<UnixStream>>>,
    is_deaf: Arc<AtomicBool>,
    is_out: Arc<AtomicBool>,
    connected: Arc<AtomicUsize>,
}

struct Ear {
    stream: UnixStream,
    is_deaf: Arc<AtomicBool>,
}

impl Read for Ear {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            let size = self.stream.read(buffer)?;
            if size == 0 || !self.is_deaf.load(Ordering::SeqCst) {
                return Ok(size);
            }
        }
    }
}

impl Connector for Cable {
    fn connect(&self) -> Result<Wire> {
        if self.is_out.load(Ordering::SeqCst) {
            bail!("the cable is unplugged");
        }
        let (here, there) = UnixStream::pair()?;
        self.pc.host.lock().unwrap().serve(there)?;
        self.connected.fetch_add(1, Ordering::SeqCst);
        self.is_deaf.store(false, Ordering::SeqCst);
        *self.plugged.lock().unwrap() = Some(here.try_clone()?);
        let ear = Ear {
            stream: here.try_clone()?,
            is_deaf: self.is_deaf.clone(),
        };
        let writer = here.try_clone()?;
        Ok(Wire {
            reader: Box::new(BufReader::new(ear)),
            writer: Box::new(writer),
            starts_after: None,
            hang_up: Box::new(move || {
                here.shutdown(Shutdown::Both).ok();
                None
            }),
        })
    }
}

impl Cable {
    fn cut(&self) {
        if let Some(stream) = self.plugged.lock().unwrap().take() {
            stream.shutdown(Shutdown::Both).ok();
        }
    }
}

struct Mac {
    link: Link,
    events: Receiver<LinkEvent>,
    cable: Cable,
    welcome: Option<Welcome>,
    standing: Option<Standing>,
    chat: Option<RemoteChat>,
    watching: Option<ThreadId>,
    other: Vec<ToApp>,
}

impl Mac {
    fn connect(pc: &Arc<Pc>) -> Self {
        let mut mac = Self::new(pc, PROTOCOL);
        mac.until(|mac| mac.standing == Some(Standing::Online));
        mac
    }

    fn new(pc: &Arc<Pc>, protocol: u32) -> Self {
        let cable = Cable {
            pc: pc.clone(),
            plugged: Arc::default(),
            is_deaf: Arc::default(),
            is_out: Arc::default(),
            connected: Arc::default(),
        };
        let greeting = Greeting {
            protocol,
            client: ThreadId::generate().to_string(),
            folder: pc.dir.path().to_owned(),
            naming: Naming::default(),
        };
        let (link, events) = Link::open(cable.clone(), greeting);
        Self {
            link,
            events,
            cable,
            welcome: None,
            standing: None,
            chat: None,
            watching: None,
            other: Vec::new(),
        }
    }

    fn until(&mut self, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !done(self) {
            match self.events.try_recv() {
                Ok(event) => self.hear(event),
                Err(_) if Instant::now() > deadline => panic!("this never happened"),
                Err(_) => thread::sleep(Duration::from_millis(1)),
            }
        }
    }

    fn hear(&mut self, event: LinkEvent) {
        match event {
            LinkEvent::Standing(standing) => {
                self.standing = Some(standing);
            }
            LinkEvent::Welcome(welcome) => {
                self.welcome = Some(*welcome);
                if let Some(chat) = &self.watching {
                    self.link.watch(chat.clone());
                }
            }
            LinkEvent::Frame(ToApp::Watched { watched, .. }) => {
                let infos = &self.welcome.as_ref().unwrap().harnesses;
                let harnesses = remote_harnesses(infos, "pc", &self.link);
                self.chat = Some(RemoteChat::new("pc", *watched, harnesses, PathBuf::new()));
            }
            LinkEvent::Frame(ToApp::Chat { revision, news, .. }) => {
                let chat = self.chat.as_mut().expect("news follows a snapshot");
                chat.hear(revision, *news).expect("nothing is missing");
            }
            LinkEvent::Frame(frame) => self.other.push(frame),
        }
    }

    fn start(&mut self, meta: ThreadMeta, text: &str) -> ThreadId {
        let chat = meta.id.clone();
        self.link
            .ask::<()>(Ask::Start {
                meta: Box::new(meta),
                message: Message::from(text),
            })
            .wait()
            .unwrap();
        self.watching = Some(chat.clone());
        self.link.watch(chat.clone());
        self.until(|mac| mac.chat.is_some());
        chat
    }

    fn state(&self) -> &ChatState {
        self.chat.as_ref().unwrap().state()
    }

    fn submit(&self, chat: &ThreadId, text: &str) -> polar_remote::Reply<ActReply> {
        self.link.ask(Ask::Act {
            chat: chat.clone(),
            action: Action::Submit {
                message: Message::from(text),
                how: FollowUp::Queue,
            },
        })
    }
}

fn is_done(mac: &Mac) -> bool {
    !mac.state().is_busy() && !mac.state().transcript().items().is_empty()
}

fn said(items: &[Item]) -> Vec<&str> {
    items
        .iter()
        .filter_map(|item| match &item.kind {
            ItemKind::UserMessage { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_chat_runs_on_the_other_machine_and_is_followed_from_this_one() {
    let pc = Pc::new(&long_turn(), Duration::ZERO);
    let mut mac = Mac::connect(&pc);
    let chat = mac.start(pc.new_chat(), "Tell me a story");
    mac.until(is_done);
    assert_eq!(mac.state().transcript().items(), pc.items(&chat));

    let named = |mac: &Mac| mac.state().meta().title == "A long story";
    mac.until(named);
    assert_eq!(mac.state().harness_name(), "Replay");
    assert_eq!(mac.state().meta().machine.as_deref(), Some("pc"));
}

#[test]
fn a_connection_cut_during_a_turn_loses_nothing_and_doubles_nothing() {
    let pc = Pc::new(&long_turn(), Duration::from_millis(3));
    let mut mac = Mac::connect(&pc);
    let chat = mac.start(pc.new_chat(), "Tell me a story");
    let mut lengths = HashSet::new();
    for reply in 0..REPLIES {
        let until = PIECES / 3;
        mac.until(|mac| {
            let items = mac.state().transcript().items();
            items.iter().any(|item| {
                item.id.starts_with(&format!("msg-{reply}"))
                    && item.kind.streaming_text().map_or(0, str::len) > until
            })
        });
        assert!(mac.state().is_busy(), "the turn is still running");
        lengths.insert(mac.state().transcript().items().len());
        mac.cable.cut();
        mac.until(|mac| matches!(mac.standing, Some(Standing::Offline { .. })));
        mac.link.retry_now();
        mac.chat = None;
        mac.until(|mac| mac.chat.is_some());
    }
    mac.until(is_done);
    assert!(lengths.len() > 1, "the cuts came at different places");
    assert_eq!(mac.cable.connected.load(Ordering::SeqCst), 1 + REPLIES);
    let items = pc.items(&chat);
    assert_eq!(mac.state().transcript().items(), items);
    assert_eq!(said(&items), ["Tell me a story"]);
}

#[test]
fn a_message_whose_answer_got_lost_is_sent_once() {
    let pc = Pc::new(&long_turn(), Duration::ZERO);
    let mut mac = Mac::connect(&pc);
    let chat = mac.start(pc.new_chat(), "One");
    mac.until(is_done);

    mac.cable.is_deaf.store(true, Ordering::SeqCst);
    let sent = mac.submit(&chat, "Two");
    let deadline = Instant::now() + PATIENCE;
    while said(&pc.items(&chat)).len() < 2 {
        assert!(Instant::now() < deadline, "the message never arrived");
        thread::sleep(Duration::from_millis(1));
    }
    mac.cable.cut();
    let reply = sent.wait().unwrap();
    assert_eq!(reply.acted.taken, Taken::Message);
    assert_eq!(reply.problem, None);

    let last = mac.submit(&chat, "Three");
    assert_eq!(last.wait().unwrap().acted.taken, Taken::Message);
    mac.chat = None;
    mac.until(|mac| {
        mac.chat.is_some() && is_done(mac) && said(mac.state().transcript().items()).len() == 3
    });
    let items = pc.items(&chat);
    assert_eq!(said(&items), ["One", "Two", "Three"]);
    assert_eq!(mac.state().transcript().items(), items);
}

#[test]
fn work_goes_on_while_nobody_is_connected() {
    let pc = Pc::new(&long_turn(), Duration::from_millis(1));
    let mut mac = Mac::connect(&pc);
    let chat = mac.start(pc.new_chat(), "Tell me a story");
    drop(mac);
    let deadline = Instant::now() + PATIENCE;
    let is_over = |items: &[Item]| {
        items
            .iter()
            .any(|item| matches!(item.kind, ItemKind::TurnTime { .. }))
    };
    while !is_over(&pc.items(&chat)) {
        assert!(Instant::now() < deadline, "the turn never ended");
        thread::sleep(Duration::from_millis(2));
    }
    let back = Mac::connect(&pc);
    let listed = &back.welcome.as_ref().unwrap().chats;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].meta.id, chat);
    assert!(!listed[0].glance.busy);
    assert!(listed[0].meta.unseen.is_some());
}

#[test]
fn a_machine_that_restarted_does_not_get_a_message_twice() {
    let pc = Pc::new(&long_turn(), Duration::ZERO);
    let mut mac = Mac::connect(&pc);
    let chat = mac.start(pc.new_chat(), "One");
    mac.until(is_done);

    mac.cable.is_deaf.store(true, Ordering::SeqCst);
    let sent = mac.submit(&chat, "Two");
    let looked = mac
        .link
        .ask::<Vec<String>>(Ask::Folders(pc.dir.path().into()));
    let deadline = Instant::now() + PATIENCE;
    while said(&pc.items(&chat)).len() < 2 {
        assert!(Instant::now() < deadline, "the message never arrived");
        thread::sleep(Duration::from_millis(1));
    }
    pc.restart();
    mac.cable.cut();
    let problem = sent.wait().unwrap_err().to_string();
    assert!(problem.contains("restarted"), "{problem}");
    assert!(
        looked.wait().unwrap().contains(&"threads".to_owned()),
        "a question is simply asked again"
    );
    assert_eq!(said(&pc.items(&chat)), ["One", "Two"]);
}

#[test]
fn nothing_is_promised_while_there_is_no_connection() {
    let pc = Pc::new(&long_turn(), Duration::ZERO);
    let mut mac = Mac::connect(&pc);
    mac.cable.is_out.store(true, Ordering::SeqCst);
    mac.cable.cut();
    mac.until(|mac| matches!(mac.standing, Some(Standing::Offline { .. })));
    let folders = mac.link.ask::<Vec<String>>(Ask::Folders("/".into()));
    assert!(
        folders
            .wait()
            .unwrap_err()
            .to_string()
            .contains("not connected")
    );
    mac.until(|mac| {
        matches!(&mac.standing, Some(Standing::Offline { trouble, .. })
            if trouble.problem.contains("unplugged"))
    });
    mac.cable.is_out.store(false, Ordering::SeqCst);
    mac.link.retry_now();
    mac.until(|mac| mac.standing == Some(Standing::Online));
}

#[test]
fn a_machine_says_how_busy_it_is() {
    let pc = Pc::new(&long_turn(), Duration::ZERO);
    let mac = Mac::connect(&pc);
    assert_eq!(mac.link.ask::<Load>(Ask::Load).wait().unwrap(), LOAD);
}

#[test]
fn another_protocol_is_refused_with_a_reason() {
    let pc = Pc::new(&long_turn(), Duration::ZERO);
    let mut mac = Mac::new(&pc, PROTOCOL + 1);
    mac.until(|mac| {
        matches!(&mac.standing, Some(Standing::Offline { trouble, .. })
            if trouble.problem.contains("app is newer") && trouble.wants_install)
    });
    assert!(mac.welcome.is_none());
}

#[test]
fn files_are_read_and_kept_on_the_other_machine() {
    let pc = Pc::new(&long_turn(), Duration::ZERO);
    let mac = Mac::connect(&pc);
    let chat = ThreadId::generate();
    let keep = |path: &str| {
        let files = vec![KeptFile {
            path: path.into(),
            bytes: b"# Plan".to_vec(),
        }];
        let chat = chat.clone();
        mac.link.ask::<PathBuf>(Ask::Keep { chat, files }).wait()
    };
    let kept = keep("notes/plan.md").unwrap();
    assert!(kept.starts_with(pc.dir.path()) && kept.ends_with("notes"));
    assert!(keep("../plan.md").is_err());
    assert!(keep("/etc/plan.md").is_err());

    let read = Ask::Read(kept.join("plan.md"));
    let contents = mac
        .link
        .ask::<Result<files::Contents, files::Unreadable>>(read)
        .wait()
        .unwrap();
    assert_eq!(contents, Ok(files::Contents::Markdown("# Plan".into())));
    let missing = Ask::Read(kept.join("other.md"));
    let contents = mac
        .link
        .ask::<Result<files::Contents, files::Unreadable>>(missing)
        .wait()
        .unwrap();
    assert_eq!(contents, Err(files::Unreadable::Missing));
}

#[test]
fn a_deleted_chat_is_gone_on_both_sides() {
    let pc = Pc::new(&long_turn(), Duration::ZERO);
    let mut mac = Mac::connect(&pc);
    let chat = mac.start(pc.new_chat(), "One");
    mac.until(is_done);
    mac.link
        .ask::<()>(Ask::Delete {
            chat: chat.clone(),
            with_worktree: true,
        })
        .wait()
        .unwrap();
    mac.until(|mac| mac.other.contains(&ToApp::Gone(chat.clone())));
    assert_eq!(pc.items(&chat), []);
    mac.other.clear();
    mac.link.watch(chat.clone());
    mac.until(|mac| matches!(mac.other.first(), Some(ToApp::NotWatched { .. })));
}

#[test]
fn two_apps_see_the_same_chat() {
    let pc = Pc::new(&long_turn(), Duration::from_millis(1));
    let mut first = Mac::connect(&pc);
    let mut second = Mac::connect(&pc);
    let chat = first.start(pc.new_chat(), "Tell me a story");
    second.watching = Some(chat.clone());
    second.link.watch(chat.clone());
    second.until(|mac| mac.chat.is_some());
    first.until(is_done);
    second.until(is_done);
    let shown =
        |mac: &Mac| serde_json::to_value(Snapshot::of(mac.state())).unwrap()["items"].take();
    assert_eq!(shown(&first), shown(&second));
    let answered = ToolOutput::text("nobody asked");
    first.link.answer_panel(7, answered);
}

fn git(folder: &std::path::Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(["-c", "user.name=A", "-c", "user.email=a@example.com"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[test]
fn a_chat_works_on_what_was_sent_from_here_and_leaves_the_repo_there_alone() {
    let pc = Pc::new(&long_turn(), Duration::ZERO);
    let mut mac = Mac::connect(&pc);
    let here = tempfile::tempdir().unwrap();
    let repo = here.path().join("radio");
    let there = pc.dir.path().join("git/radio");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "--quiet", "-b", "main"]);
    git(
        &repo,
        &["commit", "--quiet", "--allow-empty", "-m", "first"],
    );
    std::fs::create_dir_all(there.parent().unwrap()).unwrap();
    let (from, to) = (repo.display().to_string(), there.display().to_string());
    git(here.path(), &["clone", "--quiet", &from, &to]);
    git(&there, &["remote", "remove", "origin"]);
    git(
        &repo,
        &["commit", "--quiet", "--allow-empty", "-m", "second"],
    );
    std::fs::write(repo.join("draft"), "not committed").unwrap();

    let mut meta = pc.new_chat();
    meta.wants_folder = true;
    let bring = Bring {
        luggage: Luggage::of(&repo).unwrap(),
        with_changes: true,
        with_files: true,
    };
    let base = pc.dir.path().join("git");
    let arrived = {
        let (route, cancel) = (GitRoute::local(), Cancel::default());
        let sending = take_along(&mac.link, &route, &base, &meta.id, &bring, &cancel);
        let mut sending = std::pin::pin!(sending);
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        loop {
            match sending.as_mut().poll(&mut context) {
                std::task::Poll::Ready(arrived) => break arrived.unwrap(),
                std::task::Poll::Pending => thread::sleep(Duration::from_millis(1)),
            }
        }
    };
    arrived.settle(&mut meta, &base);
    assert!(!meta.wants_folder, "it works in the repo that arrived");
    mac.start(meta, "Go on");
    mac.until(is_done);
    let worktree = mac.state().meta().worktree.clone().unwrap();
    assert_eq!(git(&worktree.path, &["log", "-1", "--format=%s"]), "second");
    let draft = std::fs::read_to_string(worktree.path.join("draft")).unwrap();
    assert_eq!(draft, "not committed");
    assert_eq!(git(&there, &["log", "-1", "--format=%s"]), "first");
    assert!(!there.join("draft").exists());
}
