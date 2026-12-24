use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use polar_core::{
    Activity, Capabilities, FollowUp, Harness, HarnessId, HarnessRegistry, Item, ItemKind, Message,
    ModelChoice, Origin, Prompt, SessionHandle, SessionOptions, SessionRef, Snapshot, ThreadId,
    ThreadMeta, ThreadStore, Unseen,
};
use polar_engine::{Action, AppTools, Engine, EngineOptions, Input, Notice, Taken};
use polar_harness_replay::ReplayHarness;
use polar_mcp::{BridgeArgs, Call, Content, Request, ToolOutput, bridge_args};
use serde_json::{Value, json};

const PATIENCE: Duration = Duration::from_secs(10);

const SCRIPT: &str = r#"{"type":"turn_started"}
{"type":"item_started","item":{"id":"msg","kind":"assistant_message","text":""}}
{"type":"text_delta","item_id":"msg","delta":"All "}
{"type":"text_delta","item_id":"msg","delta":"done."}
{"type":"item_completed","item":{"id":"msg","kind":"assistant_message","text":"All done."}}
{"type":"turn_ended","outcome":{"status":"completed"}}"#;

struct Rig {
    engine: Engine,
    inputs: Receiver<Input>,
    notices: Vec<Notice>,
    offered: Arc<Mutex<Vec<BridgeArgs>>>,
    sessions: Arc<Mutex<Vec<Option<SessionRef>>>>,
    dir: tempfile::TempDir,
}

struct WithTools {
    replay: ReplayHarness,
    offered: Arc<Mutex<Vec<BridgeArgs>>>,
    sessions: Arc<Mutex<Vec<Option<SessionRef>>>>,
}

impl Harness for WithTools {
    fn id(&self) -> HarnessId {
        self.replay.id()
    }

    fn name(&self) -> &str {
        self.replay.name()
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            app_tools: true,
            ..self.replay.capabilities()
        }
    }

    fn title_model(&self) -> Option<ModelChoice> {
        self.replay.title_model()
    }

    fn complete(&self, prompt: &Prompt) -> Result<String> {
        self.replay.complete(prompt)
    }

    fn start(&self, options: SessionOptions) -> Result<SessionHandle> {
        if let Some(server) = &options.tools {
            let mut args = vec![String::new()];
            args.extend(server.args.iter().cloned());
            let bridge = bridge_args(&args).expect("the server is started as the bridge");
            self.offered.lock().unwrap().push(bridge);
        }
        self.sessions.lock().unwrap().push(options.resume.clone());
        self.replay.start(options)
    }
}

fn rig(tools: impl FnOnce(&tempfile::TempDir) -> Option<AppTools>) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let mut harnesses = HarnessRegistry::default();
    let replay = ReplayHarness::from_jsonl(SCRIPT, Duration::from_millis(2)).unwrap();
    let offered = Arc::new(Mutex::new(Vec::new()));
    let sessions = Arc::new(Mutex::new(Vec::new()));
    harnesses.register(Arc::new(WithTools {
        replay: replay.with_title("A fine title"),
        offered: offered.clone(),
        sessions: sessions.clone(),
    }));
    let (sender, inputs) = mpsc::channel();
    let engine = Engine::new(EngineOptions {
        store: ThreadStore::open(dir.path()).unwrap(),
        harnesses,
        tools: tools(&dir),
        post: Arc::new(move |input| {
            sender.send(input).ok();
        }),
    })
    .unwrap();
    Rig {
        engine,
        inputs,
        notices: Vec::new(),
        offered,
        sessions,
        dir,
    }
}

impl Rig {
    fn start(&mut self, text: &str) -> ThreadId {
        let meta = ThreadMeta::new(
            ThreadId::generate(),
            text,
            HarnessId::new(ReplayHarness::ID),
            self.dir.path().join("work"),
        );
        let id = meta.id.clone();
        self.engine.start(meta, Message::from(text)).unwrap();
        self.take(Box::new(|_| {}));
        id
    }

    fn take(&mut self, input: Input) {
        self.notices.extend(self.engine.take(input));
    }

    fn until(&mut self, done: impl Fn(&Self) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !done(self) {
            let left = deadline.saturating_duration_since(Instant::now());
            let input = self.inputs.recv_timeout(left).expect("this never happened");
            self.take(input);
        }
    }

    fn items(&mut self, id: &ThreadId) -> Vec<Item> {
        let watched = self.engine.watch(id).unwrap();
        watched.snapshot.items
    }

    fn is_idle(&self, id: &ThreadId) -> bool {
        self.engine
            .listed()
            .any(|(meta, glance)| meta.id == *id && !glance.busy)
    }

    fn token(&self, chat: &ThreadId) -> String {
        let offered = self.offered.lock().unwrap();
        let bridge = offered.iter().find(|bridge| bridge.chat == chat.as_str());
        bridge.expect("the chat was offered tools").token.clone()
    }

