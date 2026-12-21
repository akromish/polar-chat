//! The main window: a sidebar listing threads, and beside it either the
//! selected thread or the home screen, where a new chat begins.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui::{
    App, Context, Entity, FontWeight, Rgba, SharedString, Subscription, Window, div, prelude::*, px,
};
use polar_core::{
    Draft, HarnessId, HarnessRegistry, PermissionMode, ThreadId, ThreadMeta, ThreadRuntime,
    ThreadStore,
};

use crate::home_view::{HomeEvent, HomeView};
use crate::theme;
use crate::thread::{Thread, ThreadEvent};
use crate::thread_view::ThreadView;
use crate::ui::{problem_banner, quiet_button};

const SIDEBAR_WIDTH: f32 = 260.;

/// What a workspace is opened with.
pub struct WorkspaceOptions {
    pub store: ThreadStore,
    pub harnesses: HarnessRegistry,
    /// The harness a new chat is offered before any chat has been started.
    /// After that it is the one last used to start a chat.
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
    /// Newest first.
    threads: Vec<ThreadMeta>,
    /// Threads opened this run. They stay alive when not selected, so a turn
    /// keeps running while another thread is on screen.
    open: HashMap<ThreadId, OpenThread>,
    /// The thread on screen. `None` shows the home screen.
    active: Option<ThreadId>,
    home: Entity<HomeView>,
    problem: Option<SharedString>,
    _home_events: Subscription,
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
            default_harness,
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
        let draft = Draft::new(
            harnesses.clone(),
            &threads,
            default_harness,
            permission_mode,
        );
        let home = cx.new(|cx| HomeView::new(draft, working_dir, window, cx));
        let _home_events =
            cx.subscribe_in(&home, window, |this, _, event: &HomeEvent, window, cx| {
                let HomeEvent::Started { meta, text } = event;
                this.start_chat(meta.clone(), text, window, cx);
            });

        let workspace = Self {
            store,
            harnesses,
            threads,
            open: HashMap::new(),
            active: None,
            home,
            problem: startup_problem.or(list_problem),
            _home_events,
        };
        workspace.focus_home(window, cx);
        workspace
    }

    /// Shows the home screen, where the next message starts a new chat.
    pub fn new_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.active = None;
        self.focus_home(window, cx);
        cx.notify();
    }

    fn focus_home(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.home
            .update(cx, |home, cx| home.focus_input(window, cx));
    }

    /// Turns the home screen's first message into a thread and shows it.
    /// If the message cannot be sent, no thread is made: the home screen
    /// stays, says why, and keeps the text.
    fn start_chat(
        &mut self,
        meta: ThreadMeta,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = meta.id.clone();
        let open = match self.open_thread(meta, window, cx) {
            Ok(open) => open,
            Err(error) => {
                let problem = format!("{error:#}").into();
                self.home.update(cx, |home, cx| home.failed(problem, cx));
                return;
            }
        };
        if !open.thread.update(cx, |thread, cx| thread.send(text, cx)) {
            let problem = open.thread.read(cx).problem();
            let problem = problem.unwrap_or_else(|| "The message could not be sent.".into());
            self.home.update(cx, |home, cx| home.failed(problem, cx));
            return;
        }
        self.home.update(cx, |home, cx| home.started(window, cx));
        // Sending gave the thread its title, so list it as the runtime has it.
        self.threads
            .insert(0, open.thread.read(cx).runtime().meta().clone());
        self.open.insert(id.clone(), open);
        self.select(id, window, cx);
    }

    fn open_thread(
        &mut self,
        meta: ThreadMeta,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<OpenThread> {
        let harness = self.harnesses.get(&meta.harness);
        let runtime = ThreadRuntime::open(meta, self.store.clone(), harness)?;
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
        Ok(OpenThread {
            thread,
            view,
            _events,
        })
    }

    pub(crate) fn select(&mut self, id: ThreadId, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open.contains_key(&id) {
            let Some(meta) = self.threads.iter().find(|meta| meta.id == id).cloned() else {
                return;
            };
            let title = meta.title.clone();
            match self.open_thread(meta, window, cx) {
                Ok(open) => self.open.insert(id.clone(), open),
                Err(error) => {
                    self.problem = Some(format!("Could not open \"{title}\": {error:#}").into());
                    cx.notify();
                    return;
                }
            };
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
    pub(crate) fn home(&self) -> Entity<HomeView> {
        self.home.clone()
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
        let new_chat = quiet_button("new-chat", "+  New chat")
            .on_click(cx.listener(|this, _, window, cx| this.new_chat(window, cx)));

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
                    .child(new_chat),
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
        let main = div().flex_1().min_w_0().h_full();
        let main = match self.active_open() {
            Some(open) => main.child(open.view.clone()),
            None => main.child(self.home.clone()),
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
