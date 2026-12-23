use super::*;
use crate::home_view::KEEP_AFTER;

const SIZE: (f32, f32) = (1100., 720.);

fn new_chat(app: &mut Harnessed) {
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            workspace.new_chat(window, cx)
        })
        .unwrap();
    app.cx.run_until_parked();
}

fn listed(app: &mut Harnessed) -> Vec<String> {
    let window = app.window;
    app.cx.update(|cx| window.read(cx).draft_titles(cx))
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

fn on_disk(app: &Harnessed) -> Vec<String> {
    let drafts = Drafts::open(app._data.path()).unwrap();
    drafts.iter().map(|unsent| unsent.title()).collect()
}

fn open_with_models() -> (Harnessed, Entity<MessageInput>) {
    let mut app = open_workspace_with(takeover(), SIZE, |_| {});
    let home = app.home();
    app.wait_until("the models are listed", |cx| {
        home.read(cx).model_id().is_some()
    });
    let input = app.cx.update(|cx| home.read(cx).input());
    (app, input)
}

fn row_at(row: usize) -> f32 {
    172. + 29.5 * row as f32
}

#[test]
fn an_unsent_message_waits_in_the_sidebar_with_its_files_and_choices() {
    let (mut app, input) = open_with_models();
    let home = app.home();
    let file = app.write_file("build.log", b"it failed");
    let picture = app.write_file("chart.png", &solid_png(40, 20, [0, 0, 255, 255]));

    app.press("f i x space i t");
    app.window
        .update(&mut app.cx, |_, window, cx| {
            input.update(cx, |input, cx| {
                input.attach_paths(&[file, picture], window, cx)
            });
            home.update(cx, |home, cx| {
                home.choose(
                    &HarnessId::new("claude"),
                    Some("fable"),
                    Some(Effort::Max),
                    cx,
                );
                home.switch_on("fast", cx);
                home.pick_repo(Some("jobradar"), cx);
            });
        })
        .unwrap();
    assert!(listed(&mut app).is_empty(), "not while it is being written");
    app.cx.advance_clock(KEEP_AFTER);
    app.cx.run_until_parked();
    assert_eq!(on_disk(&app), ["fix it"], "a crash would not lose it");

    new_chat(&mut app);
    assert_eq!(listed(&mut app), ["fix it"]);
    assert_eq!(typed(&mut app, &input), "");
    assert!(app.attached(&input).is_empty());
    app.press("s e c o n d");
    new_chat(&mut app);
    assert_eq!(listed(&mut app), ["second", "fix it"], "newest first");
    app.save_snapshot("drafts.png", SIZE);

    app.cx.update(|cx| {
        home.update(cx, |home, cx| {
            home.choose(&HarnessId::new(ReplayHarness::ID), None, None, cx);
            home.pick_repo(None, cx);
        });
    });
    app.click(100., row_at(1));
    assert_eq!(typed(&mut app, &input), "fix it");
    assert_eq!(app.attached(&input), ["build.log", "chart.png"]);
    app.cx.update(|cx| {
        let home = home.read(cx);
        assert_eq!(home.model_id().as_deref(), Some("fable"));
        assert_eq!(home.effort(), Some(Effort::Max));
        assert_eq!(home.repo(), Some("jobradar"));
    });
    app.save_snapshot("draft-open.png", SIZE);

    app.press("enter");
    let (thread, _) = app.active().expect("it was sent");
    app.cx.update(|cx| {
        let meta = thread.read(cx).runtime().meta();
        assert_eq!(meta.toggles, ["fast"]);
    });
    assert_eq!(listed(&mut app), ["second"]);
    assert_eq!(on_disk(&app), ["second"]);
}

#[test]
fn a_draft_is_put_away_by_opening_a_chat_and_follows_what_is_written() {
    let (mut app, input) = open_with_models();
    let home = app.home();
    app.cx.update(|cx| {
        home.update(cx, |home, cx| {
            home.choose(&HarnessId::new(ReplayHarness::ID), None, None, cx)
        });
    });
    let (thread, _) = app.start_chat("Show me the demo");
    let chat = app
        .cx
        .update(|cx| thread.read(cx).runtime().meta().id.clone());
    let select = |app: &mut Harnessed| {
        app.window
            .update(&mut app.cx, |workspace, window, cx| {
                workspace.select(chat.clone(), window, cx)
            })
            .unwrap();
        app.cx.run_until_parked();
    };

    new_chat(&mut app);
    select(&mut app);
    assert!(listed(&mut app).is_empty(), "nothing was written");
    new_chat(&mut app);
    app.press("h a l f");
    select(&mut app);
    assert_eq!(listed(&mut app), ["half"]);

    open_draft(&mut app, "half");
    assert!(app.active().is_none());
    app.press("cmd-down space d o n e");
    app.cx.advance_clock(KEEP_AFTER);
    app.cx.run_until_parked();
    assert_eq!(listed(&mut app), ["half done"]);

    app.press("cmd-a backspace");
    select(&mut app);
    assert!(listed(&mut app).is_empty(), "an emptied draft is no draft");
    assert!(on_disk(&app).is_empty());
    assert_eq!(typed(&mut app, &input), "");
}

#[test]
fn a_draft_is_discarded_only_after_a_question() {
    let (mut app, input) = open_with_models();
    app.press("o n e");
    new_chat(&mut app);
    app.press("t w o");
    new_chat(&mut app);
    open_draft(&mut app, "one");

    let hover = |app: &mut Harnessed| {
        app.mouse(MouseMoveEvent {
            position: point(px(100.), px(row_at(1))),
            pressed_button: None,
            modifiers: Modifiers::default(),
        });
    };
    hover(&mut app);
    app.save_snapshot("draft-hover.png", SIZE);
    app.click(229., row_at(1));
    app.save_snapshot("draft-discard.png", SIZE);
    app.press("escape");
    assert_eq!(listed(&mut app), ["two", "one"]);

    hover(&mut app);
    app.click(229., row_at(1));
    app.press("enter");
    assert_eq!(listed(&mut app), ["two"]);
    assert_eq!(on_disk(&app), ["two"]);
    assert_eq!(typed(&mut app, &input), "", "it was the open one");
    app.press("h i");
    assert_eq!(
        typed(&mut app, &input),
        "hi",
        "the composer has the keyboard"
    );
}

#[test]
fn what_is_still_being_heard_goes_into_the_draft_that_is_left() {
    use polar_speech::Event;

    let (mut app, input) = open_with_models();
    app.press("h i");
    let session = dictate(&mut app);
    says(&mut app, &session, &[Event::Listening]);
    new_chat(&mut app);
    assert_eq!(typed(&mut app, &input), "hi", "it waits for the words");
    says(&mut app, &session, &[Event::Finished("Look later".into())]);
    assert_eq!(listed(&mut app), ["hi Look later"]);
    assert_eq!(typed(&mut app, &input), "");
}

#[test]
fn a_long_list_of_drafts_leaves_room_for_the_chats() {
    let (mut app, _) = open_with_models();
    let home = app.home();
    app.cx.update(|cx| {
        home.update(cx, |home, cx| {
            home.choose(&HarnessId::new(ReplayHarness::ID), None, None, cx)
        });
    });
    app.start_chat("Show me the demo");
    for _ in 0..14 {
        new_chat(&mut app);
        app.press("l a t e r");
    }
    new_chat(&mut app);
    assert_eq!(listed(&mut app).len(), 14);
    app.save_snapshot("drafts-long.png", SIZE);
}
