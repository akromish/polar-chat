use serde_json::{Value, json};

use super::*;

const SIZE: (f32, f32) = (1280., 800.);

const TASK: &str =
    "Add a dark mode to the settings page. Run the tests and report what you changed.";

pub(super) struct Member {
    pub(super) options: SessionOptions,
    pub(super) sent: Vec<Message>,
    interrupted: bool,
    events: async_channel::Sender<HarnessEvent>,
}

#[derive(Clone, Default)]
pub(super) struct Crew(pub(super) Arc<Mutex<Vec<Member>>>);

struct Seat {
    crew: Crew,
    at: usize,
}

impl Harness for Crew {
    fn id(&self) -> HarnessId {
        HarnessId::new("claude")
    }

    fn name(&self) -> &str {
        "Claude Code"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            interrupt: true,
            steer: true,
            switch_model: true,
            app_tools: true,
            permission_modes: &[
                PermissionMode::Plan,
                PermissionMode::Ask,
                PermissionMode::AcceptEdits,
                PermissionMode::FullAccess,
            ],
            ..Capabilities::default()
        }
    }

    fn full_access_still_asks(&self) -> Option<&str> {
        Some("Claude Code still asks where its own settings say so.")
    }

    fn models(&self) -> anyhow::Result<Vec<Model>> {
        Lookalike.models()
    }

    fn start(&self, options: SessionOptions) -> anyhow::Result<SessionHandle> {
        let (events, receiver) = async_channel::unbounded();
        let mut members = self.0.lock().unwrap();
        members.push(Member {
            options,
            sent: Vec::new(),
            interrupted: false,
            events,
        });
        let session = Box::new(Seat {
            crew: self.clone(),
            at: members.len() - 1,
        });
        Ok(SessionHandle {
            session,
            events: receiver,
        })
    }
}

impl Seat {
    fn member(&self, act: impl FnOnce(&mut Member)) {
        act(&mut self.crew.0.lock().unwrap()[self.at]);
    }
}

impl Session for Seat {
    fn send(&mut self, message: &Message) -> anyhow::Result<()> {
        self.member(|member| member.sent.push(message.clone()));
        self.crew.emit(self.at, [HarnessEvent::TurnStarted]);
        Ok(())
    }

    fn respond(&mut self, request_id: &str, _: Response) -> anyhow::Result<()> {
        let request_id = request_id.to_owned();
        let resolved = HarnessEvent::RequestResolved { request_id };
        self.crew.emit(self.at, [resolved]);
        Ok(())
    }

    fn interrupt(&mut self) -> anyhow::Result<()> {
        self.member(|member| member.interrupted = true);
        let outcome = TurnOutcome::Interrupted;
        self.crew
            .emit(self.at, [HarnessEvent::TurnEnded { outcome }]);
        Ok(())
    }

    fn set_permission_mode(&mut self, _: PermissionMode) -> anyhow::Result<()> {
        Ok(())
    }

    fn switch_model(&mut self, _: &RunSettings) -> anyhow::Result<()> {
        Ok(())
    }
}

impl Crew {
    pub(super) fn emit(&self, at: usize, events: impl IntoIterator<Item = HarnessEvent>) {
        let members = self.0.lock().unwrap();
        for event in events {
            members[at].events.try_send(event).unwrap();
        }
    }

    pub(super) fn say(&self, at: usize, text: &str) {
        let item = Item {
            id: ThreadId::generate().to_string(),
            kind: ItemKind::AssistantMessage { text: text.into() },
        };
        let started = HarnessEvent::ItemStarted { item: item.clone() };
        self.emit(at, [started, HarnessEvent::ItemCompleted { item }]);
    }

    pub(super) fn reply(&self, at: usize, text: &str) {
        self.say(at, text);
        let outcome = TurnOutcome::Completed;
        self.emit(at, [HarnessEvent::TurnEnded { outcome }]);
    }

    pub(super) fn ask(&self, at: usize) {
        let request = Request {
            id: ThreadId::generate().to_string(),
            item_id: None,
            kind: RequestKind::Approval {
                title: "Bash".into(),
                detail: "npm install theme-kit".into(),
                options: vec![Decision::Accept, Decision::Decline],
            },
        };
        self.emit(at, [HarnessEvent::RequestOpened { request }]);
    }

    pub(super) fn sent_to(&self, at: usize) -> Vec<Message> {
        self.0.lock().unwrap()[at].sent.clone()
    }

    fn interrupted(&self) -> Vec<bool> {
        let members = self.0.lock().unwrap();
        members.iter().map(|member| member.interrupted).collect()
    }
}

