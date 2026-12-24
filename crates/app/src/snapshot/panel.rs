use polar_core::Beside;
use serde_json::json;

use super::chats::{Crew, chat_beside, open_crew, tabs, toolbox_of, typed_in};
use super::*;
use crate::changes_view::{ChangesView, LOOK_AGAIN};
use crate::files_view::FilesView;
use crate::panel::{Kind, Panel};

const SIZE: (f32, f32) = (1280., 800.);

const HOW_TO_RUN: &str = "Both parts are in place. To see it, run:\n\n```sh\n# From the \
                          repository\necho it runs\n```\n\nIt then prints one line:\n\n```text\nit \
                          runs\n```";

fn show(app: &mut Harnessed, kind: Kind) {
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.show_in_panel(kind, window, cx)
        })
        .unwrap();
    app.cx.run_until_parked();
}

fn panel(app: &mut Harnessed) -> Entity<Panel> {
    let (panel, open) = panel_of(app);
    assert!(open, "the panel is open");
    panel
}

fn changes_of(app: &mut Harnessed) -> Entity<ChangesView> {
    let panel = panel(app);
    app.cx.update(|cx| panel.read(cx).changes()).unwrap()
}

fn files_of(app: &mut Harnessed) -> Entity<FilesView> {
    let panel = panel(app);
    app.cx.update(|cx| panel.read(cx).files()).unwrap()
}

fn folder_of(app: &mut Harnessed) -> PathBuf {
    let (thread, _) = app.active().unwrap();
    app.cx
        .update(|cx| thread.read(cx).state().meta().working_dir.clone())
}

fn draw(app: &mut Harnessed) {
    app.cx.capture_screenshot(app.window.into()).unwrap();
    app.cx.run_until_parked();
}

fn look_again(app: &mut Harnessed) {
    draw(app);
    app.cx.advance_clock(LOOK_AGAIN);
    app.cx.run_until_parked();
}

fn open_in_repository() -> (Harnessed, Crew, PathBuf) {
    let (mut app, _, crew) = open_crew(SIZE);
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
    app.start_chat("Greet the user by name");
    (app, crew, repo)
}

#[test]
fn the_plus_opens_a_menu_beside_the_tabs() {
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |_| {});
    with_app_keys(&mut app);
    app.start_chat("Show me the demo");
    app.press("cmd-j");
    app.save_snapshot("panel-empty.png", SIZE);
    app.press("cmd-shift-f");
    assert_eq!(tabs(&mut app), ["Files"]);
    draw(&mut app);
    let plus = (912., 24.);
    app.click(plus.0, plus.1);
    let panel = panel(&mut app);
    app.cx
        .update(|cx| assert!(panel.read(cx).is_adding(), "the menu is open"));
    assert_eq!(tabs(&mut app), ["Files"], "the tab stays in front");
    app.save_snapshot("panel-new-tab.png", SIZE);
    app.click(plus.0, plus.1);
    app.cx
        .update(|cx| assert!(!panel.read(cx).is_adding(), "a second press closes it"));
    draw(&mut app);
    app.click(plus.0, plus.1);
    draw(&mut app);
    app.click(960., 62.);
    assert_eq!(tabs(&mut app), ["Files", "Changes"]);
}

#[test]
fn shortcuts_open_each_part_of_the_panel_once() {
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |_| {});
    with_app_keys(&mut app);
    app.press("cmd-shift-f");
    assert!(app.active().is_none(), "there is no panel without a chat");
    app.start_chat("Show me the demo");
    for keys in ["cmd-shift-g", "cmd-shift-f", "cmd-shift-t", "cmd-shift-g"] {
        app.press(keys);
    }
    app.press("cmd-shift-t");
    assert_eq!(tabs(&mut app).len(), 3);
    assert_eq!(tabs(&mut app)[..2], ["Changes", "Files"]);
}

#[test]
fn changes_follow_the_files_of_the_chat() {
    let (mut app, _, repo) = open_in_repository();
    show(&mut app, Kind::Changes);
    let changes = changes_of(&mut app);
    app.wait_until("git has answered", |cx| changes.read(cx).has_looked());
    assert_eq!(app.cx.update(|cx| changes.read(cx).told()), [""; 0]);
    app.save_snapshot("changes-none.png", SIZE);

    std::fs::write(
        repo.join("main.rs"),
        "fn main() {\n    println!(\"hello, {}\", name());\n}\n",
    )
    .unwrap();
    std::fs::write(
        repo.join("name.rs"),
        "pub fn name() -> String {\n    \"Ada\".into()\n}\n",
    )
    .unwrap();
    std::fs::write(repo.join("logo.png"), PICTURE).unwrap();
    look_again(&mut app);
    let told = |cx: &mut App| changes.read(cx).told();
    app.wait_until("the new files are seen", |cx| {
        told(cx).iter().any(|row| row == "name.rs")
    });
    app.save_snapshot("changes.png", SIZE);
    let rows = app.cx.update(told);
    assert!(rows.contains(&"logo.png".into()));
    assert!(rows.contains(&"It is not text.".into()));
    assert!(rows.contains(&"pub fn name() -> String {".into()));

    app.cx
        .update(|cx| crate::ui::apply_theme(crate::theme::Scheme::Light, cx));
    draw(&mut app);
    app.save_snapshot("changes-light.png", SIZE);
}

