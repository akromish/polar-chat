use std::fs;
use std::sync::{Arc, Mutex};

use anyhow::{Result, bail};
use async_channel::Sender;
use polar_core::runtime::SessionEvents;
use polar_core::{
    BackgroundTask, Capabilities, Created, DEFAULT_TITLE, FollowUp, Handoff, Harness, HarnessEvent,
    HarnessId, HarnessRegistry, Item, ItemKind, Message, PermissionMode, Preparing, Response,
    RunSettings, Session, SessionHandle, SessionOptions, SessionRef, ThreadId, ThreadMeta,
    ThreadRuntime, ThreadStore, ToolKind, ToolStatus, TurnOutcome, Worktree,
};

#[derive(Default)]
struct Log {
    sent: Vec<Message>,
    resumed: Vec<Option<String>>,
    events: Option<Sender<HarnessEvent>>,
    turns: usize,
}

struct Agent {
    switch_model: bool,
    id: &'static str,
    name: &'static str,
    resume: bool,
    log: Arc<Mutex<Log>>,
}

impl Harness for Agent {
    fn id(&self) -> HarnessId {
        HarnessId::new(self.id)
    }

    fn name(&self) -> &str {
        self.name
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            resume: self.resume,
            interrupt: true,
            switch_model: self.switch_model,
            rewind: self.resume,
            steer: true,
            background: true,
            permission_modes: &[PermissionMode::Ask, PermissionMode::FullAccess],
            ..Capabilities::default()
        }
    }

    fn tool_kind(&self, tool_name: &str) -> ToolKind {
        match tool_name == format!("{}-shell", self.id) {
            true => ToolKind::Command,
            false => ToolKind::Other,
        }
    }

    fn start(&self, options: SessionOptions) -> Result<SessionHandle> {
        let (sender, events) = async_channel::unbounded();
        let mut log = self.log.lock().unwrap();
        log.resumed
            .push(options.resume.map(|session| session.native_id));
        log.events = Some(sender);
        Ok(SessionHandle {
            session: Box::new(Talk(self.log.clone())),
            events,
        })
    }
}

struct Talk(Arc<Mutex<Log>>);

impl Session for Talk {
    fn send(&mut self, message: &Message) -> Result<()> {
        self.0.lock().unwrap().sent.push(message.clone());
        Ok(())
    }

    fn respond(&mut self, _: &str, _: Response) -> Result<()> {
        bail!("nothing was asked")
    }

    fn interrupt(&mut self) -> Result<()> {
        Ok(())
    }

    fn set_permission_mode(&mut self, _: PermissionMode) -> Result<()> {
        Ok(())
    }

    fn switch_model(&mut self, _: &RunSettings) -> Result<()> {
        Ok(())
    }
}

struct Chat {
    _dir: tempfile::TempDir,
    store: ThreadStore,
    runtime: ThreadRuntime,
    harnesses: HarnessRegistry,
    logs: [Arc<Mutex<Log>>; 3],
    events: Option<SessionEvents>,
}

const CLAUDE: usize = 0;
const CODEX: usize = 1;
const FORGETFUL: usize = 2;
const IDS: [&str; 3] = ["claude", "codex", "forgetful"];