pub(super) fn open_crew(window_size: (f32, f32)) -> (Harnessed, Toolbox, Crew) {
    let crew = Crew::default();
    let sockets = tempfile::tempdir().unwrap();
    let socket = sockets.path().join("tools.sock");
    let tools = polar_engine::AppTools::start_at(socket, "/Applications/Polar Code".into());
    let mut app = open_workspace_changed(
        vec![Arc::new(crew.clone())],
        window_size,
        |_| {},
        |options| options.app_tools = Some(tools.unwrap()),
    );
    with_app_keys(&mut app);
    let home = app.home();
    app.wait_until("the models are listed", |cx| {
        home.read(cx).model_id().is_some()
    });
    let (thread, _) = app.start_chat(
        "Implement a dark mode using Opus 5.5 medium and Sonnet 5.5 high, and give me a \
         summary of the differences",
    );
    let chat = app
        .cx
        .update(|cx| thread.read(cx).state().meta().id.clone());
    rename(&mut app, &chat, "Dark mode, compared");
    let toolbox = toolbox_of(&mut app, sockets, chat);
    (app, toolbox, crew)
}

pub(super) fn toolbox_of(
    app: &mut Harnessed,
    sockets: tempfile::TempDir,
    chat: ThreadId,
) -> Toolbox {
    let server = app.window.update(&mut app.cx, |workspace, _, _| {
        workspace.tool_server_for(&chat).unwrap()
    });
    Toolbox::of(server.unwrap(), sockets, chat)
}

fn rename(app: &mut Harnessed, chat: &ThreadId, title: &str) {
    let window = app.window;
    let thread = app.cx.update(|cx| window.read(cx).thread(chat)).unwrap();
    app.cx.update(|cx| {
        thread.update(cx, |thread, cx| {
            thread.run(cx, &mut |chat| chat.rename(title))
        })
    });
    app.cx.run_until_parked();
}

fn told(app: &mut Harnessed, toolbox: &Toolbox, tool: &str, arguments: Value) -> String {
    let output = toolbox.call(app, tool, arguments);
    let text = text_of(&output);
    assert!(!output.is_error, "{tool}: {text}");
    text
}

fn refused(app: &mut Harnessed, toolbox: &Toolbox, tool: &str, arguments: Value) -> String {
    let output = toolbox.call(app, tool, arguments);
    let text = text_of(&output);
    assert!(output.is_error, "{tool}: {text}");
    text
}

fn start(app: &mut Harnessed, toolbox: &Toolbox, model: &str, effort: &str) -> String {
    let title = format!("Dark mode with {model}");
    let arguments = json!({
        "task": TASK, "title": title, "worktree": false, "model": model, "effort": effort,
    });
    told(app, toolbox, "chat_start", arguments)
}

fn start_both(app: &mut Harnessed, toolbox: &Toolbox) {
    start(app, toolbox, "Opus 5.5", "medium");
    start(app, toolbox, "Sonnet 5.5", "high");
}

fn chat_called(app: &mut Harnessed, title: &str) -> ThreadMeta {
    let window = app.window;
    app.cx.update(|cx| {
        let threads = window.read(cx).threads();
        let found = threads.iter().find(|meta| meta.title == title);
        found.unwrap_or_else(|| panic!("no chat {title}")).clone()
    })
}

fn sections(app: &mut Harnessed) -> [Vec<String>; 3] {
    let window = app.window;
    app.cx.update(|cx| window.read(cx).section_titles(cx))
}

fn nested(app: &mut Harnessed) -> Vec<String> {
    let window = app.window;
    app.cx
        .update(|cx| window.read(cx).nested_titles("Dark mode, compared", cx))
}

pub(super) fn open_chat(
    app: &mut Harnessed,
    id: &ThreadId,
) -> (Entity<Thread>, Entity<ThreadView>) {
    let id = id.clone();
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.select(id, window, cx);
        })
        .unwrap();
    app.cx.run_until_parked();
    app.active().unwrap()
}

fn only(title: &str) -> Vec<String> {
    vec![title.to_owned()]
}

const PARENT: &str = "Dark mode, compared";
const OPUS: &str = "Dark mode with Opus 5.5";
const SONNET: &str = "Dark mode with Sonnet 5.5";