#[test]
fn a_worktree_shows_what_was_committed_in_it_too() {
    let (mut app, _, crew) = open_crew(SIZE);
    let repo = make_repository(app._data.path());
    let lines = |changed: bool| -> String {
        (1..=30)
            .map(|line| match line == 20 && changed {
                true => {
                    "    let greeting = \"a line that is long enough to need a second row here\";\n"
                        .into()
                }
                false => format!("    step_{line}();\n"),
            })
            .collect()
    };
    std::fs::write(repo.join("steps.rs"), lines(false)).unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "Steps"]);
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.new_chat(window, cx)
        })
        .unwrap();
    let home = app.home();
    app.cx
        .update(|cx| home.update(cx, |home, cx| home.pick_repo(Some("jobradar"), cx)));
    pick_new_worktree(&mut app);
    app.start_chat("Greet the user by name");
    app.wait_until("it has started", |_| crew.0.lock().unwrap().len() == 2);
    let folder = folder_of(&mut app);
    assert_ne!(folder, repo);
    std::fs::write(folder.join("steps.rs"), lines(true)).unwrap();
    git(&folder, &["commit", "-q", "-a", "-m", "Greet"]);
    std::fs::write(folder.join("notes.md"), "Later\n").unwrap();

    show(&mut app, Kind::Changes);
    let changes = changes_of(&mut app);
    let told = |cx: &mut App| changes.read(cx).told();
    app.wait_until("git has answered", |cx| !told(cx).is_empty());
    let rows = app.cx.update(told);
    assert!(rows.contains(&"steps.rs".into()), "{rows:?}");
    assert!(rows.contains(&"notes.md".into()), "{rows:?}");
    app.save_snapshot("changes-worktree.png", SIZE);

    app.click(1222., 68.);
    app.wait_until("only what is not committed is left", |cx| {
        told(cx) == ["notes.md", "Later"]
    });
}

#[test]
fn changes_say_why_there_are_none_to_show() {
    let (mut app, _, _) = open_crew(SIZE);
    show(&mut app, Kind::Changes);
    let changes = changes_of(&mut app);
    app.wait_until("git has answered", |cx| changes.read(cx).has_looked());
    let why = app.cx.update(|cx| changes.read(cx).instead()).unwrap();
    assert!(why.contains("not in a git repository"), "{why}");
    app.save_snapshot("changes-no-repository.png", SIZE);
}

#[test]
fn files_open_from_the_folder_of_the_chat() {
    let (mut app, _, _) = open_crew(SIZE);
    let folder = folder_of(&mut app);
    std::fs::create_dir_all(folder.join("docs/notes")).unwrap();
    std::fs::write(folder.join("docs/plan.md"), "# The plan\n\nWalk.").unwrap();
    std::fs::write(folder.join("README.md"), "# Read me").unwrap();
    show(&mut app, Kind::Files);
    let files = files_of(&mut app);
    let told = |cx: &mut App| files.read(cx).told();
    app.wait_until("the folder is read", |cx| !told(cx).is_empty());
    assert_eq!(app.cx.update(told), ["docs/", "jobradar/", "README.md"]);
    app.save_snapshot("files-closed.png", SIZE);
    app.click(900., 106.);
    app.wait_until("the folder opens", |cx| told(cx).len() > 3);
    assert_eq!(
        app.cx.update(told),
        ["docs/", "  notes/", "  plan.md", "jobradar/", "README.md"]
    );
    app.save_snapshot("files.png", SIZE);
    std::fs::remove_file(folder.join("README.md")).unwrap();
    look_again(&mut app);
    app.wait_until("the deleted file is gone", |cx| told(cx).len() == 4);
    draw(&mut app);
    app.click(900., 162.);
    document_of(&mut app);
    assert_eq!(tabs(&mut app), ["Files", "plan.md"]);
}

#[test]
fn the_panel_fills_the_window_and_gives_it_back() {
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, |_| {});
    with_app_keys(&mut app);
    let (_, view) = app.start_chat("Show me the demo");
    open_terminal(&mut app);
    app.save_snapshot("panel-beside.png", SIZE);
    app.click(1218., 20.);
    let window = app.window;
    let fills = |app: &mut Harnessed| {
        app.cx
            .update(|cx| window.read(cx).panel_is_in_place_of_the_chat())
    };
    assert!(fills(&mut app));
    app.save_snapshot("panel-full.png", SIZE);
    app.press("o k");
    assert_eq!(typed_in(&mut app, &view), "", "the terminal has the keys");
    app.press("cmd-s");
    app.save_snapshot("panel-full-no-sidebar.png", SIZE);
    app.click(1180., 20.);
    assert!(!fills(&mut app), "Show session brings the chat back");
    app.press("h i");
    assert_eq!(typed_in(&mut app, &view), "hi");
    let (_, open) = panel_of(&mut app);
    assert!(open, "the panel is beside the chat again");
}