impl Chat {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = ThreadStore::open(dir.path()).unwrap();
        let logs: [Arc<Mutex<Log>>; 3] = Default::default();
        let mut harnesses = HarnessRegistry::default();
        for (index, name) in ["Claude Code", "Codex", "Forgetful"]
            .into_iter()
            .enumerate()
        {
            harnesses.register(Arc::new(Agent {
                switch_model: index != FORGETFUL,
                id: IDS[index],
                name,
                resume: index != FORGETFUL,
                log: logs[index].clone(),
            }));
        }
        let id = ThreadId::generate();
        let working_dir = dir.path().join("work");
        let meta = ThreadMeta::new(id, DEFAULT_TITLE, HarnessId::new("claude"), working_dir);
        let runtime = open(meta, &store, &harnesses);
        Self {
            _dir: dir,
            store,
            runtime,
            harnesses,
            logs,
            events: None,
        }
    }

    fn reopen(&mut self) {
        let meta = self.store.list().unwrap().remove(0);
        self.runtime = open(meta, &self.store, &self.harnesses);
    }

    fn pick(&mut self, harness: usize) {
        self.try_pick(harness).unwrap();
    }

    fn try_pick(&mut self, harness: usize) -> Result<()> {
        let settings = RunSettings {
            model: Some(format!("{}-model", IDS[harness])),
            ..RunSettings::default()
        };
        self.runtime
            .switch(&HarnessId::new(IDS[harness]), settings)
            .map(|_| ())
    }

    fn current(&self) -> usize {
        let harness = self.runtime.meta().harness.as_str();
        IDS.iter().position(|id| *id == harness).unwrap()
    }

    fn send(&mut self, text: &str) {
        let sent = self.runtime.send(text).unwrap();
        assert!(sent.update.save_error.is_none());
        self.events = sent.events.or(self.events.take());
    }

    fn emit(&mut self, event: HarnessEvent) -> Option<String> {
        let generation = self.events.as_ref().unwrap().generation;
        let update = self.runtime.handle_event(generation, event);
        assert!(update.save_error.is_none(), "{:?}", update.save_error);
        update.problem
    }

    fn end(&mut self, outcome: TurnOutcome) -> Option<String> {
        self.emit(HarnessEvent::TurnEnded { outcome })
    }

    fn reply(&mut self, text: &str) {
        let harness = self.current();
        let turn = {
            let mut log = self.logs[harness].lock().unwrap();
            log.turns += 1;
            log.turns
        };
        self.emit(HarnessEvent::SessionUpdated {
            session: SessionRef {
                native_id: format!("{}-session", IDS[harness]),
                resume_cursor: Some(format!("turn-{turn}")),
            },
        });
        self.emit(HarnessEvent::ItemCompleted {
            item: Item {
                id: format!("{}-{turn}", IDS[harness]),
                kind: ItemKind::AssistantMessage { text: text.into() },
            },
        });
    }

    fn talk(&mut self, text: &str, answer: &str) {
        self.send(text);
        self.reply(answer);
        assert_eq!(self.end(TurnOutcome::Completed), None);
    }

    fn history(&self, harness: usize) -> Option<String> {
        let log = self.logs[harness].lock().unwrap();
        log.sent.last().unwrap().history.clone()
    }

    fn resumed(&self, harness: usize) -> Vec<Option<String>> {
        self.logs[harness].lock().unwrap().resumed.clone()
    }

    fn rows(&self) -> Vec<String> {
        let row = |item: &Item| match &item.kind {
            ItemKind::UserMessage { text, .. } => Some(text.clone()),
            ItemKind::AssistantMessage { text } => Some(text.clone()),
            ItemKind::HarnessSwitched { from, to } => Some(format!("{from} > {to}")),
            _ => None,
        };
        let items = self.runtime.transcript().items();
        items.iter().filter_map(row).collect()
    }

    fn message(&self, text: &str) -> String {
        let items = self.runtime.transcript().items();
        let says = |item: &&Item| matches!(&item.kind, ItemKind::UserMessage { text: said, .. } if said == text);
        items.iter().find(says).unwrap().id.clone()
    }
}

fn open(meta: ThreadMeta, store: &ThreadStore, harnesses: &HarnessRegistry) -> ThreadRuntime {
    let harness = harnesses.get(&meta.harness);
    let mut runtime = ThreadRuntime::open(meta, store.clone(), harness).unwrap();
    runtime.offer_harnesses(harnesses.clone());
    runtime
}

fn failed() -> TurnOutcome {
    TurnOutcome::Failed {
        message: "Usage limit reached".into(),
    }
}

#[test]
fn the_next_harness_gets_the_conversation_once() {
    let mut chat = Chat::new();
    chat.talk("Fix the build", "It was a typo.");
    chat.pick(CODEX);
    assert!(chat.runtime.hands_over());
    assert_eq!(chat.rows().len(), 2, "nothing is written before a message");

    chat.talk("Now the docs", "Done.");
    let history = chat.history(CODEX).unwrap();
    assert!(history.contains("from Claude Code"));
    assert!(history.contains("Fix the build") && history.contains("It was a typo."));
    assert!(!history.contains("Now the docs"), "that is the message");
    assert_eq!(chat.resumed(CODEX), [None], "not with Claude's session");
    assert_eq!(chat.runtime.meta().model.as_deref(), Some("codex-model"));
    assert!(!chat.runtime.hands_over());

    chat.talk("Thanks", "Sure.");
    assert_eq!(chat.history(CODEX), None);
    let rows = chat.rows();
    assert_eq!(rows[2..4], ["claude > codex", "Now the docs"]);
    chat.reopen();
    assert_eq!(chat.rows(), rows);
}