#[test]
fn two_models_do_one_task_side_by_side_and_their_reports_come_back_together() {
    let (mut app, toolbox, crew) = open_crew(SIZE);
    let (parent, view) = app.active().unwrap();

    let started = start(&mut app, &toolbox, "Opus 5.5", "medium");
    let opus = chat_called(&mut app, OPUS);
    let expected = format!(
        "Started {} on Claude Code, Opus 5.5, medium",
        ChatRef::from(&opus)
    );
    assert!(started.starts_with(&expected), "{started}");
    start(&mut app, &toolbox, "Sonnet 5.5", "high");
    let sonnet = chat_called(&mut app, SONNET);

    for (at, meta, model, effort) in [
        (1, &opus, "opus", Effort::Medium),
        (2, &sonnet, "sonnet", Effort::High),
    ] {
        assert_eq!(meta.parent.as_ref(), Some(&toolbox.chat));
        assert_eq!(meta.reports_to, std::slice::from_ref(&toolbox.chat));
        let members = crew.0.lock().unwrap();
        let options = &members[at].options;
        assert_eq!(options.model.as_deref(), Some(model));
        assert_eq!(options.effort, Some(effort));
        assert_eq!(options.working_dir, members[0].options.working_dir);
        assert!(options.tools.is_some(), "a subagent has the tools as well");
        assert_eq!(members[at].sent[0].text, TASK);
    }
    app.cx.update(|cx| {
        let active = app.window.read(cx).active_thread();
        assert_eq!(
            active,
            Some(parent.clone()),
            "the user stays where they are"
        );
    });

    crew.reply(0, "I started both. I will compare them when they are done.");
    app.cx.run_until_parked();
    assert_eq!(sections(&mut app), [vec![], only(PARENT), vec![]]);
    assert_eq!(nested(&mut app), [OPUS, SONNET]);
    app.save_snapshot("subagents-working.png", SIZE);

    crew.reply(
        1,
        "I added a `Theme` setting and a toggle. All 41 tests pass.",
    );
    app.cx.run_until_parked();
    assert_eq!(crew.sent_to(0).len(), 1, "it waits for the other one");
    app.save_snapshot("subagents-one-done.png", SIZE);

    crew.reply(
        2,
        "I followed the system's setting. 40 tests pass, one is flaky.",
    );
    app.cx.run_until_parked();
    let sent = crew.sent_to(0);
    assert_eq!(sent.len(), 2, "both reports are one message");
    for said in ["All 41 tests pass", "one is flaky", "Opus 5.5, medium"] {
        assert!(sent[1].text.contains(said), "{}", sent[1].text);
    }
    let chats = vec![ChatRef::from(&opus), ChatRef::from(&sonnet)];
    let Some(Origin::Reports { chats: reported }) = &sent[1].origin else {
        panic!("the message says that it is reports");
    };
    assert_eq!(*reported, chats, "in the order they were started");
    assert_eq!(chat_called(&mut app, OPUS).reports_to, []);
    app.cx.update(|cx| {
        assert!(view.read(cx).family().awaited().next().is_none());
        assert!(parent.read(cx).state().is_working());
    });

    crew.reply(
        0,
        "Both work. **Opus 5.5** added a setting; **Sonnet 5.5** follows the system.",
    );
    app.cx.run_until_parked();
    assert_eq!(sections(&mut app), [only(PARENT), vec![], vec![]]);
    app.save_snapshot("subagents-reported.png", SIZE);
    app.cx
        .update(|cx| view.update(cx, |view, cx| view.open_everything(cx)));
    app.save_snapshot("subagents-reported-open.png", SIZE);

    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.new_chat(window, cx)
        })
        .unwrap();
    assert_eq!(nested(&mut app), [""; 0], "they are out of the way");

    let (_, child) = open_chat(&mut app, &opus.id);
    assert_eq!(nested(&mut app), [OPUS, SONNET], "but still at hand");
    app.save_snapshot("subagent.png", SIZE);
    app.cx.update(|cx| {
        let parent = child.read(cx).family().parent.clone();
        assert_eq!(parent.unwrap().id, toolbox.chat);
    });
}

#[test]
fn stopping_a_chat_stops_its_subagents_and_nothing_comes_back() {
    let (mut app, toolbox, crew) = open_crew(SIZE);
    start_both(&mut app, &toolbox);
    let (parent, _) = app.active().unwrap();
    app.cx
        .update(|cx| parent.update(cx, |thread, cx| thread.interrupt(cx)));
    app.cx.run_until_parked();
    assert_eq!(crew.interrupted(), [true; 3]);
    assert_eq!(crew.sent_to(0).len(), 1);
    assert_eq!(chat_called(&mut app, OPUS).reports_to, []);
    assert_eq!(sections(&mut app), [only(PARENT), vec![], vec![]]);
}

