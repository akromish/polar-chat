use std::collections::{BTreeMap, BTreeSet};

use gpui::{
    Bounds, KeyUpEvent, TestAppContext, TestDispatcher, VisualTestContext, WindowBounds,
    WindowOptions,
};
use polar_core::{FileLink, How};
use serde_json::Value;

use super::scores::score_models;
use super::updates::{Dated, offer_new};
use super::*;
use crate::file_view::FileMenu;
use crate::panel::Kind;

const SIZE: (f32, f32) = (1280., 1400.);
const MOST_TAB_STOPS: usize = 200;

struct Reader {
    cx: VisualTestContext,
    workspace: Entity<Workspace>,
    quran: Arc<StandInQuran>,
    data: tempfile::TempDir,
}

struct Node {
    role: String,
    name: String,
    value: Option<String>,
    parent: Option<String>,
    is_clickable: bool,
}

impl Node {
    fn is_control(&self) -> bool {
        const NOT_CONTROLS: [&str; 14] = [
            "Window",
            "Dialog",
            "AlertDialog",
            "Group",
            "Label",
            "List",
            "ListItem",
            "Menu",
            "RadioGroup",
            "TabList",
            "Document",
            "Region",
            "TextRun",
            "Terminal",
        ];
        self.is_clickable || !NOT_CONTROLS.contains(&self.role.as_str())
    }

    fn is_dialog(&self) -> bool {
        ["Dialog", "AlertDialog"].contains(&self.role.as_str())
    }
}

struct Tree {
    nodes: BTreeMap<String, Node>,
    focus: Option<String>,
    json: String,
}

impl Tree {
    fn of(json: String) -> Self {
        let tree: Value = serde_json::from_str(&json).unwrap();
        let drawn = tree["nodes"].as_object().unwrap();
        let id_of = |key: &str| drawn[key]["accesskit_id"].as_str().unwrap().to_owned();
        let mut parents = BTreeMap::new();
        for (key, node) in drawn {
            for child in node["children"].as_array().into_iter().flatten() {
                parents.insert(id_of(child.as_str().unwrap()), id_of(key));
            }
        }
        let nodes = drawn.iter().map(|(key, node)| {
            let id = id_of(key);
            let aria = &node["aria"];
            let text = |field: &str| aria[field].as_str().map(str::to_owned);
            let actions = aria["on_action"].as_array().into_iter().flatten();
            let read = Node {
                role: text("role").unwrap(),
                name: text("label").unwrap_or_default(),
                value: text("value"),
                parent: parents.get(&id).cloned(),
                is_clickable: actions.clone().any(|action| action == "Click"),
            };
            (id, read)
        });
        Self {
            nodes: nodes.collect(),
            focus: tree["gpui_focus"].as_str().map(id_of),
            json,
        }
    }

    fn is_inside(&self, id: &str, is_ancestor: impl Fn(&str) -> bool) -> bool {
        let mut at = self.nodes[id].parent.as_deref();
        while let Some(parent) = at {
            if is_ancestor(parent) {
                return true;
            }
            at = self.nodes[parent].parent.as_deref();
        }
        false
    }
}

fn open(harnesses: Vec<Arc<dyn Harness>>, seed: impl FnOnce(&ThreadStore)) -> Reader {
    open_after(harnesses, seed, |_| {})
}

fn open_after(
    harnesses: Vec<Arc<dyn Harness>>,
    seed: impl FnOnce(&ThreadStore),
    change: impl FnOnce(&mut WorkspaceOptions),
) -> Reader {
    let data = tempfile::tempdir().unwrap();
    let store = ThreadStore::open(data.path()).unwrap();
    seed(&store);
    let quran = Arc::new(StandInQuran::default());
    let microphone = Arc::new(StandInMicrophone::default());
    let mut options = stand_in_options(data.path(), store, harnesses, quran.clone(), microphone);
    change(&mut options);

    let text = Arc::new(gpui_platform_apple::AppleTextSystem::new());
    let app = TestAppContext::build_with_text_system(TestDispatcher::new(0), None, text);
    app.update(crate::ui::init);
    app.update(|cx| crate::ui::apply_theme(crate::theme::Scheme::Dark, cx));
    let bounds = Bounds::new(point(px(0.), px(0.)), size(px(SIZE.0), px(SIZE.1)));
    let shape = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        ..WindowOptions::default()
    };
    let opening = app.update(|cx| {
        cx.open_window(shape, |window, cx| {
            let workspace = cx.new(|cx| Workspace::new(options, window, cx));
            crate::ui::window_root(workspace, window, cx)
        })
    });
    let window = app.foreground_executor().block_test(opening).unwrap();
    let workspace = app.read(|cx| crate::ui::window_content(window.into(), cx));
    app.update(|cx| {
        crate::bind_keys(cx);
        crate::handle_workspace_actions(workspace.downgrade(), window.into(), cx);
    });
    let mut cx = VisualTestContext::from_window(window.into(), &app);
    cx.simulate_accessibility_activation();
    cx.run_until_parked();
    Reader {
        cx,
        workspace,
        quran,
        data,
    }
}

impl Reader {
    fn tree(&mut self) -> Tree {
        self.cx.run_until_parked();
        self.cx.update(|window, cx| window.draw(cx).clear(cx));
        let json = self.cx.update(|window, _| window.debug_a11y_tree_json());
        Tree::of(json.unwrap())
    }