#[test]
fn a_harness_that_comes_back_resumes_and_gets_what_it_missed() {
    let mut chat = Chat::new();
    chat.talk("One", "1");
    chat.pick(CODEX);
    chat.talk("Two", "2");
    chat.reopen();
    chat.pick(CLAUDE);
    chat.talk("Three", "3");

    let missed = chat.history(CLAUDE).unwrap();
    assert!(
        missed.contains("Two") && !missed.contains("One"),
        "{missed}"
    );
    assert_eq!(chat.resumed(CLAUDE), [None, Some("claude-session".into())]);

    chat.pick(CODEX);
    chat.talk("Four", "4");
    let missed = chat.history(CODEX).unwrap();
    assert!(missed.contains("Three") && !missed.contains("Two"));
    assert_eq!(chat.resumed(CODEX), [None, Some("codex-session".into())]);
    assert_eq!(chat.runtime.meta().parked.len(), 1);
}

#[test]
fn a_switch_taken_back_before_a_message_leaves_no_trace() {
    let mut chat = Chat::new();
    chat.talk("One", "1");
    let before = chat.runtime.meta().clone();
    chat.pick(CODEX);
    chat.pick(FORGETFUL);
    chat.pick(CLAUDE);
    let after = chat.runtime.meta();
    assert_eq!((&after.session, &after.handoff), (&before.session, &None));
    assert!(after.parked.is_empty());
    chat.talk("Two", "2");
    assert_eq!(chat.history(CLAUDE), None);
    assert_eq!(chat.rows(), ["One", "1", "Two", "2"]);
}

#[test]
fn a_harness_that_cannot_resume_gets_everything_again() {
    let mut chat = Chat::new();
    chat.pick(FORGETFUL);
    chat.talk("One", "1");
    assert_eq!(chat.history(FORGETFUL), None, "the chat was empty");
    assert_eq!(chat.rows(), ["One", "1"]);
    chat.pick(CODEX);
    chat.talk("Two", "2");
    chat.pick(FORGETFUL);
    chat.talk("Three", "3");
    let history = chat.history(FORGETFUL).unwrap();
    assert!(history.contains("One") && history.contains("Two"));
}

#[test]
fn the_conversation_is_sent_again_if_the_first_turn_fails() {
    let mut chat = Chat::new();
    chat.talk("One", "1");
    chat.pick(CODEX);
    chat.send("Two");
    chat.reply("Please sign in.");
    chat.end(failed());
    assert!(!chat.runtime.hands_over(), "the switch itself is over");

    chat.reopen();
    chat.talk("Again", "2");
    assert!(chat.history(CODEX).unwrap().contains("One"));
    chat.talk("More", "3");
    assert_eq!(chat.history(CODEX), None);
    let switches = chat.rows().iter().filter(|row| row.contains('>')).count();
    assert_eq!(switches, 1);
}

#[test]
fn going_back_after_a_failed_try_carries_what_was_asked_meanwhile() {
    let mut chat = Chat::new();
    chat.talk("One", "1");
    chat.pick(CODEX);
    chat.send("Two");
    chat.end(failed());
    chat.pick(CLAUDE);
    chat.talk("Three", "3");
    let missed = chat.history(CLAUDE).unwrap();
    assert!(missed.contains("Two") && !missed.contains("One"));
    assert_eq!(
        chat.resumed(CLAUDE).last().unwrap().as_deref(),
        Some("claude-session")
    );
    assert!(chat.rows().contains(&"codex > claude".to_owned()));
}

#[test]
fn a_command_does_not_use_up_the_conversation() {
    let mut chat = Chat::new();
    chat.talk("One", "1");
    chat.pick(CODEX);
    chat.talk("/status", "Fine.");
    chat.talk("Two", "2");
    assert!(chat.history(CODEX).unwrap().contains("One"));
    chat.talk("Three", "3");
    assert_eq!(chat.history(CODEX), None);
}

#[test]
fn a_switch_during_a_turn_waits_for_its_end_and_takes_the_queue_along() {
    let mut chat = Chat::new();
    chat.send("One");
    chat.pick(CODEX);
    assert_eq!(chat.current(), CLAUDE);
    assert_eq!(chat.runtime.chosen().0, HarnessId::new("codex"));
    assert!(chat.runtime.is_switch_waiting());

    chat.runtime.follow_up("Two", FollowUp::Steer).unwrap();
    assert!(!chat.runtime.queue()[0].steering, "it is for the next one");
    chat.reply("1");
    assert_eq!(chat.end(TurnOutcome::Completed), None);
    assert_eq!(chat.current(), CODEX);
    let sent = chat.runtime.send_next().unwrap().unwrap();
    assert!(sent.events.is_some());
    assert!(chat.history(CODEX).unwrap().contains("One"));
    assert_eq!(chat.rows(), ["One", "1", "claude > codex", "Two"]);
}

