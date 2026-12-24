mod add_machine_view;
mod background_view;
mod browser_view;
mod chat_menu;
mod composer;
mod dictation;
mod distant;
mod dock_icon;
mod family;
mod file_view;
mod glass;
mod greeting;
mod home_view;
mod known_scores;
mod message_input;
mod model_menu;
mod panel;
mod plan_card;
mod quran_fonts;
mod quran_keys;
mod quran_view;
mod search_menu;
mod settings_view;
#[cfg(all(test, target_os = "macos"))]
mod snapshot;
mod terminal_view;
mod theme;
mod thread;
mod thread_view;
mod ui;
mod updates_view;
mod usage_view;
mod workspace;

use std::sync::Arc;

use anyhow::Result;
use gpui::{
    AnyWindowHandle, App, Bounds, KeyBinding, Menu, MenuItem, NoAction, SharedString,
    TitlebarOptions, WeakEntity, WindowBounds, WindowOptions, actions, prelude::*, px, size,
};
use gpui_platform::application;
use polar_core::{Direction, Drafts, Harness, Load, Settings, ThreadStore, former_name, paths};
use polar_engine::AppTools;
use polar_quran::Library;
use polar_releases::Releases;
use polar_remote::{OverSsh, Programs, installed_harnesses};
use polar_speech::Parakeet;

use crate::workspace::{
    WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH, Workspace, WorkspaceOptions, over_ssh,
};

actions!(
    polar_code,
    [
        Quit,
        NewChat,
        SearchChats,
        ToggleSidebar,
        TogglePanel,
        ToggleDictation,
        ToggleQuran,
        GoBack,
        GoForward
    ]
);

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(bridge) = polar_mcp::bridge_args(&args) {
        if let Err(error) = polar_mcp::run_bridge(bridge) {
            eprintln!("Polar Code's tool bridge stopped: {error:#}");
            std::process::exit(1);
        }
        return;
    }
    application().with_assets(ui::Assets).run(|cx: &mut App| {
        if let Err(error) = start(cx) {
            eprintln!("Polar Code could not start: {error:#}");
            cx.quit();
        }
    });
}

fn start(cx: &mut App) -> Result<()> {
    ui::init(cx);
    dock_icon::show();

    let data_dir = paths::data_dir()?;
    former_name::move_data(&data_dir)?;
    let browser_stores = former_name::copy_browser_stores();
    let store = ThreadStore::open(&data_dir)?;
    let drafts = Drafts::open(&data_dir)?;

    let settings_file = paths::settings_file(&data_dir);
    let (settings, startup_problem) = match Settings::load(&settings_file) {
        Ok(settings) => (settings, None),
        Err(error) => (
            Settings::default(),
            Some(SharedString::from(format!(
                "Using default settings: {error:#}"
            ))),
        ),
    };

    ui::apply_theme(
        theme::Scheme::resolve(settings.theme, cx.window_appearance()),
        cx,
    );

    let mut working_dir = settings.resolve_working_dir(&data_dir);
    let mut startup_problem = startup_problem;
    if let Err(error) = browser_stores {
        startup_problem = Some(SharedString::from(format!(
            "The browser's sign-ins were not carried over: {error:#}"
        )));
    }
    let app_tools = match AppTools::start() {
        Ok(tools) => Some(tools),
        Err(error) => {
            startup_problem = Some(SharedString::from(format!(
                "The panel's tools are off: {error:#}"
            )));
            None
        }
    };
    if settings.working_dir.is_some() && !working_dir.is_dir() {
        startup_problem = Some(SharedString::from(format!(
            "The working_dir in settings.json, {}, is not a folder. New chats will use {} instead.",
            working_dir.display(),
            paths::default_working_dir(&data_dir).display(),
        )));
        working_dir = paths::default_working_dir(&data_dir);
    }

    let harnesses = installed_harnesses(&settings);

    let dictation = Arc::new(Parakeet::new(paths::models_dir(&data_dir)));

    let machines_dir = paths::machines_dir(&data_dir);

    let program = std::env::current_exe().unwrap_or_default();
    let set_up = Arc::new(OverSsh {
        programs: Programs::beside(&program),
    });

    let releases = Releases::default();
    let find_offer = Arc::new(move |harness: &dyn Harness| releases.offer_for(harness));

    let quran = Arc::new(Library::new(paths::quran_dir(&data_dir)));

    let bounds = Bounds::centered(None, size(px(1100.), px(720.)), cx);
    let opening = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(WINDOW_MIN_WIDTH), px(WINDOW_MIN_HEIGHT))),
            titlebar: Some(TitlebarOptions {
                title: Some("Polar Code".into()),
                appears_transparent: true,
                traffic_light_position: Some(ui::window_buttons_position()),
            }),
            app_owns_titlebar_drag: true,
            window_background: glass::Glass::window_background(),
            ..Default::default()
        },
        move |window, cx| {
            let workspace = cx.new(|cx| {
                Workspace::new(
                    WorkspaceOptions {
                        store,
                        drafts,
                        harnesses,
                        default_harness: settings.default_harness,
                        working_dir,
                        permission_mode: settings.permission_mode,
                        theme: settings.theme,
                        follow_up: settings.follow_up,
                        title_model: settings.title_model,
                        completed_worktrees: settings.completed_worktrees,
                        update_checks: settings.update_checks,
                        model_scores: settings.model_scores,
                        sidebar_width: settings.sidebar_width,
                        sidebar_hidden: settings.sidebar_hidden,
                        panel_width: settings.panel_width,
                        quran,
                        quran_verse: settings.quran_verse,
                        quran_reading: settings.quran_reading,
                        terminal_command: None,
                        app_tools,
                        dictation: Some(dictation),
                        dictation_words: settings.dictation_words,
                        machines: settings.machines,
                        last_machine: settings.last_machine,
                        any_machine: settings.any_machine,
                        read_load: Arc::new(Load::read),
                        machines_dir,
                        connect: over_ssh(),
                        set_up,
                        find_offer,
                        find_scores: Arc::new(polar_scores::ask),
                        settings_file,
                        startup_problem,
                    },
                    window,
                    cx,
                )
            });
            handle_workspace_actions(workspace.downgrade(), window.window_handle(), cx);
            ui::window_root(workspace, window, cx)
        },
    );
    cx.spawn(async move |cx| {
        if let Err(error) = opening.await {
            eprintln!("Polar Code could not open its window: {error:#}");
            cx.update(|cx| cx.quit());
        }
    })
    .detach();

    cx.on_action(|_: &Quit, cx| cx.quit());
    bind_keys(cx);
    cx.set_menus([
        Menu::new("Polar Code").items([MenuItem::action("Quit Polar Code", Quit)]),
        Menu::new("File").items([
            MenuItem::action("New Chat", NewChat),
            MenuItem::action("Search Chats", SearchChats),
            MenuItem::action("Dictate", ToggleDictation),
        ]),
        Menu::new("View").items([
            MenuItem::action("Toggle Sidebar", ToggleSidebar),
            MenuItem::action("Toggle Panel", TogglePanel),
            MenuItem::action("Toggle Quran", ToggleQuran),
            MenuItem::separator(),
            MenuItem::action("Go Back", GoBack),
            MenuItem::action("Go Forward", GoForward),
        ]),
    ]);

    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();

    cx.activate(true);
    Ok(())
}

fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-n", NewChat, None),
        KeyBinding::new("cmd-k", SearchChats, None),
        KeyBinding::new("cmd-s", ToggleSidebar, None),
        KeyBinding::new("cmd-j", TogglePanel, None),
        KeyBinding::new("cmd-shift-d", ToggleDictation, None),
        KeyBinding::new("cmd-shift-r", ToggleQuran, None),
        KeyBinding::new("cmd-[", GoBack, None),
        KeyBinding::new("cmd-]", GoForward, None),
        KeyBinding::new("cmd-c", terminal_view::Copy, Some(terminal_view::CONTEXT)),
        KeyBinding::new("cmd-v", terminal_view::Paste, Some(terminal_view::CONTEXT)),
        KeyBinding::new("tab", NoAction, Some(terminal_view::CONTEXT)),
        KeyBinding::new("shift-tab", NoAction, Some(terminal_view::CONTEXT)),
        KeyBinding::new("cmd-l", panel::AddToChat, Some(terminal_view::CONTEXT)),
        KeyBinding::new("t", panel::OpenTerminal, Some(panel::PICKER_CONTEXT)),
        KeyBinding::new("b", panel::OpenBrowser, Some(panel::PICKER_CONTEXT)),
        KeyBinding::new("f", panel::ChooseFile, Some(panel::PICKER_CONTEXT)),
        KeyBinding::new("w", panel::OpenBackground, Some(panel::PICKER_CONTEXT)),
        KeyBinding::new("s", panel::OpenSubagents, Some(panel::PICKER_CONTEXT)),
        KeyBinding::new("cmd-l", panel::AddToChat, Some(file_view::CONTEXT)),
        KeyBinding::new(
            "cmd-l",
            browser_view::FocusAddress,
            Some(browser_view::CONTEXT),
        ),
        KeyBinding::new("cmd-r", browser_view::Reload, Some(browser_view::CONTEXT)),
        KeyBinding::new("cmd-shift-l", panel::AddToChat, Some(browser_view::CONTEXT)),
        KeyBinding::new("cmd-[", browser_view::GoBack, Some(browser_view::CONTEXT)),
        KeyBinding::new(
            "cmd-]",
            browser_view::GoForward,
            Some(browser_view::CONTEXT),
        ),
    ]);
}