    fn act(&mut self, act: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>)) {
        let workspace = self.workspace.clone();
        self.cx.update(|window, cx| {
            workspace.update(cx, |workspace, cx| act(workspace, window, cx));
        });
        self.cx.run_until_parked();
    }

    fn wait_until(&mut self, what: &str, mut done: impl FnMut(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            self.cx.run_until_parked();
            if self.cx.update(|_, cx| done(cx)) {
                return;
            }
            assert!(Instant::now() < deadline, "timed out waiting until {what}");
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn wait_until_offered(&mut self) {
        let workspace = self.workspace.clone();
        self.wait_until("the update is offered", |cx| {
            workspace.read(cx).updates().read(cx).has_offers()
        });
    }

    fn press(&mut self, keystrokes: &'static str) {
        for keystroke in keystrokes.split(' ') {
            self.cx.simulate_keystrokes(keystroke);
            let keystroke = Keystroke::parse(keystroke).unwrap();
            self.cx.simulate_event(KeyUpEvent { keystroke });
        }
        self.cx.run_until_parked();
    }

    fn click(&mut self, x: f32, y: f32) {
        let position = point(px(x), px(y));
        self.cx.simulate_click(position, Modifiers::default());
    }

    fn home(&mut self) -> Entity<HomeView> {
        self.workspace
            .read_with(&self.cx, |workspace, _| workspace.home())
    }

    fn start_chat(&mut self, text: &str) -> (Entity<Thread>, Entity<ThreadView>) {
        let home = self.home();
        self.cx.update(|window, cx| {
            home.update(cx, |home, cx| home.type_and_submit(text, window, cx));
        });
        self.cx.run_until_parked();
        self.chat()
    }

    fn chat(&mut self) -> (Entity<Thread>, Entity<ThreadView>) {
        self.workspace.read_with(&self.cx, |workspace, _| {
            let thread = workspace.active_thread().expect("a chat is on screen");
            (thread, workspace.active_view().unwrap())
        })
    }

    fn open_first_chat(&mut self) -> (Entity<Thread>, Entity<ThreadView>) {
        self.act(|workspace, window, cx| {
            let id = workspace.threads()[0].id.clone();
            workspace.select(id, window, cx);
        });
        self.chat()
    }

    fn focused(&mut self) -> String {
        let tree = self.tree();
        let focus = tree.focus.expect("what has the keyboard is in the tree");
        tree.nodes[&focus].name.clone()
    }

    fn tab_to(&mut self, name: &str) {
        for _ in 0..MOST_TAB_STOPS {
            self.press("tab");
            let focused = self.focused();
            if focused == name || focused.split(", ").next() == Some(name) {
                return;
            }
        }
        panic!("Tab does not reach {name:?}");
    }

    fn names(&mut self, role: &str) -> Vec<String> {
        let tree = self.tree();
        let of_role = tree.nodes.values().filter(|node| node.role == role);
        let mut names: Vec<String> = of_role.map(|node| node.name.clone()).collect();
        names.sort();
        names
    }

    fn tab_round(&mut self, screen: &str) -> BTreeSet<String> {
        let mut round = BTreeSet::new();
        for _ in 0..MOST_TAB_STOPS {
            self.press("tab");
            let tree = self.tree();
            let focus = tree.focus.clone().unwrap_or_else(|| {
                let reached: Vec<_> = round.iter().map(|id| &tree.nodes[id].name).collect();
                panic!("{screen}: Tab lands on something without a role, after {reached:?}")
            });
            if !round.insert(focus) {
                return round;
            }
        }
        panic!("{screen}: Tab never comes back to where it started");
    }

    fn check(&mut self, screen: &str, beyond_tab: &[&str]) {
        let round = self.tab_round(screen);
        let tree = self.tree();
        let dialog = tree.nodes.iter().find(|(_, node)| node.is_dialog());
        let dialog = dialog.map(|(id, _)| id.clone());
        let is_menu = |node: &Node| node.role == "Menu" || node.name == "Model";
        let in_reach = |id: &str| match &dialog {
            Some(dialog) => tree.is_inside(id, |at| at == dialog || is_menu(&tree.nodes[at])),
            None => true,
        };
        let mut skipped = Vec::new();
        for (id, node) in &tree.nodes {
            let Node { role, name, .. } = node;
            if node.is_control() || round.contains(id) {
                assert!(!name.trim().is_empty(), "{screen}: a {role} has no name");
            }
            if round.contains(id) {
                assert!(in_reach(id), "{screen}: Tab leaves the dialog for {name:?}");
            } else if node.is_control() && in_reach(id) {
                skipped.push(name.as_str());
            }
        }
        let mut beyond_tab = beyond_tab.to_vec();
        skipped.sort_unstable();
        beyond_tab.sort_unstable();
        assert_eq!(skipped, beyond_tab, "{screen}: what Tab does not reach");
    }
}

fn saved_chat(store: &ThreadStore, title: &str, updated_at: u64, kinds: Vec<ItemKind>) -> ThreadId {
    let id = ThreadId::generate();
    let harness = HarnessId::new(ReplayHarness::ID);
    let mut meta = ThreadMeta::new(id.clone(), title, harness, "/tmp/polar-reader".into());
    meta.updated_at = updated_at;
    store.save_meta(&meta).unwrap();
    for (index, kind) in kinds.into_iter().enumerate() {
        let id_of_item = format!("saved-{index}");
        let item = Item {
            id: id_of_item,
            kind,
        };
        store.append_item(&id, &item).unwrap();
    }
    id
}

fn user_message(text: &str) -> ItemKind {
    ItemKind::UserMessage {
        text: text.into(),
        attachments: Vec::new(),
        sent_from: None,
        steered: false,
        origin: None,
    }
}

const REPOS: [&str; 4] = [
    "No repo, A folder of its own",
    "workspace, The folder that holds them all",
    "jobradar",
    "Choose folder\u{2026}",
];
const MODELS: [&str; 4] = ["Fable 5.2", "Haiku 5.5", "Opus 5.5, Default", "Sonnet 5.5"];

#[test]
fn the_home_screen_and_its_menus() {
    let mut app = open(two_harnesses(), |_| {});
    app.check("home", &[]);

    let home = app.home();
    for (menu, beyond_tab) in [
        (HomeMenu::Repo, &REPOS[..]),
        (HomeMenu::Harness, &MODELS),
        (HomeMenu::Permission, &[]),
    ] {
        home.update(&mut app.cx, |home, cx| home.open(Some(menu), cx));
        app.check(&format!("home, {menu:?} menu"), beyond_tab);
    }
    home.update(&mut app.cx, |home, cx| home.open(None, cx));

    make_repository(app.data.path());
    home.update(&mut app.cx, |home, cx| {
        home.pick_repo(Some("jobradar"), cx);
    });
    app.wait_until("the repository is found", |cx| {
        home.read(cx).offers_worktree()
    });
    let file = app.data.path().join("route.csv");
    std::fs::write(&file, "1,2").unwrap();
    app.cx.update(|window, cx| {
        let input = home.read(cx).input();
        input.update(cx, |input, cx| input.attach_paths(&[file], window, cx));
    });
    app.check("home, a repository and a file", &[]);
}

#[test]
fn settings_usage_and_a_full_image() {
    let harness = WithUsage(|| Ok(vec![usage_limit("Session", 18., 201, 5)]));
    let mut app = open(vec![Arc::new(harness)], |_| {});
    app.act(|workspace, window, cx| workspace.open_settings(window, cx));
    app.check("settings", &[]);
    for (name, menu) in [
        ("Default harness", vec!["Default harness"]),
        ("Default permissions", vec!["Default permissions"]),
        ("Title model", vec!["Models", "Naming"]),
    ] {
        app.tab_to(name);
        app.press("space");
        assert_eq!(app.names("Menu"), menu);
        app.check(&format!("settings, {name} menu"), &[]);
        app.click(5., 700.);
        assert!(app.names("Menu").is_empty(), "a press beside it closes it");
    }

    app.act(|workspace, window, cx| workspace.open_usage(window, cx));
    app.check("usage", &[]);

    let picture = app.data.path().join("chart.png");
    std::fs::write(&picture, super::solid_png(40, 20, [0, 0, 255, 255])).unwrap();
    app.act(|workspace, window, cx| {
        let image = crate::ui::ShowImage {
            name: "The chart".into(),
            path: picture,
        };
        workspace.show_image(image, window, cx);
    });
    app.check("a full image", &[]);
}

#[test]
fn updates_by_the_app_and_by_hand() {
    let command = "brew upgrade --cask claude-code@latest";
    for (how, button) in [
        (How::ByTheApp, "Update Claude Code"),
        (How::ByHand(command), "Copy the command for Claude Code"),
    ] {
        let mut app = open_after(vec![Arc::new(Dated::new(how))], |_| {}, offer_new);
        app.wait_until_offered();
        assert!(app.names("Button").contains(&"Updates".to_owned()));
        app.act(|workspace, window, cx| workspace.open_updates(window, cx));
        app.check(&format!("updates, {button}"), &[]);
        app.tab_to(button);
    }
}

#[test]
fn updates_here_and_on_another_machine() {
    let pc = super::machines::Pc::with(Arc::new(Dated::new(How::ByTheApp)));
    let here = Arc::new(Dated::new(How::ByTheApp));
    let mut app = open_after(
        vec![here],
        |_| {},
        |options| {
            pc.known()(options);
            offer_new(options);
        },
    );
    let workspace = app.workspace.clone();
    app.wait_until("both are offered", |cx| {
        let updates = workspace.read(cx).updates().read(cx);
        [None, Some("pc")]
            .iter()
            .all(|machine| updates.offer_for(*machine, "claude").is_some())
    });
    app.act(|workspace, window, cx| workspace.open_updates(window, cx));
    app.check("updates, two machines", &[]);
    app.tab_to("Update Claude Code");
    app.tab_to("Update Claude Code on pc");
}

#[test]
fn a_chat_in_every_state() {
    let gallery = ReplayHarness::from_jsonl(GALLERY_SCRIPT, Duration::ZERO).unwrap();
    let mut app = open(vec![Arc::new(gallery)], |store| {
        let reply = "A **reply** with [a link](https://example.com).\n\n```rust\nfn main() {}\n```";
        saved_chat(
            store,
            "Every state",
            1,
            vec![
                user_message("What did you find?"),
                ItemKind::Reasoning {
                    text: "I should look first.".into(),
                },
                ItemKind::AssistantMessage { text: reply.into() },
                ItemKind::TurnTime { millis: 68_000 },
            ],
        );
    });
    let (thread, view) = app.open_first_chat();
    app.check("chat at rest", &[]);

    thread.update(&mut app.cx, |thread, cx| {
        thread.send("Show me every state", cx);
    });
    app.wait_until("both requests are open", |cx| {
        thread.read(cx).state().transcript().requests().len() == 2
    });
    thread.update(&mut app.cx, |thread, cx| {
        thread.submit("And then this".into(), FollowUp::Queue, cx);
    });
    view.update(&mut app.cx, |view, cx| view.open_everything(cx));
    app.check("chat with everything open", &["Your next message"]);
    assert_eq!(app.names("List"), ["Plan, 1 of 3 done"]);
    let steps = app.names("ListItem");
    assert!(
        steps.contains(&"Look at how the rows are drawn, done".to_owned())
            && steps.contains(&"Run the tests, to do".to_owned()),
        "{steps:?}"
    );
}

fn message_with(text: &str, attachments: Vec<Attachment>, origin: Option<Origin>) -> ItemKind {
    ItemKind::UserMessage {
        text: text.into(),
        attachments,
        sent_from: None,
        steered: false,
        origin,
    }
}

fn a_family(store: &ThreadStore) {
    let named = |id: &ThreadId| ChatRef::from(&store.load_meta(id).unwrap());
    let logins = saved_chat(store, "Monday logins", 1, vec![user_message("Why?")]);
    let logins = named(&logins);
    let opus = saved_chat(store, "With Opus", 2, Vec::new());
    let see = format!("See {}.", logins.markdown_link());
    let parent = saved_chat(
        store,
        "Compared",
        3,
        vec![
            message_with("Fix it", vec![Attachment::Chat(logins)], None),
            ItemKind::AssistantMessage { text: see },
            ItemKind::TurnTime { millis: 3_000 },
            message_with(
                "### It is fixed",
                Vec::new(),
                Some(Origin::Reports {
                    chats: vec![named(&opus)],
                }),
            ),
        ],
    );
    let task = Item {
        id: "task".into(),
        kind: message_with(
            "Fix it",
            Vec::new(),
            Some(Origin::Chat {
                chat: named(&parent),
            }),
        ),
    };
    store.append_item(&opus, &task).unwrap();
    let mut meta = store.load_meta(&opus).unwrap();
    meta.set_reports_to(&parent);
    meta.parent = Some(parent);
    store.save_meta(&meta).unwrap();
}

#[test]
fn a_chat_with_subagents_and_links_to_other_chats() {
    let mut app = open(
        vec![Arc::new(ReplayHarness::demo(Duration::ZERO))],
        a_family,
    );
    let (_, view) = app.open_first_chat();
    app.check("chat with a subagent", &[]);
    view.update(&mut app.cx, |view, cx| view.open_everything(cx));
    app.check("chat with a subagent, its report open", &[]);

    let title = |app: &mut Reader| {
        let (thread, _) = app.chat();
        app.cx
            .update(|_, cx| thread.read(cx).state().meta().title.clone())
    };
    app.tab_to("Open Monday logins");
    app.press("enter");
    assert_eq!(title(&mut app), "Monday logins");
    app.open_first_chat();
    app.tab_to("Monday logins");
    app.press("enter");
    assert_eq!(
        title(&mut app),
        "Monday logins",
        "a link in a reply opens it"
    );
    app.open_first_chat();
    app.tab_to("With Opus, Replay, cut off");
    app.press("space");
    assert_eq!(title(&mut app), "Compared", "a subagent opens beside it");
    assert_eq!(app.focused(), "Message");
    app.check("a subagent beside its chat", &[]);
    app.tab_to("All subagents");
    app.press("enter");
    assert_eq!(app.focused(), "Subagents");
    app.check("the list of subagents", &[]);
    app.press("tab enter");
    app.tab_to("New tab");
    app.press("enter");
    app.check("panel of a chat with subagents, nothing open", &[]);
    app.press("s tab enter");
    app.tab_to("Open in main view");
    app.press("enter");
    assert_eq!(title(&mut app), "With Opus");
    app.check("a subagent", &[]);
    for link in ["Sent from Compared", "Back to Compared"] {
        app.tab_to(link);
        app.press("enter");
        assert_eq!(title(&mut app), "Compared");
        app.tab_to("Open in main view");
        app.press("enter");
        assert_eq!(title(&mut app), "With Opus");
    }
}

#[test]
fn the_menu_that_mentions_a_chat() {
    let mut app = open(
        vec![Arc::new(ReplayHarness::demo(Duration::ZERO))],
        a_family,
    );
    app.press("@");
    assert_eq!(app.names("Menu"), ["Mention a chat"]);
    assert_eq!(
        app.names("MenuItem"),
        ["Compared", "Monday logins", "With Opus"]
    );
    assert_eq!(
        app.focused(),
        "Ask anything",
        "the message keeps the keyboard"
    );
    app.press("down tab");
    assert!(app.names("Menu").is_empty(), "Tab picks, as Return does");
    app.check("home, a chat mentioned", &[]);
}

#[test]
fn moving_through_a_long_chat() {
    let mut app = open(
        vec![Arc::new(ReplayHarness::demo(Duration::ZERO))],
        super::moving::long_chat,
    );
    app.open_first_chat();
    app.check("a long chat at its end", &["Your next message"]);
    app.tab_to("Your previous message");
    app.press("enter enter");
    app.check("a long chat, further up", &[]);
    app.tab_to("Jump to the end");
    app.press("enter");
    app.check("a long chat, back at its end", &["Your next message"]);
}

#[test]
fn the_model_menu_with_scores() {
    let mut app = open_after(two_harnesses(), |_| {}, score_models);
    let home = app.home();
    home.update(&mut app.cx, |home, cx| {
        home.open(Some(HomeMenu::Harness), cx)
    });
    app.check(
        "home, models with scores",
        &[
            "Fable 5.2, coding score 58",
            "Haiku 5.5, coding score 30",
            "Opus 5.5, Default, coding score 58",
            "Sonnet 5.5",
        ],
    );
}

#[test]
fn a_chat_moving_to_another_harness() {
    let mut app = open(takeover(), |store| {
        saved_chat(store, "Moving", 1, vec![user_message("Map the coast")]);
    });
    let (thread, view) = app.open_first_chat();
    app.cx.update(|window, cx| {
        view.update(cx, |view, cx| view.open_models(window, cx));
    });
    app.check("chat, model menu", &[]);
    app.tab_to("Claude Code");
    app.press("space");
    app.check("chat, models of another harness", &MODELS);
    app.click(5., 700.);
    app.cx.update(|_, cx| {
        thread.update(cx, |thread, cx| {
            thread.switch(&HarnessId::new("claude"), RunSettings::default(), cx);
            thread.send("Go on", cx);
        });
    });
    app.check("chat, moved", &[]);
}

#[test]
fn a_question_with_several_answers() {
    let mut app = open(vec![Arc::new(Quizmaster::default())], |_| {});
    app.start_chat("Plan it");
    app.check("question", &["Answer", "Edit message"]);
    assert_eq!(
        app.names("CheckBox"),
        ["Coast", "Fjord", "Glacier"],
        "each choice says that it can be picked with others"
    );
    app.tab_to("Coast");
    app.press("space");
    app.check("question, one picked", &["Edit message"]);
}

#[test]
fn the_sidebar_in_every_section() {
    let mut app = open(
        vec![Arc::new(ReplayHarness::demo(Duration::ZERO))],
        |store| {
            search_store(store);
            saved_chat(store, "Later", 9, vec![user_message("lantern")]);
        },
    );
    app.act(|workspace, _, cx| {
        let later = workspace
            .threads()
            .iter()
            .find(|meta| meta.title == "Later");
        let id = later.unwrap().id.clone();
        workspace.set_snoozed(&id, Some(Snooze::UntilWoken), cx);
    });
    app.check("sidebar", &[]);
    app.press("cmd-k");
    app.press("l a n t e r n");
    let workspace = app.workspace.clone();
    app.cx.executor().advance_clock(Duration::from_secs(1));
    app.wait_until("the messages are read", |cx| {
        !workspace.read(cx).is_reading_messages()
    });
    app.check("sidebar, searching", &[]);
}

#[test]
fn the_panel_and_what_it_shows() {
    let mut app = open(vec![Arc::new(Tester::default())], |_| {});
    let (thread, _) = app.start_chat("Fix the log");
    app.wait_until("the turn is over", |cx| {
        !thread.read(cx).state().transcript().is_turn_active()
    });
    app.check("chat with work in the background", &[]);
    app.press("cmd-j");
    app.check("panel, nothing open", &[]);
    let panel = app
        .workspace
        .read_with(&app.cx, |workspace, _| workspace.active_panel().unwrap().0);

    let report = app.data.path().join("report.md");
    std::fs::write(&report, REPORT).unwrap();
    let link = FileLink::new(&report, app.data.path());
    app.cx.update(|window, cx| {
        panel.update(cx, |panel, cx| panel.open_file(link, window, cx));
    });
    app.wait_until("the file is read", |cx| {
        let file = panel.read(cx).file().unwrap();
        file.read(cx).document().is_some()
    });
    let file = panel.read_with(&app.cx, |panel, _| panel.file().unwrap());
    app.wait_until("its headings are found", |cx| {
        let document = file.read(cx).document().unwrap();
        !document.read(cx).headings().is_empty()
    });
    app.check("panel, a file", &[]);
    for menu in [FileMenu::Outline, FileMenu::More] {
        file.update(&mut app.cx, |file, cx| file.open_menu(Some(menu), cx));
        app.check(&format!("panel, a file, {menu:?} menu"), &[]);
    }
    file.update(&mut app.cx, |file, cx| file.open_menu(None, cx));

    panel.update(&mut app.cx, |panel, cx| panel.open_background(None, cx));
    app.check("panel, work in the background", &[]);

    app.cx.update(|window, cx| {
        panel.update(cx, |panel, cx| panel.open_browser(window, cx));
    });
    app.check("panel, a browser", &["Back", "Forward", "Reload"]);

    app.cx.update(|window, cx| {
        panel.update(cx, |panel, cx| panel.open_terminal(window, cx));
    });
    assert_eq!(app.names("Terminal"), ["Terminal"]);
    assert_eq!(app.focused(), "Terminal");
}

#[test]
fn the_parts_of_the_panel_that_show_the_chats_folder() {
    let mut app = open(vec![Arc::new(Tester::default())], |_| {});
    let (thread, _) = app.start_chat("Fix the log");
    app.wait_until("the turn is over", |cx| {
        !thread.read(cx).state().transcript().is_turn_active()
    });
    let folder = thread.read_with(&app.cx, |thread, _| {
        thread.state().meta().working_dir.clone()
    });
    super::git(&folder, &["init", "-q", "-b", "main"]);
    super::git(&folder, &["commit", "-q", "--allow-empty", "-m", "First"]);
    std::fs::create_dir_all(folder.join("docs")).unwrap();
    std::fs::write(folder.join("docs/plan.md"), REPORT).unwrap();
    std::fs::write(folder.join("main.rs"), "fn main() {}\n").unwrap();
    let show = |app: &mut Reader, kind: Kind| {
        app.act(|workspace, window, cx| workspace.show_in_panel(kind, window, cx));
        app.workspace
            .read_with(&app.cx, |workspace, _| workspace.active_panel().unwrap().0)
    };

    let panel = show(&mut app, Kind::Changes);
    app.wait_until("git has answered", |cx| {
        !panel.read(cx).changes().unwrap().read(cx).told().is_empty()
    });
    app.check("panel, changes", &[]);
    app.tab_to("main.rs");
    app.press("enter");
    app.check("panel, changes with one closed", &[]);

    show(&mut app, Kind::Files);
    app.wait_until("the folder is read", |cx| {
        !panel.read(cx).files().unwrap().read(cx).told().is_empty()
    });
    app.check("panel, files", &[]);
    app.tab_to("docs");
    app.press("enter");
    app.check("panel, files with a folder open", &[]);

    app.tab_to("New tab");
    app.press("enter");
    assert_eq!(app.names("Menu"), ["New tab"]);
    app.check("panel, the menu of new tabs", &[]);
    app.tab_to("New tab");
    app.press("enter");
    app.check("panel, the menu is closed", &[]);

    show(&mut app, Kind::SideChat);
    app.check("panel, a side chat", &[]);
    app.tab_to("Fill the window");
    app.press("enter");
    app.check("panel, in place of the chat", &[]);
    app.tab_to("Show session");
    app.press("enter");
    app.check("panel, beside the chat again", &[]);
}

#[test]
fn the_quran_and_its_keys() {
    let mut app = open(two_harnesses(), |_| {});
    app.act(|workspace, window, cx| workspace.toggle_quran(window, cx));
    let reader = app
        .workspace
        .read_with(&app.cx, |workspace, _| workspace.open_quran().unwrap());
    app.wait_until("the Quran is open", |cx| reader.read(cx).is_open());
    for reading in [Reading::Both, Reading::Arabic, Reading::English] {
        reader.update(&mut app.cx, |reader, cx| reader.choose_reading(reading, cx));
        app.check(&format!("Quran, {}", reading.key()), &[]);
    }
    reader.update(&mut app.cx, |reader, cx| reader.toggle_tajweed_key(cx));
    app.check("Quran, colors explained", &[]);
    reader.update(&mut app.cx, |reader, cx| reader.toggle_tajweed_key(cx));
    app.act(|workspace, window, cx| workspace.toggle_quran_size(window, cx));
    app.check("Quran, enlarged", &[]);
    app.act(|workspace, window, cx| workspace.toggle_quran_size(window, cx));

    const SECRET: &str = "never-to-be-read-aloud";
    app.cx.update(|window, cx| {
        reader.update(cx, |reader, cx| reader.add_keys(window, cx));
    });
    app.quran.shelf().problem = Some(Problem::Offline);
    let form = reader.read_with(&app.cx, |reader, _| reader.keys_form().unwrap());
    app.cx.update(|window, cx| {
        form.update(cx, |form, cx| form.fill("reader", SECRET, window, cx));
    });
    app.check("Quran, keys", &[]);
    let drawn = app.tree().json;
    assert!(drawn.contains("Client ID"), "the form is on screen");
    assert!(!drawn.contains(SECRET), "the secret is never read out");
}

fn asks_to_delete(app: &mut Reader) {
    app.act(|workspace, window, cx| {
        let id = workspace.threads()[0].id.clone();
        workspace.ask_to_delete(id, window, cx);
    });
}

fn chats(app: &mut Reader) -> usize {
    app.workspace
        .read_with(&app.cx, |workspace, _| workspace.threads().len())
}

#[test]
fn return_deletes_a_chat_only_when_no_other_button_has_the_keyboard() {
    let mut app = open(
        vec![Arc::new(ReplayHarness::demo(Duration::ZERO))],
        |store| {
            saved_chat(store, "First", 1, Vec::new());
            saved_chat(store, "Second", 2, Vec::new());
        },
    );
    asks_to_delete(&mut app);
    app.check("delete question", &[]);

    app.press("escape");
    asks_to_delete(&mut app);
    app.tab_to("Cancel");
    app.press("enter");
    assert_eq!(chats(&mut app), 2, "Return on Cancel cancels");
    assert!(app.names("AlertDialog").is_empty());

    asks_to_delete(&mut app);
    app.tab_to("Delete");
    app.press("enter");
    assert_eq!(chats(&mut app), 1, "Return on Delete deletes one");

    asks_to_delete(&mut app);
    app.press("enter");
    assert_eq!(chats(&mut app), 0, "Return deletes before Tab is pressed");
}

#[test]
fn a_chat_is_renamed_with_the_keyboard_alone() {
    let mut app = open(
        vec![Arc::new(ReplayHarness::demo(Duration::ZERO))],
        |store| {
            saved_chat(store, "First", 1, Vec::new());
        },
    );
    app.act(|workspace, window, cx| {
        let id = workspace.threads()[0].id.clone();
        workspace.ask_to_rename(id, window, cx);
    });
    app.check("rename a chat", &[]);
    assert_eq!(app.names("Dialog"), ["Rename this chat"]);
    app.tab_to("Name");
    app.press("O n e");
    app.tab_to("Rename");
    app.press("enter");
    assert!(app.names("Dialog").is_empty());
    let title = app
        .workspace
        .read_with(&app.cx, |workspace, _| workspace.threads()[0].title.clone());
    assert_eq!(title, "One");
}

#[test]
fn a_chat_is_completed_with_the_keyboard_alone() {
    let mut app = open(
        vec![Arc::new(ReplayHarness::demo(Duration::ZERO))],
        |store| {
            saved_chat(store, "First", 1, Vec::new());
            saved_chat(store, "Second", 2, Vec::new());
        },
    );
    let completed = |app: &mut Reader| -> Vec<String> {
        app.workspace.read_with(&app.cx, |workspace, _| {
            let done = workspace
                .threads()
                .iter()
                .filter(|meta| meta.is_completed());
            done.map(|meta| meta.title.clone()).collect()
        })
    };
    assert!(!app.names("Button").contains(&"Complete".to_owned()));

    app.tab_to("Second");
    app.press("tab");
    assert_eq!(
        app.focused(),
        "Snooze",
        "a row offers its actions once reached"
    );
    app.press("tab");
    assert_eq!(app.focused(), "Complete");
    app.press("space");
    assert_eq!(completed(&mut app), ["Second"]);
    assert!(
        !app.focused().is_empty(),
        "something still has the keyboard"
    );

    app.tab_to("First");
    app.press("enter");
    app.chat();
    assert_eq!(app.focused(), "Message");
}

#[test]
fn the_title_of_a_chat_opens_the_menu_of_its_row_with_the_keyboard_alone() {
    let mut app = open(
        vec![Arc::new(ReplayHarness::demo(Duration::ZERO))],
        |store| {
            saved_chat(store, "First", 1, vec![user_message("Hello")]);
        },
    );
    app.open_first_chat();
    app.tab_to("More");
    app.press("space");
    let offers = app
        .workspace
        .read_with(&app.cx, |workspace, _| workspace.row_menu_offers());
    assert_eq!(
        offers.unwrap(),
        [
            "Complete",
            "Snooze\u{2026}",
            "Mark as unread",
            "Rename\u{2026}",
            "Copy link",
            "Delete"
        ]
    );
    app.tab_to("Rename\u{2026}");
    app.press("enter");
    assert_eq!(app.names("Dialog"), ["Rename this chat"]);
}

#[test]
fn the_keyboard_goes_back_to_the_message_when_its_control_is_gone() {
    let mut app = open(two_harnesses(), |_| {});
    let file = app.data.path().join("route.csv");
    std::fs::write(&file, "1,2").unwrap();
    let home = app.home();
    app.cx.update(|window, cx| {
        let input = home.read(cx).input();
        input.update(cx, |input, cx| input.attach_paths(&[file], window, cx));
    });
    app.tab_to("Remove route.csv");
    app.press("enter");
    let attached = |cx: &App| home.read(cx).input().read(cx).attached().len();
    assert_eq!(app.cx.update(|_, cx| attached(cx)), 0);
    assert_eq!(app.focused(), "Ask anything");
}

#[test]
fn a_press_with_the_mouse_leaves_the_keyboard_in_the_message() {
    const SIDEBAR_TOGGLE: (f32, f32) = (100., 24.);
    const CHAT: (f32, f32) = (80., 175.);
    let mut app = open(two_harnesses(), |store| {
        saved_chat(store, "First", 1, Vec::new());
    });
    assert_eq!(app.focused(), "Ask anything");
    let press = |button| MouseDownEvent {
        button,
        position: point(px(CHAT.0), px(CHAT.1)),
        click_count: 1,
        ..Default::default()
    };
    app.cx.simulate_event(press(MouseButton::Right));
    let offers = app
        .workspace
        .read_with(&app.cx, |workspace, _| workspace.row_menu_offers());
    assert!(offers.is_some(), "a right click opens the chat's menu");
    assert_eq!(app.focused(), "Ask anything");
    app.click(CHAT.0, 900.);
    assert_eq!(app.focused(), "Ask anything");

    app.click(SIDEBAR_TOGGLE.0, SIDEBAR_TOGGLE.1);
    assert!(!app.names("Button").contains(&"New chat".to_owned()));
    assert_eq!(app.focused(), "Ask anything");
}

#[test]
fn the_reasoning_level_is_changed_with_the_arrow_keys() {
    let mut app = open(two_harnesses(), |_| {});
    let home = app.home();
    home.update(&mut app.cx, |home, cx| {
        home.open(Some(HomeMenu::Harness), cx);
    });
    let level = |app: &mut Reader| {
        let tree = app.tree();
        let slider = tree.nodes.values().find(|node| node.role == "Slider");
        slider.unwrap().value.clone().unwrap()
    };
    app.tab_to("Reasoning");
    assert_eq!(level(&mut app), "High");
    app.press("left");
    assert_eq!(level(&mut app), "Medium");
    app.press("right right");
    assert_eq!(level(&mut app), "Extra high");
    assert_eq!(app.focused(), "Reasoning");
}

#[test]
fn a_button_that_changes_its_name_keeps_the_keyboard() {
    let mut app = open(vec![Arc::new(Quizmaster::default())], |_| {});
    app.tab_to("Hide sidebar");
    app.press("space");
    assert_eq!(app.focused(), "Show sidebar");
    app.press("space");
    assert_eq!(app.focused(), "Hide sidebar");

    app.start_chat("Plan it");
    app.tab_to("Show panel");
    app.press("enter");
    assert!(app.names("Button").contains(&"Hide panel".to_owned()));
}

const PC_MACHINES: [&str; 3] = ["Any machine", "This Mac", "pc"];

#[test]
fn another_machine_and_a_chat_on_it() {
    let crew = super::chats::Crew::default();
    let pc = super::machines::Pc::new(&crew);
    let mut app = open_after(two_harnesses(), |_| {}, pc.known());
    let home = app.home();
    app.wait_until("the machine is connected", |cx| {
        home.read(cx).is_waiting_for("pc") == Some(false)
    });
    home.update(&mut app.cx, |home, cx| home.select_machine(Some("pc"), cx));
    app.check("home, on another machine", &[]);
    home.update(&mut app.cx, |home, cx| {
        home.open(Some(HomeMenu::Machine), cx);
    });
    assert_eq!(app.names("Menu"), ["Machine"]);
    for name in PC_MACHINES {
        assert!(
            app.names("MenuItemRadio").iter().any(|row| row == name),
            "{name} is in the menu"
        );
    }
    app.check("home, Machine menu", &[]);
    home.update(&mut app.cx, |home, cx| home.select_any_machine(cx));
    app.check("home, for any machine", &[]);
    home.update(&mut app.cx, |home, cx| home.select_machine(Some("pc"), cx));

    app.cx.update(|window, cx| {
        home.update(cx, |home, cx| home.type_and_submit("Hi", window, cx));
    });
    let workspace = app.workspace.clone();
    app.wait_until("the chat is started", |cx| {
        workspace.read(cx).active_thread().is_some()
    });
    let (thread, _) = app.chat();
    app.wait_until("the chat is read", |cx| !thread.read(cx).is_unread());
    app.check("a chat on another machine", &["Edit message"]);

    app.act(|workspace, window, cx| workspace.open_settings(window, cx));
    app.check("settings, a machine", &[]);
    app.act(|workspace, window, cx| workspace.close_dialog(window, cx));
    pc.unplug();
    app.wait_until("the machine is gone", |cx| thread.read(cx).is_offline());
    app.check("a chat on a machine that is gone", &["Edit message"]);
    app.act(|workspace, window, cx| workspace.open_settings(window, cx));
    app.check("settings, a machine that is gone", &[]);
}

#[test]
fn a_new_machine_step_by_step() {
    let crew = super::chats::Crew::default();
    let pc = super::machines::Pc::new(&crew);
    let set_up = super::machines::Unboxed::with_build(Some("another"));
    let mut app = open_after(
        two_harnesses(),
        |_| {},
        |options| {
            pc.known()(options);
            options.machines.clear();
            options.set_up = set_up;
        },
    );
    app.act(|workspace, window, cx| workspace.open_settings(window, cx));
    app.tab_to("Add a machine\u{2026}");
    app.press("space");
    let workspace = app.workspace.clone();
    let view = workspace
        .update(&mut app.cx, |workspace, _| workspace.adding_machine())
        .expect("the dialog is open");
    app.wait_until("the machines ssh knows are listed", |cx| {
        !view.read(cx).offered_hosts().is_empty()
    });
    app.check("add a machine", &[]);
    app.tab_to("attic");
    app.press("space");
    app.wait_until("its key is shown", |cx| view.read(cx).asks_about_key());
    app.check("add a machine, its key", &[]);
    app.tab_to("Trust and connect");
    app.press("space");
    app.wait_until("it asks first", |cx| view.read(cx).offers_update());
    app.check("add a machine, another version", &[]);
    app.tab_to("Update it");
    app.press("space");
    app.wait_until("the folders are listed", |cx| {
        view.read(cx).folder().is_some()
    });
    app.check("add a machine, its folders", &[]);
}

#[test]
fn what_goes_along_to_another_machine() {
    let crew = super::chats::Crew::default();
    let pc = super::machines::Pc::new(&crew);
    let mut app = open_after(two_harnesses(), |_| {}, pc.known());
    let repo = super::make_repository(app.data.path());
    std::fs::write(repo.join("notes.txt"), "not committed").unwrap();
    let home = app.home();
    app.wait_until("the machine is connected", |cx| {
        home.read(cx).is_waiting_for("pc") == Some(false)
    });
    home.update(&mut app.cx, |home, cx| {
        home.pick_repo(Some("jobradar"), cx);
        home.select_machine(Some("pc"), cx);
    });
    app.wait_until("it will be copied", |cx| {
        home.read(cx).place_shown() == "Will be copied to pc"
    });
    app.check("home, a repo to copy", &[]);
    app.cx.update(|window, cx| {
        home.update(cx, |home, cx| home.type_and_submit("Hi", window, cx));
    });
    let workspace = app.workspace.clone();
    app.wait_until("it asks what to send", |cx| {
        workspace.read(cx).is_asking_what_to_send()
    });
    app.check("a question, what to send", &[]);
}