#[test]
fn a_waiting_switch_can_be_taken_back() {
    let mut chat = Chat::new();
    chat.send("One");
    chat.pick(CODEX);
    chat.pick(CLAUDE);
    assert!(!chat.runtime.is_switch_waiting());
    chat.reply("1");
    chat.end(TurnOutcome::Completed);
    assert_eq!(chat.current(), CLAUDE);
    assert_eq!(chat.runtime.meta().model.as_deref(), Some("claude-model"));
}

#[test]
fn work_in_the_background_is_not_cut_off_by_a_switch() {
    let server = HarnessEvent::BackgroundChanged {
        tasks: vec![BackgroundTask {
            id: "b1".into(),
            label: "Dev server".into(),
            command: None,
            output: None,
        }],
    };
    let mut chat = Chat::new();
    chat.send("One");
    chat.emit(server);
    chat.pick(CODEX);
    chat.runtime.follow_up("Two", FollowUp::Queue).unwrap();
    chat.reply("1");
    let problem = chat.end(TurnOutcome::Completed).unwrap();
    assert!(problem.contains("in the background"), "{problem}");
    assert_eq!(chat.current(), CLAUDE);
    assert!(chat.runtime.is_queue_paused(), "it was not for Claude");
    assert!(chat.try_pick(CODEX).is_err());

    chat.emit(HarnessEvent::BackgroundChanged { tasks: Vec::new() });
    chat.pick(CODEX);
    assert_eq!(chat.current(), CODEX);
}

#[test]
fn a_message_to_an_earlier_harness_can_be_edited() {
    let mut chat = Chat::new();
    chat.talk("One", "1");
    chat.talk("Two", "2");
    chat.pick(CODEX);
    chat.talk("Three", "3");
    chat.talk("Four", "4");

    let three = chat.message("Three");
    assert!(chat.runtime.can_rewind_to(&three));
    chat.runtime.rewind_to(&three).unwrap();
    assert_eq!(chat.rows(), ["One", "1", "Two", "2"], "the switch goes too");
    chat.talk("Three, better", "3b");
    assert_eq!(chat.resumed(CODEX).last().unwrap(), &None);
    assert!(chat.history(CODEX).unwrap().contains("Two"));
    assert!(chat.rows().contains(&"claude > codex".to_owned()));

    let two = chat.message("Two");
    chat.runtime.rewind_to(&two).unwrap();
    let parked = &chat.runtime.meta().parked;
    assert!(parked.is_empty(), "Claude's session knows what was cut");
    chat.talk("Two, better", "2b");
    let history = chat.history(CODEX).unwrap();
    assert!(history.contains("One") && !history.contains("Three"));
    let rows = chat.rows();
    assert_eq!(rows, ["One", "1", "claude > codex", "Two, better", "2b"]);
    chat.reopen();
    assert_eq!(chat.rows(), rows);

    let one = chat.message("One");
    chat.runtime.rewind_to(&one).unwrap();
    assert_eq!(chat.runtime.meta().handoff, None);
    chat.talk("Start over", "0");
    assert_eq!(chat.history(CODEX), None);
}

#[test]
fn a_message_after_the_handoff_is_rewound_by_the_harness_itself() {
    let mut chat = Chat::new();
    chat.talk("One", "1");
    chat.pick(CODEX);
    chat.talk("Two", "2");
    chat.talk("Three", "3");
    let three = chat.message("Three");
    chat.runtime.rewind_to(&three).unwrap();
    assert!(chat.runtime.meta().rewound);
    chat.talk("Three, better", "3b");
    assert_eq!(chat.history(CODEX), None);
    let resumed = chat.resumed(CODEX);
    assert_eq!(resumed.last().unwrap().as_deref(), Some("codex-session"));
}

#[test]
fn a_chat_whose_harness_is_gone_can_go_on_with_another() {
    let mut chat = Chat::new();
    chat.talk("One", "1");
    let meta = chat.runtime.meta().clone();
    chat.runtime = ThreadRuntime::open(meta, chat.store.clone(), None).unwrap();
    chat.runtime.offer_harnesses(chat.harnesses.clone());
    chat.pick(CODEX);
    chat.talk("Two", "2");
    assert!(chat.history(CODEX).unwrap().contains("One"));
}

