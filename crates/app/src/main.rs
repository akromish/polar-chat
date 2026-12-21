mod composer;
mod home_view;
#[cfg(all(test, target_os = "macos"))]
mod snapshot;
mod theme;
mod thread;
mod thread_view;
mod ui;
mod workspace;

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use gpui::{
    App, Bounds, KeyBinding, Menu, MenuItem, SharedString, TitlebarOptions, WindowBounds,
    WindowOptions, actions, prelude::*, px, size,
};
use gpui_platform::application;
use polar_core::{HarnessId, HarnessRegistry, Settings, ThreadStore, paths};
use polar_harness_claude::ClaudeHarness;
use polar_harness_replay::ReplayHarness;

use crate::workspace::{Workspace, WorkspaceOptions};

actions!(polar_chat, [Quit, NewChat]);

/// The pause between replayed events, slow enough to watch text stream in.
const REPLAY_DELAY: Duration = Duration::from_millis(45);

fn main() {
    application().run(|cx: &mut App| {
        if let Err(error) = start(cx) {
            eprintln!("Polar Chat could not start: {error:#}");
            cx.quit();
        }
    });
}

fn start(cx: &mut App) -> Result<()> {
    ui::init(cx);

    let data_dir = paths::data_dir()?;
    let store = ThreadStore::open(&data_dir)?;

    // Broken settings should not keep the app from opening: fall back to
    // defaults and say so in the window.
    let (settings, startup_problem) = match Settings::load(&paths::settings_file(&data_dir)) {
        Ok(settings) => (settings, None),
        Err(error) => (
            Settings::default(),
            Some(SharedString::from(format!(
                "Using default settings: {error:#}"
            ))),
        ),
    };

    // A configured folder that does not exist is more likely a typo than a
    // wish, so it is reported, not created.
    let mut working_dir = settings.resolve_working_dir(&data_dir);
    let mut startup_problem = startup_problem;
    if settings.working_dir.is_some() && !working_dir.is_dir() {
        startup_problem = Some(SharedString::from(format!(
            "The working_dir in settings.json, {}, is not a folder. New chats will use {} instead.",
            working_dir.display(),
            paths::default_working_dir(&data_dir).display(),
        )));
        working_dir = paths::default_working_dir(&data_dir);
    }

    let mut harnesses = HarnessRegistry::default();
    let claude_path = settings
        .harness_paths
        .get(&HarnessId::new(ClaudeHarness::ID))
        .cloned();
    harnesses.register(Arc::new(ClaudeHarness::discover(claude_path)));
    // The replay harness is a development aid, so release builds leave it out.
    if cfg!(debug_assertions) {
        harnesses.register(Arc::new(ReplayHarness::demo(REPLAY_DELAY)));
    }

    let bounds = Bounds::centered(None, size(px(1100.), px(720.)), cx);
    let opening = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            // No separate title bar: the app draws to the top of the window,
            // in its own colors, under the window's buttons. The title is
            // still what the Window menu and Mission Control show.
            titlebar: Some(TitlebarOptions {
                title: Some("Polar Chat".into()),
                appears_transparent: true,
                traffic_light_position: Some(ui::window_buttons_position()),
            }),
            ..Default::default()
        },
        move |window, cx| {
            let workspace = cx.new(|cx| {
                Workspace::new(
                    WorkspaceOptions {
                        store,
                        harnesses,
                        default_harness: settings.default_harness,
                        working_dir,
                        permission_mode: settings.permission_mode,
                        startup_problem,
                    },
                    window,
                    cx,
                )
            });
            let weak_workspace = workspace.downgrade();
            let window_handle = window.window_handle();
            cx.on_action(move |_: &NewChat, cx| {
                window_handle
                    .update(cx, |_, window, cx| {
                        weak_workspace
                            .update(cx, |workspace, cx| workspace.new_chat(window, cx))
                            .ok();
                    })
                    .ok();
            });
            ui::window_root(workspace, window, cx)
        },
    );
    cx.spawn(async move |cx| {
        if let Err(error) = opening.await {
            eprintln!("Polar Chat could not open its window: {error:#}");
            cx.update(|cx| cx.quit());
        }
    })
    .detach();

    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-n", NewChat, None),
    ]);
    cx.set_menus([
        Menu::new("Polar Chat").items([MenuItem::action("Quit Polar Chat", Quit)]),
        Menu::new("File").items([MenuItem::action("New Chat", NewChat)]),
    ]);

    // This is a one-window app, so closing the window quits it.
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();

    cx.activate(true);
    Ok(())
}