#[test]
fn a_subagent_stopped_by_the_user_is_reported_as_stopped() {
    let (mut app, toolbox, crew) = open_crew(SIZE);
    start(&mut app, &toolbox, "Opus 5.5", "medium");
    crew.reply(0, "Started.");
    app.cx.run_until_parked();
    let opus = chat_called(&mut app, OPUS).id;
    let window = app.window;
    let thread = app.cx.update(|cx| window.read(cx).thread(&opus)).unwrap();
    app.cx
        .update(|cx| thread.update(cx, |thread, cx| thread.interrupt(cx)));
    app.cx.run_until_parked();
    let report = &crew.sent_to(0)[1].text;
    assert!(report.contains("stopped"), "{report}");
}

#[test]
fn a_subagent_that_asks_brings_its_family_to_the_ready_chats() {
    let (mut app, toolbox, crew) = open_crew(SIZE);
    start_both(&mut app, &toolbox);
    crew.reply(0, "I started both.");
    crew.ask(2);
    app.cx.run_until_parked();
    assert_eq!(sections(&mut app), [only(PARENT), vec![], vec![]]);
    assert_eq!(nested(&mut app), [OPUS, SONNET]);
    app.save_snapshot("subagent-asks.png", SIZE);

    let id = toolbox.chat.clone();
    app.window
        .update(&mut app.cx, |workspace, _, cx| {
            workspace.set_completed(&id, true, cx)
        })
        .unwrap();
    assert_eq!(
        sections(&mut app),
        [only(SONNET), only(OPUS), only(PARENT)],
        "with their chat put away, they are not hidden with it"
    );
}

#[test]
fn a_deleted_subagent_holds_nothing_up_and_a_deleted_parent_leaves_its_subagents() {
    let (mut app, toolbox, crew) = open_crew(SIZE);
    start_both(&mut app, &toolbox);
    crew.reply(0, "I started both.");
    crew.reply(1, "Done, with 41 tests.");
    app.cx.run_until_parked();
    let delete = |app: &mut Harnessed, id: ThreadId| {
        app.window
            .update(&mut app.cx, |workspace, window, cx| {
                workspace.ask_to_delete(id, window, cx)
            })
            .unwrap();
        app.save_snapshot("delete-parent.png", SIZE);
        app.window
            .update(&mut app.cx, |workspace, window, cx| {
                workspace.confirm_question(window, cx)
            })
            .unwrap();
        app.cx.run_until_parked();
    };
    let sonnet = chat_called(&mut app, SONNET).id;
    delete(&mut app, sonnet);
    let sent = crew.sent_to(0);
    assert_eq!(sent.len(), 2, "what is done is reported");
    assert!(sent[1].text.contains("41 tests"));

    delete(&mut app, toolbox.chat.clone());
    assert_eq!(sections(&mut app)[0], [OPUS], "it stands on its own now");
}

#[test]
fn an_agent_finds_reads_and_writes_to_other_chats() {
    let (mut app, toolbox, crew) = open_crew(SIZE);
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.new_chat(window, cx)
        })
        .unwrap();
    app.start_chat("Why does the login fail on Mondays?");
    crew.reply(1, "The session table is emptied on Sunday night.");
    app.cx.run_until_parked();
    let login = "Why does the login fail on Mondays?";
    let meta = chat_called(&mut app, login);
    let link = ChatRef::from(&meta).link();

    let listed = told(&mut app, &toolbox, "chat_list", json!({"query": "sunday"}));
    assert!(listed.contains(&link), "{listed}");
    let none = told(&mut app, &toolbox, "chat_list", json!({"query": "walrus"}));
    assert!(!none.contains(&link), "{none}");

    let read = told(&mut app, &toolbox, "chat_read", json!({"chat": link}));
    assert!(read.contains("emptied on Sunday night"), "{read}");

    let message = json!({"chat": login, "message": "Which job empties it?"});
    told(&mut app, &toolbox, "chat_send", message);
    crew.reply(1, "The nightly cleanup.");
    crew.reply(0, "I asked.");
    app.cx.run_until_parked();
    let answered = &crew.sent_to(0)[1];
    assert!(answered.text.contains("The nightly cleanup."));
    app.save_snapshot("message-from-a-chat.png", SIZE);

    let change = json!({"chat": link, "title": "Monday logins", "state": "completed"});
    told(&mut app, &toolbox, "chat_update", change);
    assert!(chat_called(&mut app, "Monday logins").is_completed());

    let unknown = refused(&mut app, &toolbox, "chat_read", json!({"chat": "Payroll"}));
    assert!(
        unknown.contains("No chat is called \"Payroll\""),
        "{unknown}"
    );
    let own = json!({"chat": toolbox.chat.to_string(), "message": "Hello"});
    refused(&mut app, &toolbox, "chat_send", own);
}