#[test]
fn a_harness_that_cannot_change_model_is_not_offered_to_its_own_chat() {
    let mut chat = Chat::new();
    let offered = |chat: &Chat| -> Vec<String> {
        let choices = chat.runtime.harness_choices();
        choices.map(|harness| harness.id().to_string()).collect()
    };
    assert_eq!(offered(&chat), ["claude", "codex", "forgetful"]);
    chat.pick(FORGETFUL);
    assert_eq!(offered(&chat), ["claude", "codex"]);
}

#[test]
fn an_unknown_harness_is_refused() {
    let mut chat = Chat::new();
    let gone = HarnessId::new("gone");
    assert!(chat.runtime.switch(&gone, RunSettings::default()).is_err());
    assert_eq!(chat.current(), CLAUDE);
}

#[test]
fn steps_keep_their_kind_after_a_switch() {
    let mut chat = Chat::new();
    chat.talk("One", "1");
    chat.pick(CODEX);
    assert_eq!(chat.runtime.tool_kind("claude-shell"), ToolKind::Command);
    assert_eq!(chat.runtime.tool_kind("codex-shell"), ToolKind::Command);
    assert_eq!(chat.runtime.tool_kind("else"), ToolKind::Other);
}

#[test]
fn a_pending_handoff_is_saved_and_older_chats_still_load() {
    let mut chat = Chat::new();
    chat.talk("One", "1");
    let path = chat.store.log_path(&chat.runtime.meta().id);
    let meta = path.with_file_name("meta.json");
    let saved = fs::read_to_string(&meta).unwrap();
    assert!(!saved.contains("handoff") && !saved.contains("parked"));

    chat.pick(CODEX);
    chat.reopen();
    let last = chat.runtime.transcript().items().last().unwrap().id.clone();
    let meta = chat.runtime.meta();
    assert_eq!(
        meta.handoff,
        Some(Handoff {
            from: HarnessId::new("claude"),
            seen: None,
            announced: false
        })
    );
    assert_eq!(meta.parked[0].seen, last);
}

#[test]
fn a_tool_call_shows_that_a_failed_turn_read_the_conversation() {
    let mut chat = Chat::new();
    chat.talk("One", "1");
    chat.pick(CODEX);
    chat.send("Two");
    chat.emit(HarnessEvent::ItemCompleted {
        item: Item {
            id: "t1".into(),
            kind: ItemKind::ToolCall {
                name: "codex-shell".into(),
                input: "ls".into(),
                description: None,
                output: None,
                status: ToolStatus::Succeeded,
                changes: Vec::new(),
                images: Vec::new(),
            },
        },
    });
    chat.end(failed());
    chat.talk("Go on", "2");
    assert_eq!(chat.history(CODEX), None);
}

fn put_away(chat: &mut Chat) -> Created {
    let path = chat._dir.path().join("fix-it");
    let worktree = Worktree {
        path: path.clone(),
        source: "/work/app".into(),
        branch: "polar/fix-it".into(),
        base: "abc".into(),
        left_at: None,
    };
    let mut meta = chat.runtime.meta().clone();
    meta.work_in(worktree.clone(), path.clone());
    chat.store.save_meta(&meta).unwrap();
    chat.reopen();
    Created {
        worktree,
        working_dir: path,
        problems: Vec::new(),
        goes_with_chat: true,
    }
}

fn stand_in(made: &Created) {
    fs::create_dir_all(&made.working_dir).unwrap();
    fs::write(made.working_dir.join(".git"), "").unwrap();
}

#[test]
fn a_message_waits_while_the_worktree_of_its_chat_is_made_again() {
    let mut chat = Chat::new();
    chat.talk("Fix the build", "It was a typo.");
    let made = put_away(&mut chat);
    let sent = chat.runtime.send("Now the docs").unwrap();
    assert!(sent.worktree.is_some() && sent.events.is_none());
    assert_eq!(chat.runtime.preparing(), Some(Preparing::MakingAgain));
    assert!(chat.runtime.can_interrupt());

    stand_in(&made);
    let prepared = chat.runtime.worktree_made(Ok(made));
    chat.events = prepared.events;
    let session = Some("claude-session".to_owned());
    assert_eq!(chat.resumed(CLAUDE), [None, session], "it goes on");
    chat.reply("Done.");
    chat.end(TurnOutcome::Completed);
    chat.talk("Thanks", "Sure.");
    assert_eq!(chat.resumed(CLAUDE).len(), 2, "the session stays");
}