#[test]
fn a_side_chat_knows_its_chat_and_is_kept_once_it_is_written_to() {
    let (mut app, _, crew) = open_crew(SIZE);
    crew.reply(0, "Opus did better.");
    app.cx.run_until_parked();
    let (main, page) = app.active().unwrap();
    app.press("cmd-;");
    let side = chat_beside(&mut app).unwrap();
    assert_eq!(tabs(&mut app), ["Side chat"]);
    app.save_snapshot("side-chat-empty.png", SIZE);
    let count = |app: &mut Harnessed| {
        let window = app.window;
        app.cx.update(|cx| window.read(cx).threads().len())
    };
    assert_eq!(count(&mut app), 1, "an empty one is not kept");
    app.press("cmd-;");
    assert_eq!(chat_beside(&mut app), Some(side.clone()));
    assert_eq!(tabs(&mut app).len(), 1, "an empty one is used again");

    app.press("w h y ? enter");
    app.wait_until("it has started", |_| crew.0.lock().unwrap().len() == 2);
    let sent = crew.sent_to(1);
    assert_eq!(sent[0].text, "why?");
    let history = sent[0].history.as_deref().unwrap_or_default();
    assert!(history.contains("Opus did better."), "{history}");
    assert_eq!(crew.sent_to(0).len(), 1, "its chat hears nothing of it");
    assert_eq!(typed_in(&mut app, &page), "");
    crew.reply(1, "Because it wrote tests first.");
    app.cx.run_until_parked();
    assert_eq!(count(&mut app), 2);
    app.save_snapshot("side-chat.png", SIZE);
    let main_id = app.cx.update(|cx| main.read(cx).state().meta().id.clone());
    let kept = app.store.list().unwrap();
    let kept = kept.iter().find(|meta| meta.id != main_id).unwrap();
    assert!(matches!(&kept.beside, Some(Beside { chat, .. }) if *chat == main_id));
    assert_eq!(kept.parent, None, "it is not a subagent");
}

#[test]
fn a_command_from_a_reply_runs_in_a_terminal_that_the_agent_can_read() {
    let (mut app, toolbox, crew) = open_crew(SIZE);
    let refused = toolbox.call(&mut app, "terminal_read", json!({}));
    assert!(refused.is_error);
    assert!(text_of(&refused).contains("has not run a command"));

    crew.reply(0, HOW_TO_RUN);
    app.cx.run_until_parked();
    app.save_snapshot("reply-with-command.png", SIZE);
    let run = |app: &mut Harnessed, command: &str| {
        let action = crate::ui::RunCommand {
            command: command.into(),
            chat: toolbox.chat.clone(),
        };
        app.window
            .update(&mut app.cx, |_, window, cx| {
                window.dispatch_action(Box::new(action), cx)
            })
            .unwrap();
        app.cx.run_until_parked();
        app.cx.advance_clock(Duration::from_secs(2));
        app.cx.run_until_parked();
    };
    show(&mut app, Kind::Terminal);
    run(&mut app, "echo it runs");
    assert_eq!(
        tabs(&mut app).len(),
        2,
        "the user's own terminal is left alone"
    );
    let shown = panel(&mut app);
    let terminal = app.cx.update(|cx| shown.read(cx).terminal()).unwrap();
    app.wait_until("the shell has the command", |cx| {
        terminal.read(cx).text().contains("echo it runs")
    });
    let read = toolbox.call(&mut app, "terminal_read", json!({}));
    assert!(!read.is_error);
    assert!(text_of(&read).contains("echo it runs"));
    app.save_snapshot("command-running.png", SIZE);

    run(&mut app, "echo again");
    assert_eq!(tabs(&mut app).len(), 2, "a free terminal is used again");
    app.wait_until("the shell has the second one", |cx| {
        terminal.read(cx).text().contains("echo again")
    });
}

#[test]
fn a_chat_reads_no_terminal_of_another_chat() {
    let (mut app, toolbox, crew) = open_crew(SIZE);
    crew.reply(0, "Done.");
    let action = crate::ui::RunCommand {
        command: "echo secret".into(),
        chat: toolbox.chat.clone(),
    };
    app.window
        .update(&mut app.cx, |_, window, cx| {
            window.dispatch_action(Box::new(action), cx)
        })
        .unwrap();
    app.cx.run_until_parked();
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.new_chat(window, cx)
        })
        .unwrap();
    let (thread, _) = app.start_chat("Something else");
    let other = app
        .cx
        .update(|cx| thread.read(cx).state().meta().id.clone());
    let other = toolbox_of(&mut app, tempfile::tempdir().unwrap(), other);
    assert!(other.call(&mut app, "terminal_read", json!({})).is_error);
}
