use std::sync::{Arc, Mutex};

use anyhow::Result;
use async_channel::Sender;
use polar_core::delegation::Ended;
use polar_core::{
    Capabilities, ChatRef, DEFAULT_TITLE, FollowUp, Harness, HarnessEvent, HarnessId, Item,
    ItemKind, Message, Origin, PermissionMode, Response, Sent, Session, SessionHandle,
    SessionOptions, Snooze, ThreadId, ThreadMeta, ThreadRuntime, ThreadStore, ToolServer,
    TurnOutcome, Unseen, Upload,
};

#[derive(Default)]
struct Heard {
    sent: Vec<Message>,
    steered: Vec<Message>,
    events: Option<Sender<HarnessEvent>>,
}

#[derive(Clone, Default)]
struct Agent(Arc<Mutex<Heard>>);

impl Harness for Agent {
    fn id(&self) -> HarnessId {
        HarnessId::new("agent")
    }

    fn name(&self) -> &str {
        "Agent"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            interrupt: true,
            steer: true,
            app_tools: true,
            ..Capabilities::default()
        }
    }

    fn start(&self, _: SessionOptions) -> Result<SessionHandle> {
        let (sender, events) = async_channel::unbounded();
        self.0.lock().unwrap().events = Some(sender);
        Ok(SessionHandle {
            session: Box::new(self.clone()),
            events,
        })
    }
}

impl Session for Agent {
    fn send(&mut self, message: &Message) -> Result<()> {
        self.0.lock().unwrap().sent.push(message.clone());
        Ok(())
    }

    fn steer(&mut self, _: &str, message: &Message) -> Result<()> {
        self.0.lock().unwrap().steered.push(message.clone());
        Ok(())
    }

    fn respond(&mut self, _: &str, _: Response) -> Result<()> {
        Ok(())
    }

    fn interrupt(&mut self) -> Result<()> {
        Ok(())
    }

    fn set_permission_mode(&mut self, _: PermissionMode) -> Result<()> {
        Ok(())
    }
}

struct Chat {
    _dir: tempfile::TempDir,
    store: ThreadStore,
    runtime: ThreadRuntime,
    agent: Agent,
}

impl Chat {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = ThreadStore::open(dir.path()).unwrap();
        let meta = ThreadMeta::new(
            ThreadId::generate(),
            DEFAULT_TITLE,
            HarnessId::new("agent"),
            dir.path().join("work"),
        );
        Self::open(dir, store, meta)
    }

    fn open(dir: tempfile::TempDir, store: ThreadStore, meta: ThreadMeta) -> Self {
        let agent = Agent::default();
        let mut runtime =
            ThreadRuntime::open(meta, store.clone(), Some(Arc::new(agent.clone()))).unwrap();
        runtime.offer_tools(ToolServer {
            name: "polar".into(),
            command: "polar-code".into(),
            args: Vec::new(),
        });
        Self {
            _dir: dir,
            store,
            runtime,
            agent,
        }
    }

    fn reopened(self) -> Self {
        let meta = self.store.load_meta(&self.runtime.meta().id).unwrap();
        Self::open(self._dir, self.store, meta)
    }

    fn receive(&mut self, text: &str, from: &ChatRef) -> Sent {
        let sent = self.runtime.receive(from_chat(text, from)).unwrap();
        assert!(sent.update.save_error.is_none());
        sent
    }

    fn end(&mut self, outcome: TurnOutcome) {
        self.runtime
            .handle_event(1, HarnessEvent::TurnEnded { outcome });
    }

    fn heard(&self) -> (Vec<Message>, Vec<Message>) {
        let heard = self.agent.0.lock().unwrap();
        (heard.sent.clone(), heard.steered.clone())
    }
}

fn from_chat(text: &str, from: &ChatRef) -> Message {
    Message {
        text: text.into(),
        origin: Some(Origin::Chat { chat: from.clone() }),
        ..Message::default()
    }
}

fn other() -> ChatRef {
    ChatRef {
        id: ThreadId::generate(),
        title: "Compare models".into(),
    }
}

fn last_message(items: &[Item]) -> (&str, Option<&Origin>) {
    items
        .iter()
        .rev()
        .find_map(|item| match &item.kind {
            ItemKind::UserMessage { text, origin, .. } => Some((text.as_str(), origin.as_ref())),
            _ => None,
        })
        .unwrap()
}

#[test]
fn a_message_from_another_chat_starts_a_turn_and_says_where_it_came_from() {
    let mut chat = Chat::new();
    let from = other();
    let snooze = Some(Snooze::UntilWoken);
    chat.runtime.set_snoozed(snooze);
    chat.runtime.set_reports_to(&from.id);
    let sent = chat.receive("Fix the parser", &from);
    assert!(sent.events.is_some());
    assert!(chat.runtime.is_busy());
    assert_eq!(
        chat.runtime.meta().snoozed,
        snooze,
        "only the user's own messages wake a chat"
    );

    let (sent, _) = chat.heard();
    assert_eq!(sent[0].text, "Fix the parser");
    let note = sent[0].history.as_deref().unwrap();
    assert!(note.contains("The user did not type it"), "{note}");
    assert!(note.contains(&from.link()), "{note}");

    chat.end(TurnOutcome::Completed);
    assert_eq!(chat.runtime.ended(), Ended::Finished);
    let items = chat.runtime.transcript().items().to_vec();
    let origin = Origin::Chat { chat: from.clone() };
    assert_eq!(last_message(&items), ("Fix the parser", Some(&origin)));
    assert!(
        !chat.runtime.can_rewind_to(&items[0].id),
        "the user cannot edit what they did not write"
    );
    let saved = chat.store.load_items(&chat.runtime.meta().id).unwrap();
    assert_eq!(saved, items);
}