#[test]
fn a_message_stopped_before_its_worktree_is_back_leaves_no_trace() {
    let mut chat = Chat::new();
    chat.talk("Fix the build", "It was a typo.");
    let made = put_away(&mut chat);
    chat.pick(CODEX);
    let before = chat.rows();

    chat.runtime.send("Now the docs").unwrap();
    chat.runtime.interrupt().unwrap();
    assert_eq!(chat.runtime.preparing(), Some(Preparing::Removing));
    stand_in(&made);
    let prepared = chat.runtime.worktree_made(Ok(made));
    assert_eq!(prepared.returned, Some("Now the docs".into()));
    assert!(prepared.left_over.is_none(), "it is there for the next one");
    assert_eq!(chat.rows(), before);
    assert!(chat.runtime.hands_over(), "Codex has read nothing yet");
    chat.reopen();
    assert_eq!(chat.rows(), before);

    chat.talk("Now the docs", "Done.");
    assert!(chat.history(CODEX).unwrap().contains("It was a typo."));
}

#[test]
fn a_harness_picked_while_the_worktree_is_made_again_gets_the_conversation() {
    let mut chat = Chat::new();
    chat.talk("Fix the build", "It was a typo.");
    put_away(&mut chat);
    chat.runtime.send("Now the docs").unwrap();
    chat.pick(CODEX);
    assert_eq!(chat.current(), CLAUDE, "it waits as in any turn");
    let failed = Err(anyhow::anyhow!("The disk is full."));
    let prepared = chat.runtime.worktree_made(failed);
    assert_eq!(prepared.problem.as_deref(), Some("The disk is full."));
    assert_eq!(chat.current(), CODEX);
    assert!(chat.runtime.hands_over());
    assert_eq!(chat.rows(), ["Fix the build", "It was a typo."]);
}

#[test]
fn a_session_is_only_at_rest_if_nothing_is_lost_by_ending_it() {
    let mut chat = Chat::new();
    assert!(chat.runtime.is_at_rest());
    chat.send("Fix the build");
    assert!(!chat.runtime.is_at_rest(), "a turn runs");
    chat.reply("It was a typo.");
    chat.end(TurnOutcome::Completed);
    assert!(chat.runtime.is_at_rest());
    let task = BackgroundTask {
        id: "1".into(),
        label: "Server".into(),
        command: None,
        output: None,
    };
    chat.emit(HarnessEvent::BackgroundChanged { tasks: vec![task] });
    assert!(!chat.runtime.is_at_rest(), "a server runs");
    chat.emit(HarnessEvent::BackgroundChanged { tasks: Vec::new() });

    chat.pick(FORGETFUL);
    chat.talk("Now the docs", "Done.");
    assert!(!chat.runtime.is_at_rest(), "it could not go on");
    chat.runtime.end_session();
    assert!(chat.runtime.is_at_rest());
}

fn beside(main: &Chat) -> Chat {
    let meta = main.runtime.meta().side_chat();
    let mut side = Chat::new();
    side.runtime = open(meta, &main.store, &side.harnesses);
    side.store = main.store.clone();
    side
}

#[test]
fn a_side_chat_is_told_what_was_said_in_the_other_one_until_it_has_read_it() {
    let mut main = Chat::new();
    main.talk("Fix the build", "It was a typo.");
    let mut side = beside(&main);
    assert_eq!(side.store.list().unwrap().len(), 1, "it is not saved yet");

    side.send("Which one?");
    assert!(side.history(CLAUDE).unwrap().contains("It was a typo."));
    side.end(failed());
    side.talk("Which typo?", "In main.rs.");
    let told = side.history(CLAUDE).unwrap();
    assert!(
        told.contains("beside another one, \"Fix the build\""),
        "{told}"
    );
    side.talk("Thanks", "Sure.");
    assert_eq!(side.history(CLAUDE), None);
    assert_eq!(side.store.list().unwrap().len(), 2);
    assert_eq!(main.rows(), ["Fix the build", "It was a typo."]);

    side.pick(CODEX);
    side.talk("Fix it", "Done.");
    let told = side.history(CODEX).unwrap();
    let (first, then) = told.split_once("The user moved this chat").unwrap();
    assert!(first.contains("It was a typo.") && then.contains("In main.rs."));

    side.runtime.rewind_to(&side.message("Which one?")).unwrap();
    side.talk("Where?", "There.");
    assert!(side.history(CODEX).unwrap().contains("It was a typo."));
}