fn go(
    workspace: &WeakEntity<Workspace>,
    window_handle: AnyWindowHandle,
    direction: Direction,
    cx: &mut App,
) {
    let workspace = workspace.clone();
    cx.defer(move |cx| {
        window_handle
            .update(cx, |_, window, cx| {
                workspace
                    .update(cx, |workspace, cx| workspace.go(direction, window, cx))
                    .ok();
            })
            .ok();
    });
}

fn handle_workspace_actions(
    workspace: WeakEntity<Workspace>,
    window_handle: AnyWindowHandle,
    cx: &mut App,
) {
    cx.on_action({
        let workspace = workspace.clone();
        move |_: &ToggleSidebar, cx| {
            workspace
                .update(cx, |workspace, cx| workspace.toggle_sidebar(cx))
                .ok();
        }
    });
    cx.on_action({
        let workspace = workspace.clone();
        move |_: &NewChat, cx| {
            let workspace = workspace.clone();
            cx.defer(move |cx| {
                window_handle
                    .update(cx, |_, window, cx| {
                        workspace
                            .update(cx, |workspace, cx| workspace.new_chat(window, cx))
                            .ok();
                    })
                    .ok();
            });
        }
    });
    cx.on_action({
        let workspace = workspace.clone();
        move |_: &SearchChats, cx| {
            let workspace = workspace.clone();
            cx.defer(move |cx| {
                window_handle
                    .update(cx, |_, window, cx| {
                        workspace
                            .update(cx, |workspace, cx| workspace.focus_search(window, cx))
                            .ok();
                    })
                    .ok();
            });
        }
    });
    cx.on_action({
        let workspace = workspace.clone();
        move |_: &ToggleDictation, cx| {
            let workspace = workspace.clone();
            cx.defer(move |cx| {
                window_handle
                    .update(cx, |_, window, cx| {
                        workspace
                            .update(cx, |workspace, cx| workspace.toggle_dictation(window, cx))
                            .ok();
                    })
                    .ok();
            });
        }
    });
    cx.on_action({
        let workspace = workspace.clone();
        move |_: &ToggleQuran, cx| {
            let workspace = workspace.clone();
            cx.defer(move |cx| {
                window_handle
                    .update(cx, |_, window, cx| {
                        workspace
                            .update(cx, |workspace, cx| workspace.toggle_quran(window, cx))
                            .ok();
                    })
                    .ok();
            });
        }
    });
    cx.on_action({
        let workspace = workspace.clone();
        move |_: &GoBack, cx| go(&workspace, window_handle, Direction::Back, cx)
    });
    cx.on_action({
        let workspace = workspace.clone();
        move |_: &GoForward, cx| go(&workspace, window_handle, Direction::Forward, cx)
    });
    cx.on_action({
        let workspace = workspace.clone();
        move |ui::OpenFile(link): &ui::OpenFile, cx| {
            let (workspace, link) = (workspace.clone(), link.clone());
            cx.defer(move |cx| {
                window_handle
                    .update(cx, |_, window, cx| {
                        workspace
                            .update(cx, |workspace, cx| workspace.open_file(link, window, cx))
                            .ok();
                    })
                    .ok();
            });
        }
    });
    cx.on_action({
        let workspace = workspace.clone();
        move |link: &ui::FollowLink, cx| {
            let (workspace, link) = (workspace.clone(), link.clone());
            cx.defer(move |cx| {
                window_handle
                    .update(cx, |_, window, cx| {
                        workspace
                            .update(cx, |workspace, cx| workspace.follow_link(link, window, cx))
                            .ok();
                    })
                    .ok();
            });
        }
    });
    cx.on_action({
        let workspace = workspace.clone();
        move |ui::OpenChat(chat): &ui::OpenChat, cx| {
            let (workspace, chat) = (workspace.clone(), chat.clone());
            cx.defer(move |cx| {
                window_handle
                    .update(cx, |_, window, cx| {
                        workspace
                            .update(cx, |workspace, cx| workspace.open_chat(chat, window, cx))
                            .ok();
                    })
                    .ok();
            });
        }
    });
    cx.on_action({
        let workspace = workspace.clone();
        move |image: &ui::ShowImage, cx| {
            let (workspace, image) = (workspace.clone(), image.clone());
            cx.defer(move |cx| {
                window_handle
                    .update(cx, |_, window, cx| {
                        workspace
                            .update(cx, |workspace, cx| workspace.show_image(image, window, cx))
                            .ok();
                    })
                    .ok();
            });
        }
    });
    cx.on_action(move |_: &TogglePanel, cx| {
        let workspace = workspace.clone();
        cx.defer(move |cx| {
            window_handle
                .update(cx, |_, window, cx| {
                    workspace
                        .update(cx, |workspace, cx| workspace.toggle_panel(window, cx))
                        .ok();
                })
                .ok();
        });
    });
}
