use gpui::NavigationDirection;
use polar_core::Direction;

use super::*;

const SIZE: (f32, f32) = (1100., 720.);

fn open() -> Harnessed {
    let mut app = open_workspace(ReplayHarness::demo(Duration::ZERO), SIZE, search_store);
    with_app_keys(&mut app);
    app
}

fn select(app: &mut Harnessed, index: usize) -> String {
    app.window
        .update(&mut app.cx, |workspace, window, cx| {
            let id = workspace.threads()[index].id.clone();
            workspace.select(id, window, cx);
        })
        .unwrap();
    app.cx.run_until_parked();
    shown(app)
}

fn shown(app: &mut Harnessed) -> String {
    let Some((thread, _)) = app.active() else {
        let home = app.home();
        let input = app.cx.update(|cx| home.read(cx).input());
        return format!("home: {}", typed(app, &input));
    };
    app.cx
        .update(|cx| thread.read(cx).state().meta().title.clone())
}

fn offers(app: &mut Harnessed) -> (bool, bool) {
    let window = app.window;
    app.cx.update(|cx| {
        let workspace = window.read(cx);
        let can_go = |direction| workspace.can_go(direction, cx);
        (can_go(Direction::Back), can_go(Direction::Forward))
    })
}

fn pick_in_menu_bar(app: &mut Harnessed, action: impl gpui::Action) {
    app.window
        .update(&mut app.cx, |_, window, cx| {
            window.dispatch_action(Box::new(action), cx)
        })
        .unwrap();
    app.cx.run_until_parked();
}

#[test]
fn the_keys_the_menu_bar_and_the_mouse_go_back_and_forward() {
    let mut app = open();
    assert_eq!(offers(&mut app), (false, false));
    let first = select(&mut app, 0);
    let second = select(&mut app, 1);
    assert_ne!(first, second);
    assert_eq!(offers(&mut app), (true, false));

    app.press("cmd-[");
    assert_eq!(
        shown(&mut app),
        first,
        "also while the composer is typed in"
    );
    app.press("cmd-[");
    assert_eq!(shown(&mut app), "home: ");
    app.press("cmd-[");
    assert_eq!(shown(&mut app), "home: ", "there is nothing before it");
    app.press("cmd-] cmd-]");
    assert_eq!(shown(&mut app), second);

    pick_in_menu_bar(&mut app, crate::GoBack);
    assert_eq!(shown(&mut app), first);
    pick_in_menu_bar(&mut app, crate::GoForward);
    assert_eq!(shown(&mut app), second);

    let side_button = |app: &mut Harnessed, direction| {
        app.mouse(MouseDownEvent {
            button: MouseButton::Navigate(direction),
            position: point(px(700.), px(300.)),
            click_count: 1,
            ..Default::default()
        });
    };
    side_button(&mut app, NavigationDirection::Back);
    assert_eq!(shown(&mut app), first);
    side_button(&mut app, NavigationDirection::Forward);
    assert_eq!(shown(&mut app), second);
}

#[test]
fn going_back_finds_what_was_being_written() {
    let mut app = open();
    app.press("h a l f");
    let chat = select(&mut app, 0);
    app.press("cmd-[");
    assert_eq!(shown(&mut app), "home: half");
    app.press("cmd-n");
    assert_eq!(shown(&mut app), "home: ");
    app.press("cmd-[");
    assert_eq!(shown(&mut app), "home: half");
    app.press("cmd-]");
    assert_eq!(shown(&mut app), "home: ");
    select(&mut app, 0);
    app.press("cmd-[ cmd-[ cmd-]");
    assert_eq!(shown(&mut app), "home: ");
    app.press("cmd-]");
    assert_eq!(shown(&mut app), chat);
}

#[test]
fn a_chat_takes_the_place_of_the_page_it_was_written_on() {
    let mut app = open();
    let before = select(&mut app, 0);
    app.press("cmd-n");
    app.start_chat("Show me the demo");
    let started = shown(&mut app);
    app.press("cmd-[");
    assert_eq!(shown(&mut app), before);
    app.press("cmd-]");
    assert_eq!(shown(&mut app), started);
}

#[test]
fn a_deleted_chat_and_a_discarded_draft_are_passed_over() {
    let mut app = open();
    let kept = select(&mut app, 0);
    app.press("cmd-n g o n e");
    select(&mut app, 1);
    let window = app.window;
    window
        .update(&mut app.cx, |workspace, window, cx| {
            let id = workspace.threads()[1].id.clone();
            workspace.ask_to_delete(id, window, cx);
        })
        .unwrap();
    app.press("cmd-[");
    assert!(
        app.cx.update(|cx| window.read(cx).asking_to_delete()),
        "a question is answered first"
    );
    app.press("enter");
    assert_eq!(shown(&mut app), "home: ");

    app.press("cmd-[");
    assert_eq!(shown(&mut app), "home: gone", "the deleted chat is skipped");
    window
        .update(&mut app.cx, |workspace, window, cx| {
            let draft = workspace.draft_called("gone", cx).unwrap();
            workspace.discard(&draft, window, cx);
        })
        .unwrap();
    app.cx.run_until_parked();
    assert_eq!(shown(&mut app), "home: ");
    app.press("cmd-[");
    assert_eq!(
        shown(&mut app),
        kept,
        "it does not stop at a blank page twice"
    );
}