#[test]
fn an_agent_cannot_go_beyond_its_own_permissions_through_another_chat() {
    let (mut app, toolbox, crew) = open_crew(SIZE);
    let wider = json!({"task": TASK, "worktree": false, "permission_mode": "full access"});
    let text = refused(&mut app, &toolbox, "chat_start", wider);
    assert!(text.contains("full access"), "{text}");
    let missing = json!({"task": TASK, "worktree": false, "model": "Opus 9"});
    let text = refused(&mut app, &toolbox, "chat_start", missing);
    assert!(text.contains("Opus 5.5"), "it says what there is: {text}");
    assert_eq!(crew.0.lock().unwrap().len(), 1, "nothing was started");

    start(&mut app, &toolbox, "Opus 5.5", "medium");
    let opus = chat_called(&mut app, OPUS);
    let window = app.window;
    let thread = app.cx.update(|cx| window.read(cx).thread(&opus.id));
    app.cx.update(|cx| {
        thread.unwrap().update(cx, |thread, cx| {
            thread.select_permission_mode(PermissionMode::FullAccess, cx)
        })
    });
    app.cx.run_until_parked();
    let message = json!({"chat": OPUS, "message": "Delete everything"});
    let text = refused(&mut app, &toolbox, "chat_send", message);
    assert!(text.contains("Only the user can do that"), "{text}");
    assert_eq!(crew.sent_to(1).len(), 1);
}

#[test]
fn subagents_that_change_files_each_get_a_worktree() {
    let (mut app, _first, crew) = open_crew(SIZE);
    let repo = make_repository(app._data.path());
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.new_chat(window, cx)
        })
        .unwrap();
    let home = app.home();
    app.cx
        .update(|cx| home.update(cx, |home, cx| home.pick_repo(Some("jobradar"), cx)));
    app.cx.run_until_parked();
    let (thread, _) = app.start_chat("Try it twice");
    let chat = app
        .cx
        .update(|cx| thread.read(cx).state().meta().id.clone());
    let toolbox = toolbox_of(&mut app, tempfile::tempdir().unwrap(), chat);
    for title in ["First try", "Second try"] {
        let arguments = json!({"task": TASK, "title": title, "worktree": true});
        let said = told(&mut app, &toolbox, "chat_start", arguments);
        assert!(said.contains("in a new worktree made from main"), "{said}");
    }
    app.wait_until("both have started", |_| crew.0.lock().unwrap().len() == 4);
    let folders: Vec<PathBuf> = crew.0.lock().unwrap()[2..]
        .iter()
        .map(|member| member.options.working_dir.clone())
        .collect();
    assert_ne!(folders[0], folders[1]);
    for folder in &folders {
        assert_ne!(*folder, repo);
        assert!(folder.join("main.rs").is_file(), "{}", folder.display());
    }
}

fn composer(app: &mut Harnessed) -> Entity<MessageInput> {
    let (_, view) = app.active().unwrap();
    app.cx.update(|cx| view.read(cx).input())
}

#[test]
fn a_chat_is_mentioned_from_the_composer_and_read_by_the_agent() {
    let (mut app, _, crew) = open_crew(SIZE);
    crew.reply(0, "The toggle is in place.");
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.new_chat(window, cx)
        })
        .unwrap();
    app.start_chat("Write the release notes");
    crew.reply(1, "What should they say?");
    app.cx.run_until_parked();
    let input = composer(&mut app);
    let offered = |app: &mut Harnessed| app.cx.update(|cx| input.read(cx).chats_offered());

    app.press("s e e space @");
    assert_eq!(offered(&mut app), Some(only(PARENT)), "never this chat");
    app.save_snapshot("mention-menu.png", SIZE);
    app.press("q");
    assert_eq!(offered(&mut app), None);
    app.press("backspace d a r k escape");
    assert_eq!(offered(&mut app), None);
    app.press("space");
    assert_eq!(offered(&mut app), None, "it stays closed for this mention");
    app.press("backspace backspace backspace backspace backspace backspace @ d a r k");
    assert_eq!(offered(&mut app), Some(only(PARENT)));
    app.press("enter");
    assert_eq!(offered(&mut app), None);
    app.cx.update(|cx| {
        let input = input.read(cx);
        assert_eq!(input.text(cx), "see \"Dark mode, compared\" ");
        assert_eq!(input.attached(), [PARENT]);
    });
    app.save_snapshot("mentioned-chat.png", SIZE);

    app.press("enter");
    let sent = &crew.sent_to(1)[1];
    let mentioned: Vec<&ChatRef> = sent.chats().collect();
    assert_eq!(mentioned.len(), 1);
    let note = sent.history.as_deref().unwrap();
    assert!(note.contains(&mentioned[0].link()), "{note}");
    assert!(note.contains("chat_read"), "{note}");
    crew.reply(1, "The notes are written.");
    app.save_snapshot("mentioned-chat-sent.png", SIZE);
}