#[test]
fn a_message_from_another_chat_joins_the_turn_that_runs() {
    let mut chat = Chat::new();
    chat.runtime.send("Hello").unwrap();
    let from = other();
    let sent = chat.receive("One more thing", &from);
    assert!(sent.events.is_none());
    let queued = chat.runtime.queue()[0].clone();
    assert!(queued.steering);
    let (_, steered) = chat.heard();
    assert!(steered[0].history.is_some(), "the note goes along");

    chat.runtime
        .handle_event(1, HarnessEvent::SteerTaken { id: queued.id });
    let origin = Origin::Chat { chat: from };
    let items = chat.runtime.transcript().items();
    assert_eq!(last_message(items), ("One more thing", Some(&origin)));
}

#[test]
fn it_never_sets_a_paused_queue_going() {
    let mut chat = Chat::new();
    chat.runtime.send("Hello").unwrap();
    chat.runtime.follow_up("Later", FollowUp::Queue).unwrap();
    chat.runtime.interrupt().unwrap();
    chat.end(TurnOutcome::Interrupted);
    assert!(chat.runtime.is_queue_paused());
    assert!(!chat.runtime.is_busy(), "what is paused is not coming");
    assert_eq!(chat.runtime.ended(), Ended::Stopped);

    chat.receive("From elsewhere", &other());
    assert!(chat.runtime.is_queue_paused());
    assert_eq!(chat.runtime.queue().len(), 2);
    assert!(chat.runtime.send_next().is_none());

    let mut chat = chat.reopened();
    assert!(matches!(
        chat.runtime.queue()[1].origin,
        Some(Origin::Chat { .. })
    ));
    let id = chat.runtime.queue()[1].id.clone();
    chat.runtime.send_queued(&id).unwrap();
    let (sent, _) = chat.heard();
    assert!(sent[0].history.is_some(), "it still says who sent it");
}

#[test]
fn a_chat_remembers_whom_it_owes_a_report() {
    let mut chat = Chat::new();
    let (first, second) = (other(), other());
    chat.runtime.set_reports_to(&first.id);
    chat.receive("Fix the parser", &first);
    assert!(chat.runtime.set_reports_to(&second.id).meta_changed);
    assert!(!chat.runtime.set_reports_to(&second.id).meta_changed);
    chat.end(TurnOutcome::Completed);
    let mut chat = chat.reopened();
    assert_eq!(
        chat.runtime.meta().reports_to,
        [first.id.clone(), second.id.clone()]
    );
    assert_eq!(chat.runtime.meta().unseen, Some(Unseen::Reply));

    chat.runtime.reported_to(&first.id);
    assert_eq!(chat.runtime.meta().unseen, Some(Unseen::Reply));
    chat.runtime.reported_to(&second.id);
    assert_eq!(chat.runtime.meta().unseen, None, "the agent has read it");
    assert!(chat.reopened().runtime.meta().reports_to.is_empty());
}

#[test]
fn a_turn_that_was_cut_off_is_known_after_a_restart() {
    let mut chat = Chat::new();
    chat.receive("Fix the parser", &other());
    let chat = chat.reopened();
    assert!(!chat.runtime.is_busy());
    assert_eq!(chat.runtime.ended(), Ended::CutOff);
}

#[test]
fn a_chat_that_is_mentioned_is_described_to_the_agent_and_kept_with_the_message() {
    let mut mentioned = Chat::new();
    mentioned.runtime.send("Fix the build").unwrap();
    let meta = mentioned.runtime.meta().clone();
    let mut chat = Chat::open(mentioned._dir, mentioned.store.clone(), {
        ThreadMeta::new(
            ThreadId::generate(),
            DEFAULT_TITLE,
            HarnessId::new("agent"),
            meta.working_dir.clone(),
        )
    });
    let message = Message {
        text: "Do the same here".into(),
        uploads: vec![Upload::Chat(ChatRef::from(&meta))],
        ..Message::default()
    };
    chat.runtime.send(message.clone()).unwrap();
    let (sent, _) = chat.heard();
    let note = sent[0].history.as_deref().unwrap();
    assert!(note.contains(&format!("\"Fix the build\" (polar-code://chat/{}", meta.id)));
    assert!(note.contains("chat_read"));

    chat.end(TurnOutcome::Completed);
    let item = chat.runtime.transcript().items()[0].id.clone();
    let rewound = chat.runtime.rewind_to(&item).unwrap();
    assert_eq!(rewound.message, message);
}

#[test]
fn a_chat_can_be_renamed_with_one_line() {
    let mut chat = Chat::new();
    chat.runtime.send("Hello").unwrap();
    assert!(chat.runtime.rename("Parser fix\nand more").meta_changed);
    assert_eq!(chat.runtime.meta().title, "Parser fix");
    assert!(!chat.runtime.rename("Parser fix").meta_changed);
}
