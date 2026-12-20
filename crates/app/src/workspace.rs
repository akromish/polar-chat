//! The main window: a sidebar listing threads, and the selected thread.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui::{
    App, Context, Entity, FontWeight, Rgba, SharedString, Subscription, Window, div, prelude::*, px,
};
use polar_core::{
    DEFAULT_TITLE, HarnessId, HarnessRegistry, PermissionMode, ThreadId, ThreadMeta, ThreadRuntime,
    ThreadStore,
};

use crate::theme;
use crate::thread::{Thread, ThreadEvent};
use crate::thread_view::ThreadView;
use crate::ui::{problem_banner, quiet_button};

const SIDEBAR_WIDTH: f32 = 260.;

/// What a workspace is opened with.
pub struct WorkspaceOptions {
    pub store: ThreadStore,
    pub harnesses: HarnessRegistry,
    /// The harness new chats use, if it is one of `harnesses`.
    pub default_harness: Option<HarnessId>,
    /// The one folder every new chat works in.
    pub working_dir: PathBuf,
    /// The permission mode new chats start in.
    pub permission_mode: PermissionMode,
    /// Something that went wrong before the window opened, to show in it.
    pub startup_problem: Option<SharedString>,
}

pub struct Workspace {
    store: ThreadStore,
    harnesses: HarnessRegistry,
    /// The harness `new_default_chat` uses. `None` only if none are registered.
    default_harness: Option<HarnessId>,
    /// The one folder every new chat works in.
    working_dir: PathBuf,
    permission_mode: PermissionMode,
    /// Newest first. Includes new threads that have not been saved yet.
    threads: Vec<ThreadMeta>,
    /// Threads opened this run. They stay alive when not selected, so a turn
    /// keeps running while another thread is on screen.
    open: HashMap<ThreadId, OpenThread>,
    active: Option<ThreadId>,
    problem: Option<SharedString>,
}

struct OpenThread {
    thread: Entity<Thread>,
    view: Entity<ThreadView>,
    _events: Subscription,
}

impl Workspace {
    pub fn new(options: WorkspaceOptions, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let WorkspaceOptions {
            store,
            harnesses,
            default_harness: preferred_harness,
            working_dir,
            permission_mode,
            startup_problem,
        } = options;
        let (threads, list_problem) = match store.list() {
            Ok(threads) => (threads, None),
            Err(error) => (
                Vec::new(),
                Some(format!("Could not list chats: {error:#}").into()),
            ),
        };
        let default_harness = preferred_harness
            .filter(|id| harnesses.get(id).is_some())
            .or_else(|| harnesses.iter().next().map(|harness| harness.id()));

        let mut workspace = Self {
            store,
            harnesses,
            default_harness,
            working_dir,
            permission_mode,
            threads,
            open: HashMap::new(),
            active: None,
            problem: startup_problem.or(list_problem),
        };
        if let Some(latest) = workspace.threads.first().map(|meta| meta.id.clone()) {
            workspace.select(latest, window, cx);
        }
        workspace
    }