    fn call(&mut self, chat: &ThreadId, token: &str, tool: &str, arguments: Value) -> Answer {
        let (call, answer) = Call::new(Request {
            chat: chat.to_string(),
            token: token.to_owned(),
            tool: tool.to_owned(),
            arguments,
        });
        self.take(Box::new(|engine| engine.answer_tool_call(call)));
        Answer(answer)
    }
}

struct Answer(async_channel::Receiver<ToolOutput>);

impl Answer {
    fn text(&self) -> (String, bool) {
        let output = self.0.try_recv().expect("the call is answered at once");
        match &output.content[0] {
            Content::Text { text } => (text.clone(), output.is_error),
            Content::Image { .. } => panic!("no tool here answers with an image"),
        }
    }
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
fn a_chat_runs_gets_its_name_and_is_listed() {
    let mut rig = rig(|_| None);
    let id = rig.start("Do it");
    assert!(!rig.engine.is_idle());
    rig.until(|rig| rig.is_idle(&id) && rig.engine.meta(&id).unwrap().title == "A fine title");
    assert!(rig.engine.is_idle());
    let glances: Vec<Activity> = rig
        .notices
        .iter()
        .filter_map(|notice| match notice {
            Notice::Listed { glance, .. } => Some(glance.activity),
            _ => None,
        })
        .collect();
    assert_eq!(glances.first(), Some(&Activity::Working));
    assert_eq!(glances.last(), Some(&Activity::Idle));
    let is_quiet = |notice: &Notice| !matches!(notice, Notice::Chat { .. });
    assert!(rig.notices.iter().all(is_quiet), "nobody watches it");
}

#[test]
fn a_queued_message_goes_out_when_the_turn_ends() {
    let mut rig = rig(|_| None);
    let id = rig.start("One");
    let message = Message::from("Two");
    let how = FollowUp::Queue;
    let queue = Action::Submit { message, how };
    let (acted, problem) = rig.engine.act(&id, queue).unwrap();
    assert_eq!((acted.taken, problem), (Taken::Message, None));
    rig.until(|rig| rig.is_idle(&id));
    let items = rig.items(&id);
    assert_eq!(said(&items), ["One", "Two"]);
}

#[test]
fn a_chat_moves_to_an_updated_harness_once_its_turn_is_over() {
    let mut rig = rig(|_| None);
    let harness = HarnessId::new(ReplayHarness::ID);
    let say = |rig: &mut Rig, id: &ThreadId, text: &str| {
        let message = Message::from(text);
        let how = FollowUp::Queue;
        let submit = Action::Submit { message, how };
        rig.engine.act(id, submit).unwrap();
        rig.until(|rig| rig.is_idle(id));
    };
    let id = rig.start("One");
    rig.until(|rig| rig.is_idle(&id));
    say(&mut rig, &id, "Two");
    let sessions = rig.sessions.clone();
    let started = || sessions.lock().unwrap().len();
    assert_eq!(started(), 1, "a session is kept between turns");

    let other = HarnessId::new("other");
    rig.engine.harness_updated(&other);
    say(&mut rig, &id, "Three");
    assert_eq!(started(), 1);

    rig.engine.harness_updated(&harness);
    say(&mut rig, &id, "Four");
    assert_eq!(started(), 2, "an idle chat moves at once");
    assert!(sessions.lock().unwrap()[1].is_some(), "and is resumed");

    let message = Message::from("Five");
    let how = FollowUp::Queue;
    rig.engine
        .act(&id, Action::Submit { message, how })
        .unwrap();
    rig.engine.harness_updated(&harness);
    rig.until(|rig| rig.is_idle(&id));
    let replies = rig.items(&id);
    let replies = replies
        .iter()
        .filter(|item| matches!(item.kind, ItemKind::AssistantMessage { .. }));
    assert_eq!(replies.count(), 5, "the turn that ran was finished");
    assert_eq!(started(), 2);
    say(&mut rig, &id, "Six");
    assert_eq!(started(), 3);
}

#[test]
fn revisions_of_a_watched_chat_have_no_gaps() {
    let mut rig = rig(|_| None);
    let id = rig.start("One");
    let watched = rig.engine.watch(&id).unwrap();
    rig.until(|rig| rig.is_idle(&id));
    let revisions: Vec<u64> = rig
        .notices
        .iter()
        .filter_map(|notice| match notice {
            Notice::Chat { revision, .. } => Some(*revision),
            _ => None,
        })
        .collect();
    let first = watched.revision + 1;
    let expected: Vec<u64> = (first..first + revisions.len() as u64).collect();
    assert!(!revisions.is_empty());
    assert_eq!(revisions, expected);

    let still: Snapshot = rig.engine.watch(&id).unwrap().snapshot;
    assert_eq!(still.items.len(), rig.items(&id).len());
    rig.engine.unwatch(&id);
    rig.notices.clear();
    rig.engine
        .act(&id, Action::Rename("Mine".into()))
        .expect("a chat can be renamed");
    rig.take(Box::new(|_| {}));
    assert!(matches!(
        rig.notices.as_slice(),
        [Notice::Listed { meta, .. }] if meta.title == "Mine"
    ));
    let is_marked = |rig: &Rig| {
        let meta = rig.engine.meta(&id).unwrap();
        meta.unseen == Some(Unseen::Marked)
    };
    rig.engine.act(&id, Action::MarkSeen).unwrap();
    rig.engine.act(&id, Action::MarkUnread).unwrap();
    assert!(is_marked(&rig));
    rig.engine.act(&id, Action::MarkSeen).unwrap();
    assert!(!is_marked(&rig));
}

#[test]
fn an_agents_chat_reports_back_to_the_one_that_started_it() {
    let mut rig = rig(|dir| {
        let socket = dir.path().join("tools.sock");
        Some(AppTools::start_at(socket, "/bin/false".into()).unwrap().0)
    });
    let parent = rig.start("Ask somebody");
    rig.until(|rig| rig.is_idle(&parent));
    let (refused, is_error) = rig
        .call(&parent, "a guess", "chat_options", json!({}))
        .text();
    assert!(is_error && refused.contains("token"), "{refused}");

    let token = rig.token(&parent);
    let task = json!({ "task": "Look around", "worktree": false });
    let answer = rig.call(&parent, &token, "chat_start", task);
    rig.until(|_| !answer.0.is_empty());
    let (told, is_error) = answer.text();
    assert!(!is_error, "{told}");

    let child = rig
        .engine
        .listed()
        .find(|(meta, _)| meta.parent.as_ref() == Some(&parent))
        .map(|(meta, _)| meta.id.clone())
        .expect("the subagent is a chat of its own");
    rig.until(|rig| {
        rig.is_idle(&child) && rig.is_idle(&parent) && rig.engine.outline(&parent).is_some() && {
            let chat = rig.engine.meta(&child).unwrap();
            chat.reports_to.is_empty()
        }
    });
    let items = rig.items(&parent);
    let reports = items.iter().filter(|item| {
        matches!(
            &item.kind,
            ItemKind::UserMessage {
                origin: Some(Origin::Reports { .. }),
                ..
            }
        )
    });
    assert_eq!(reports.count(), 1);
}

#[test]
fn what_only_the_app_can_show_is_passed_on() {
    let mut rig = rig(|dir| {
        let socket = dir.path().join("tools.sock");
        Some(AppTools::start_at(socket, "/bin/false".into()).unwrap().0)
    });
    let chat = rig.start("Look at a page");
    let token = rig.token(&chat);
    let answer = rig.call(&chat, &token, "browser_navigate", json!({ "url": "x.org" }));
    let last = rig.notices.pop();
    let Some(Notice::Panel { chat: asked, call }) = last else {
        panic!("a browser is the app's to show");
    };
    assert_eq!(asked, chat);
    call.answer(ToolOutput::text("Opened."));
    assert_eq!(answer.text(), ("Opened.".into(), false));
}

#[test]
fn a_chat_with_no_repo_gets_a_folder_of_its_own_and_takes_it_along() {
    let mut rig = rig(|_| None);
    let folders = rig.dir.path().join("polar-code");
    let harness = HarnessId::new(ReplayHarness::ID);
    let mut meta = ThreadMeta::new(
        ThreadId::generate(),
        "Plan the trip",
        harness,
        folders.clone(),
    );
    meta.wants_folder = true;
    let id = meta.id.clone();
    rig.engine
        .start(meta, Message::from("Plan the trip"))
        .unwrap();
    rig.take(Box::new(|_| {}));

    let own = folders.join("plan-the-trip");
    let meta = rig.engine.meta(&id).unwrap();
    assert_eq!(meta.working_dir, own);
    assert!(meta.own_folder && own.is_dir());

    rig.engine.delete(&id, false).unwrap();
    assert!(!own.exists(), "it held nothing");
    assert!(folders.is_dir());
}

#[test]
fn a_deleted_chat_is_gone() {
    let mut rig = rig(|_| None);
    let id = rig.start("One");
    rig.engine.delete(&id, false).unwrap();
    rig.take(Box::new(|_| {}));
    assert!(rig.engine.meta(&id).is_none());
    assert!(rig.engine.watch(&id).is_err());
    let is_gone = |notice: &Notice| matches!(notice, Notice::Gone(gone) if *gone == id);
    assert!(rig.notices.iter().any(is_gone));
    let store = ThreadStore::open(rig.dir.path()).unwrap();
    assert!(store.list().unwrap().is_empty());
}
