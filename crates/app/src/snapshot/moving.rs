use super::*;
use crate::file_view::FileMenu;

const SIZE: (f32, f32) = (1100., 720.);
const EXCHANGES: usize = 40;
const UP: (f32, f32) = (1010., 24.);
const DOWN: (f32, f32) = (1038., 24.);
const SCROLLBAR_X: f32 = 1093.;
const TRANSCRIPT_TOP: f32 = 52.;
const JUMP: (f32, f32) = (680., 600.);

pub(super) fn long_chat(store: &ThreadStore) {
    let mut meta = ThreadMeta::new(
        ThreadId::generate(),
        "Forty questions",
        HarnessId::new(ReplayHarness::ID),
        "/tmp/polar-long".into(),
    );
    meta.updated_at = 1;
    store.save_meta(&meta).unwrap();
    for exchange in 0..EXCHANGES {
        let question = ItemKind::UserMessage {
            text: format!("Question {exchange}"),
            attachments: Vec::new(),
            sent_from: None,
            steered: false,
            origin: None,
        };
        let long = "A long answer that runs over a few lines of the column. ";
        let paragraph = long.repeat(1 + exchange * 7 % 11);
        let answer = ItemKind::AssistantMessage {
            text: vec![paragraph; 1 + exchange % 4].join("\n\n"),
        };
        for (part, kind) in [question, answer].into_iter().enumerate() {
            let id = format!("m{}", 2 * exchange + part);
            store.append_item(&meta.id, &Item { id, kind }).unwrap();
        }
    }
}

fn open_long_chat() -> (Harnessed, Entity<ThreadView>) {
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, long_chat);
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            let id = workspace.threads()[0].id.clone();
            workspace.select(id, window, cx);
        })
        .unwrap();
    settle(&mut app);
    let (_, view) = app.active().unwrap();
    (app, view)
}

fn settle(app: &mut Harnessed) {
    for _ in 0..3 {
        app.cx.capture_screenshot(app.window.into()).unwrap();
        app.cx.run_until_parked();
    }
}

fn top_row(app: &mut Harnessed, view: &Entity<ThreadView>) -> usize {
    app.cx.update(|cx| view.read(cx).top_row())
}

fn offers(app: &mut Harnessed, view: &Entity<ThreadView>) -> (bool, bool, bool) {
    app.cx.update(|cx| view.read(cx).offers(cx))
}

fn drag(app: &mut Harnessed, from: f32, to: f32) {
    let at = |y: f32| point(px(SCROLLBAR_X), px(y));
    app.mouse(MouseMoveEvent {
        position: at(from),
        ..Default::default()
    });
    app.mouse(MouseDownEvent {
        button: MouseButton::Left,
        position: at(from),
        click_count: 1,
        ..Default::default()
    });
    for step in 1..=8 {
        app.mouse(MouseMoveEvent {
            position: at(from + (to - from) * step as f32 / 8.),
            pressed_button: Some(MouseButton::Left),
            ..Default::default()
        });
        app.cx.advance_clock(Duration::from_millis(50));
        app.cx.run_until_parked();
    }
    app.mouse(MouseUpEvent {
        button: MouseButton::Left,
        position: at(to),
        click_count: 1,
        ..Default::default()
    });
    settle(app);
}

#[test]
fn the_arrows_step_through_the_users_own_messages() {
    let (mut app, view) = open_long_chat();
    assert_eq!(offers(&mut app, &view), (true, false, false), "at the end");
    app.save_snapshot("chat-at-the-end.png", SIZE);

    app.click(UP.0, UP.1);
    settle(&mut app);
    let first_stop = top_row(&mut app, &view);
    assert_eq!(first_stop % 2, 0, "it stops at a question");
    app.click(UP.0, UP.1);
    settle(&mut app);
    assert_eq!(top_row(&mut app, &view), first_stop - 2);
    assert_eq!(offers(&mut app, &view), (true, true, true));
    app.save_snapshot("chat-scrolled-up.png", SIZE);
    app.click(DOWN.0, DOWN.1);
    settle(&mut app);
    assert_eq!(top_row(&mut app, &view), first_stop);

    for _ in 0..EXCHANGES {
        app.click(UP.0, UP.1);
    }
    settle(&mut app);
    assert_eq!(top_row(&mut app, &view), 0);
    assert_eq!(offers(&mut app, &view), (false, true, true));
    for _ in 0..EXCHANGES {
        app.click(DOWN.0, DOWN.1);
    }
    settle(&mut app);
    assert_eq!(offers(&mut app, &view), (true, false, false));
}