    /// Starts a chat with the default harness.
    pub fn new_default_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(harness) = self.default_harness.clone() {
            self.new_chat(harness, window, cx);
        }
    }

    /// Adds a thread and selects it. Nothing is written to disk until its
    /// first message, so an unused new chat leaves no trace.
    fn new_chat(&mut self, harness: HarnessId, window: &mut Window, cx: &mut Context<Self>) {
        let id = ThreadId::generate();
        let working_dir = self.working_dir.clone();
        let mut meta = ThreadMeta::new(id.clone(), DEFAULT_TITLE, harness, working_dir);
        meta.permission_mode = self.permission_mode;
        self.threads.insert(0, meta);
        self.select(id, window, cx);
    }

    fn select(&mut self, id: ThreadId, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open.contains_key(&id) {
            let Some(meta) = self.threads.iter().find(|meta| meta.id == id).cloned() else {
                return;
            };
            let harness = self.harnesses.get(&meta.harness);
            let title = meta.title.clone();
            let runtime = match ThreadRuntime::open(meta, self.store.clone(), harness) {
                Ok(runtime) => runtime,
                Err(error) => {
                    self.problem = Some(format!("Could not open \"{title}\": {error:#}").into());
                    cx.notify();
                    return;
                }
            };
            let thread = cx.new(|_| Thread::new(runtime));
            let view = cx.new(|cx| ThreadView::new(thread.clone(), window, cx));
            // Any change can alter the sidebar: the title, the order, or
            // whether the thread is running or waiting on the user.
            let _events = cx.subscribe(&thread, |this, thread, event: &ThreadEvent, cx| {
                if let ThreadEvent::MetaChanged = event {
                    let meta = thread.read(cx).runtime().meta().clone();
                    this.update_meta(meta);
                }
                cx.notify();
            });
            self.open.insert(
                id.clone(),
                OpenThread {
                    thread,
                    view,
                    _events,
                },
            );
        }
        if let Some(open) = self.open.get(&id) {
            open.view
                .update(cx, |view, cx| view.focus_input(window, cx));
        }
        self.active = Some(id);
        cx.notify();
    }

    fn active_open(&self) -> Option<&OpenThread> {
        self.open.get(self.active.as_ref()?)
    }

    #[cfg(test)]
    pub(crate) fn active_thread(&self) -> Option<Entity<Thread>> {
        Some(self.active_open()?.thread.clone())
    }

    #[cfg(test)]
    pub(crate) fn active_view(&self) -> Option<Entity<ThreadView>> {
        Some(self.active_open()?.view.clone())
    }

    #[cfg(test)]
    pub(crate) fn threads(&self) -> &[ThreadMeta] {
        &self.threads
    }

    fn update_meta(&mut self, meta: ThreadMeta) {
        if let Some(existing) = self
            .threads
            .iter_mut()
            .find(|existing| existing.id == meta.id)
        {
            *existing = meta;
        }
        self.threads
            .sort_by_key(|meta| std::cmp::Reverse(meta.updated_at));
    }

    fn harness_name(&self, id: &HarnessId) -> SharedString {
        match self.harnesses.get(id) {
            Some(harness) => harness.name().to_owned().into(),
            None => id.to_string().into(),
        }
    }

    /// The second line of a sidebar row: what the thread is doing if it is
    /// doing something, otherwise which harness it uses.
    fn row_status(&self, meta: &ThreadMeta, cx: &App) -> (SharedString, Rgba) {
        if let Some(open) = self.open.get(&meta.id) {
            let transcript = open.thread.read(cx).runtime().transcript();
            if !transcript.requests().is_empty() {
                return ("Needs your answer".into(), theme::accent());
            }
            if transcript.is_turn_active() {
                return ("Responding…".into(), theme::muted());
            }
        }
        (self.harness_name(&meta.harness), theme::muted())
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let new_chat_buttons = self.harnesses.iter().enumerate().map(|(index, harness)| {
            let id = harness.id();
            // With one harness there is nothing to tell apart.
            let label = match self.harnesses.iter().count() {
                1 => "+  New chat".to_owned(),
                _ => format!("+  New chat · {}", harness.name()),
            };
            quiet_button(("new-chat", index), label).on_click(
                cx.listener(move |this, _, window, cx| this.new_chat(id.clone(), window, cx)),
            )
        });

        let rows = self.threads.iter().enumerate().map(|(index, meta)| {
            let id = meta.id.clone();
            let is_active = self.active.as_ref() == Some(&meta.id);
            let (status, status_color) = self.row_status(meta, cx);
            div()
                .id(("thread", index))
                .px_3()
                .py_2()
                .rounded_md()
                .cursor_pointer()
                .when(is_active, |row| row.bg(theme::selected()))
                .when(!is_active, |row| {
                    row.hover(|style| style.bg(theme::hover()))
                })
                .on_click(
                    cx.listener(move |this, _, window, cx| this.select(id.clone(), window, cx)),
                )
                .child(
                    div()
                        .text_sm()
                        .truncate()
                        .child(SharedString::from(meta.title.clone())),
                )
                .child(div().text_xs().text_color(status_color).child(status))
        });

        div()
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .flex()
            .flex_col()
            .flex_none()
            .bg(theme::sidebar())
            .border_r_1()
            .border_color(theme::border())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .gap_0p5()
                    .px_2()
                    .pt_3()
                    .pb_2()
                    // Padded like the rows below, so all the text lines up.
                    .child(
                        div()
                            .px_3()
                            .pb_1()
                            .font_weight(FontWeight::MEDIUM)
                            .child("Polar Chat"),
                    )
                    .children(new_chat_buttons),
            )
            .child(div().flex_none().mx_2().h_px().bg(theme::border()))
            .child(
                div()
                    .id("thread-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .px_2()
                    .py_2()
                    .children(rows),
            )
    }
}

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let main = match self.active_open() {
            Some(open) => div().flex_1().min_w_0().h_full().child(open.view.clone()),
            None => div()
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme::muted())
                .child("Start a new chat from the sidebar."),
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::background())
            .text_color(theme::text())
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(self.render_sidebar(cx))
                    .child(main),
            )
            .children(self.problem.clone().map(problem_banner))
    }
}