#[test]
fn the_tool_that_a_mention_names_is_offered() {
    let tools = polar_mcp::app_tools();
    let names: Vec<&str> = tools.iter().map(|tool| tool.name).collect();
    assert!(names.contains(&polar_core::chats::READ_CHAT_TOOL));
}

#[test]
fn a_pasted_link_to_a_chat_becomes_a_mention() {
    let (mut app, toolbox, crew) = open_crew(SIZE);
    crew.reply(0, "Done.");
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.new_chat(window, cx)
        })
        .unwrap();
    app.start_chat("Write the release notes");
    let input = composer(&mut app);
    let known = format!("polar-code://chat/{}", toolbox.chat);
    let unknown = format!("polar-code://chat/{}", ThreadId::generate());
    for (link, text, attached) in [
        (
            toolbox.chat.to_string(),
            "\"Dark mode, compared\"",
            vec![PARENT],
        ),
        (known, "\"Dark mode, compared\"", vec![PARENT]),
        (unknown.clone(), unknown.as_str(), vec![]),
    ] {
        app.cx
            .update(|cx| cx.write_to_clipboard(ClipboardItem::new_string(link)));
        app.press("cmd-v");
        app.cx.update(|cx| {
            assert_eq!(input.read(cx).text(cx), text);
            assert_eq!(input.read(cx).attached(), attached);
        });
        app.window
            .update(&mut app.cx, |_, window, cx| {
                input.update(cx, |input, cx| input.clear(window, cx));
            })
            .unwrap();
    }
}

fn open_link(app: &mut Harnessed, id: &ThreadId) {
    let link = crate::ui::OpenChat(id.clone());
    app.window
        .update(&mut app.cx, |_, window, cx| {
            window.dispatch_action(Box::new(link), cx)
        })
        .unwrap();
    app.cx.run_until_parked();
}

pub(super) fn chat_beside(app: &mut Harnessed) -> Option<Entity<ThreadView>> {
    let (panel, open) = panel_of(app);
    let shown = app.cx.update(|cx| panel.read(cx).chat_shown().cloned());
    shown.filter(|_| open)
}

pub(super) fn tabs(app: &mut Harnessed) -> Vec<String> {
    let (panel, _) = panel_of(app);
    app.cx.update(|cx| panel.read(cx).tab_labels(cx))
}

pub(super) fn typed_in(app: &mut Harnessed, view: &Entity<ThreadView>) -> String {
    app.cx.update(|cx| view.read(cx).input_text(cx))
}

#[test]
fn a_subagent_opens_beside_its_chat_and_is_written_to_there() {
    let (mut app, toolbox, crew) = open_crew(SIZE);
    start_both(&mut app, &toolbox);
    crew.reply(0, "I started both. I will compare them when they are done.");
    crew.say(1, "The settings page has no theme yet. I will add one.");
    app.cx.run_until_parked();
    let (parent, page) = app.active().unwrap();
    let opus = chat_called(&mut app, OPUS).id;

    open_link(&mut app, &opus);
    assert_eq!(
        app.active().unwrap().0,
        parent,
        "its chat stays on the page"
    );
    assert_eq!(tabs(&mut app), [OPUS]);
    let beside = chat_beside(&mut app).unwrap();
    app.save_snapshot("subagent-beside.png", SIZE);

    app.press("h i enter");
    assert_eq!(typed_in(&mut app, &page), "");
    assert_eq!(crew.sent_to(0).len(), 1);
    crew.reply(1, "I added a `Theme` setting.");
    app.cx.run_until_parked();
    assert_eq!(crew.sent_to(1).last().unwrap().text, "hi");
    let meta = chat_called(&mut app, OPUS);
    assert_eq!(meta.unseen, None, "it is on screen");
    app.press("l a t e r");
    assert_eq!(typed_in(&mut app, &beside), "later");

    let sonnet = chat_called(&mut app, SONNET).id;
    crew.reply(2, "I followed the system's setting.");
    app.cx.run_until_parked();
    assert!(chat_called(&mut app, SONNET).unseen.is_some());
    open_link(&mut app, &sonnet);
    open_link(&mut app, &sonnet);
    assert_eq!(tabs(&mut app), [OPUS, SONNET]);
    assert_eq!(chat_called(&mut app, SONNET).unseen, None);

    open_chat(&mut app, &opus);
    assert_eq!(app.active().unwrap().1, beside, "it is the same chat");
    assert_eq!(typed_in(&mut app, &beside), "later");
    open_link(&mut app, &toolbox.chat);
    assert_eq!(
        app.active().unwrap().0,
        parent,
        "a chat above opens on the page"
    );
}