#[test]
fn a_button_that_is_there_only_far_from_the_end_goes_back_to_it() {
    let (mut app, view) = open_long_chat();
    let scroll = |app: &mut Harnessed, by: f32| {
        app.mouse(gpui::ScrollEvent {
            position: point(px(680.), px(300.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(by))),
            ..Default::default()
        });
        settle(app);
    };
    scroll(&mut app, 100.);
    assert!(
        !offers(&mut app, &view).2,
        "a little way up it is not there"
    );
    scroll(&mut app, 400.);
    assert!(offers(&mut app, &view).2);
    app.click(JUMP.0, JUMP.1);
    settle(&mut app);
    assert_eq!(offers(&mut app, &view), (true, false, false));
}

#[test]
fn the_scrollbar_reaches_both_ends_of_a_chat_that_was_never_scrolled() {
    let (mut app, view) = open_long_chat();
    let bottom = app.cx.update(|cx| view.read(cx).transcript_height());
    let bottom = TRANSCRIPT_TOP + f32::from(bottom) - 14.;
    drag(&mut app, bottom, TRANSCRIPT_TOP + 250.);
    let middle = top_row(&mut app, &view);
    assert!(
        (20..60).contains(&middle),
        "row {middle} is near the middle"
    );
    app.save_snapshot("chat-dragged.png", SIZE);

    drag(&mut app, TRANSCRIPT_TOP + 250., 0.);
    assert_eq!(
        app.cx.update(|cx| view.read(cx).scroll_place()),
        (0, px(0.))
    );
    drag(&mut app, TRANSCRIPT_TOP + 10., SIZE.1);
    assert_eq!(offers(&mut app, &view), (true, false, false));
}

#[test]
fn a_document_is_copied_and_walked_through_by_its_headings() {
    const SIZE: (f32, f32) = (1280., 720.);
    let (mut app, toolbox) = open_chat_with_tools(SIZE);
    std::fs::create_dir_all(app._data.path().join("workspace/staged/redo")).unwrap();
    app.write_file("workspace/staged/redo/report.md", REPORT.as_bytes());
    toolbox.open_file(
        &mut app,
        serde_json::json!({"path": "staged/redo/report.md"}),
    );
    let document = document_of(&mut app);
    let file = file_of(&mut app);
    app.wait_until("the headings are found", |cx| {
        !document.read(cx).headings().is_empty()
    });
    let titles: Vec<String> = app.cx.update(|cx| {
        let headings = document.read(cx).headings().iter();
        headings.map(|heading| heading.title.to_string()).collect()
    });
    assert_eq!(titles[0], "Why the first launch is slow");
    assert_eq!(titles.len(), 5);

    for (menu, name) in [
        (FileMenu::Outline, "file-outline.png"),
        (FileMenu::More, "file-more.png"),
    ] {
        app.cx
            .update(|cx| file.update(cx, |file, cx| file.open_menu(Some(menu), cx)));
        app.save_snapshot(name, SIZE);
    }

    app.cx
        .update(|cx| file.update(cx, |file, cx| file.go_to_heading(2, cx)));
    settle(&mut app);
    app.save_snapshot("file-at-heading.png", SIZE);
    app.cx.update(|cx| {
        assert!(document.read(cx).scroll_top(cx).item_ix > 3);
        file.update(cx, |file, cx| file.copy_contents(cx));
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied.as_deref(), Some(REPORT));
    });

    let deep = "staged/redo/measurements of the first launch/on every machine we have";
    std::fs::create_dir_all(app._data.path().join("workspace").join(deep)).unwrap();
    let path = format!("{deep}/what the second launch was like.md");
    app.write_file(&format!("workspace/{path}"), REPORT.as_bytes());
    toolbox.open_file(&mut app, serde_json::json!({"path": path}));
    document_of(&mut app);
    app.cx
        .update(|cx| crate::ui::apply_theme(crate::theme::Scheme::Light, cx));
    settle(&mut app);
    app.save_snapshot("file-deep-light.png", SIZE);
}