#[test]
fn the_panel_lists_a_chats_subagents_and_follows_them() {
    let (mut app, toolbox, crew) = open_crew(SIZE);
    start_both(&mut app, &toolbox);
    crew.reply(0, "I started both.");
    crew.reply(
        1,
        "I added a `Theme` setting and a toggle. All 41 tests pass.",
    );
    crew.say(
        2,
        "The page follows the system now. **Next** I run the tests.",
    );
    app.cx.run_until_parked();
    app.press("cmd-j");
    app.save_snapshot("panel-subagents-offer.png", SIZE);
    app.press("s");
    assert_eq!(tabs(&mut app), ["Subagents"]);
    app.save_snapshot("subagents-list.png", SIZE);
    let summary = |app: &mut Harnessed| {
        let (_, view) = app.active().unwrap();
        app.cx
            .update(|cx| view.read(cx).family().summary().unwrap())
    };
    assert_eq!(summary(&mut app), "1 working, 1 done");
    crew.ask(2);
    app.cx.run_until_parked();
    assert_eq!(summary(&mut app), "1 needs your answer, 1 done");
    app.save_snapshot("subagents-list-asks.png", SIZE);
}

#[test]
fn the_buttons_of_a_subagent_beside_its_chat_lead_to_the_list_and_to_the_page() {
    let (mut app, toolbox, crew) = open_crew(SIZE);
    start_both(&mut app, &toolbox);
    crew.reply(0, "I started both.");
    app.cx.run_until_parked();
    let (parent, _) = app.active().unwrap();
    app.save_snapshot("subagents-working.png", SIZE);

    app.click(560., 650.);
    app.cx.run_until_parked();
    let beside = chat_beside(&mut app).expect("a row above the composer opens it beside");
    assert_eq!(app.active().unwrap().0, parent);
    app.cx.capture_screenshot(app.window.into()).unwrap();
    app.click(822., 67.);
    app.cx.run_until_parked();
    assert_eq!(tabs(&mut app), [OPUS, "Subagents"]);
    app.save_snapshot("subagents-list-behind.png", SIZE);
    app.click(960., 112.);
    app.cx.run_until_parked();
    assert_eq!(chat_beside(&mut app), Some(beside.clone()));
    app.cx.capture_screenshot(app.window.into()).unwrap();
    app.click(1259., 67.);
    app.cx.run_until_parked();
    assert_eq!(app.active().unwrap().1, beside);
    app.save_snapshot("subagent-on-the-page.png", SIZE);
}

#[test]
fn a_subagent_is_stopped_from_the_list() {
    let (mut app, toolbox, crew) = open_crew(SIZE);
    start_both(&mut app, &toolbox);
    crew.reply(0, "I started both.");
    app.cx.run_until_parked();
    app.press("cmd-j s");
    app.cx.capture_screenshot(app.window.into()).unwrap();
    app.click(1251., 114.);
    app.cx.run_until_parked();
    assert_eq!(crew.interrupted(), [false, true, false]);
}

#[test]
fn what_a_subagent_asks_is_answered_beside_its_chat_in_a_narrow_panel() {
    const NARROW: (f32, f32) = (960., 700.);
    let (mut app, toolbox, crew) = open_crew(NARROW);
    start(&mut app, &toolbox, "Opus 5.5", "medium");
    crew.reply(0, "Started.");
    crew.ask(1);
    app.cx.run_until_parked();
    let opus = chat_called(&mut app, OPUS).id;
    open_link(&mut app, &opus);
    app.save_snapshot("subagent-beside-narrow.png", NARROW);
    let asks = |app: &mut Harnessed| sections(app)[0] == [PARENT];
    assert!(asks(&mut app));
    app.click(691., 576.);
    app.cx.run_until_parked();
    assert!(!asks(&mut app));
}

#[test]
fn a_deleted_subagent_leaves_no_tab() {
    let (mut app, toolbox, _) = open_crew(SIZE);
    start_both(&mut app, &toolbox);
    let (opus, sonnet) = (
        chat_called(&mut app, OPUS).id,
        chat_called(&mut app, SONNET).id,
    );
    open_link(&mut app, &opus);
    open_link(&mut app, &sonnet);
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.show_background(&sonnet, window, cx);
        })
        .unwrap();
    app.cx.run_until_parked();
    let background = format!("Background of {SONNET}");
    assert_eq!(tabs(&mut app), [OPUS, SONNET, &background]);
    app.save_snapshot("background-of-a-subagent.png", SIZE);
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.ask_to_delete(sonnet, window, cx);
            workspace.confirm_question(window, cx);
        })
        .unwrap();
    app.cx.run_until_parked();
    assert_eq!(tabs(&mut app), [OPUS]);
    app.press("h i");
    let (_, page) = app.active().unwrap();
    assert_eq!(
        typed_in(&mut app, &page),
        "hi",
        "the keyboard is on the page"
    );
}

#[test]
fn after_a_restart_the_list_reads_how_each_subagent_ended() {
    let parent = ThreadId::generate();
    let save = |store: &ThreadStore, id: ThreadId, title: &str, kinds: Vec<ItemKind>| {
        let harness = HarnessId::new(ReplayHarness::ID);
        let mut meta = ThreadMeta::new(id, title, harness, "/tmp".into());
        meta.parent = (meta.id != parent).then(|| parent.clone());
        store.save_meta(&meta).unwrap();
        for kind in kinds {
            let id = ThreadId::generate().to_string();
            store.append_item(&meta.id, &Item { id, kind }).unwrap();
        }
    };
    let task = ItemKind::UserMessage {
        text: TASK.into(),
        attachments: Vec::new(),
        sent_from: None,
        steered: false,
        origin: None,
    };
    let reply = ItemKind::AssistantMessage {
        text: "## Done\n\nI added a `Theme` setting.".into(),
    };
    let time = ItemKind::TurnTime { millis: 72_000 };
    let finished = vec![task.clone(), reply, time];
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |store| {
        save(store, parent.clone(), PARENT, vec![task.clone()]);
        save(store, ThreadId::generate(), OPUS, finished);
        save(store, ThreadId::generate(), SONNET, vec![task]);
    });
    with_app_keys(&mut app);
    open_chat(&mut app, &parent);
    let summary = |app: &mut Harnessed| {
        let (_, view) = app.active().unwrap();
        app.cx
            .update(|cx| view.read(cx).family().summary().unwrap())
    };
    app.press("cmd-j");
    app.cx.run_until_parked();
    assert_eq!(summary(&mut app), "2 subagents", "nothing is read yet");
    app.press("s");
    app.save_snapshot("subagents-list-after-a-restart.png", SIZE);
    assert_eq!(summary(&mut app), "1 done, 1 cut off");
}

#[test]
fn dictation_goes_where_the_keyboard_is_and_one_composer_listens_at_a_time() {
    use polar_speech::{Event, Stop};

    let (mut app, toolbox, _) = open_crew(SIZE);
    start(&mut app, &toolbox, "Opus 5.5", "medium");
    let opus = chat_called(&mut app, OPUS).id;
    let (_, page) = app.active().unwrap();
    open_link(&mut app, &opus);
    let beside = chat_beside(&mut app).unwrap();

    let first = dictate(&mut app);
    says(&mut app, &first, &[Event::Listening]);
    let listens = |app: &mut Harnessed, view: &Entity<ThreadView>| {
        app.cx
            .update(|cx| view.read(cx).input().read(cx).is_dictating())
    };
    assert!(listens(&mut app, &beside));
    app.window
        .update(&mut app.cx, |_, window, cx| {
            page.update(cx, |view, cx| view.focus_input(window, cx))
        })
        .unwrap();
    let second = dictate(&mut app);
    assert!(listens(&mut app, &page));
    assert_eq!(first.stop(), Some(Stop::Finish));
    says(&mut app, &first, &[Event::Finished("Run it twice.".into())]);
    says(&mut app, &second, &[Event::Finished("And compare.".into())]);
    assert_eq!(typed_in(&mut app, &beside), "Run it twice.");
    assert_eq!(typed_in(&mut app, &page), "And compare.");

    open_link(&mut app, &opus);
    let third = dictate(&mut app);
    says(&mut app, &third, &[Event::Listening]);
    app.press("cmd-j");
    app.cx.run_until_parked();
    assert_eq!(third.stop(), Some(Stop::Finish), "it left the screen");
}
