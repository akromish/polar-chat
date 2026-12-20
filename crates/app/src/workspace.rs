//! The main window: a sidebar listing threads, and the selected thread.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui::{Context, Entity, FontWeight, SharedString, Subscription, Window, div, prelude::*, px};
use polar_core::{HarnessId, HarnessRegistry, ThreadId, ThreadMeta, ThreadStore};

use crate::theme;
use crate::thread_view::{DEFAULT_TITLE, MetaChanged, ThreadView};
use crate::ui::{button, problem_banner};

const SIDEBAR_WIDTH: f32 = 260.;

pub struct Workspace {
    store: ThreadStore,
    harnesses: HarnessRegistry,
    /// The harness `new_default_chat` uses. `None` only if none are registered.
    default_harness: Option<HarnessId>,
    /// Each new thread gets its own working folder under here.
    scratch_dir: PathBuf,
    /// Newest first. Includes new threads that have not been saved yet.
    threads: Vec<ThreadMeta>,
    /// Threads opened this run. They stay alive when not selected, so a turn
    /// keeps running while another thread is on screen.
    open: HashMap<ThreadId, OpenThread>,
    active: Option<ThreadId>,
    problem: Option<SharedString>,
}

struct OpenThread {
    view: Entity<ThreadView>,
    _meta_changed: Subscription,
}

impl Workspace {
    pub fn new(
        store: ThreadStore,
        harnesses: HarnessRegistry,
        preferred_harness: Option<HarnessId>,
        scratch_dir: PathBuf,
        startup_problem: Option<SharedString>,
        cx: &mut Context<Self>,
    ) -> Self {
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
            scratch_dir,
            threads,
            open: HashMap::new(),
            active: None,
            problem: startup_problem.or(list_problem),
        };
        if let Some(latest) = workspace.threads.first().map(|meta| meta.id.clone()) {
            workspace.select(latest, cx);
        }
        workspace
    }

    /// Starts a chat with the default harness.
    pub fn new_default_chat(&mut self, cx: &mut Context<Self>) {
        if let Some(harness) = self.default_harness.clone() {
            self.new_chat(harness, cx);
        }
    }

    /// Adds a thread and selects it. Nothing is written to disk until its
    /// first message, so an unused new chat leaves no trace.
    fn new_chat(&mut self, harness: HarnessId, cx: &mut Context<Self>) {
        let id = ThreadId::generate();
        let working_dir = self.scratch_dir.join(id.as_str());
        let meta = ThreadMeta::new(id.clone(), DEFAULT_TITLE, harness, working_dir);
        self.threads.insert(0, meta);
        self.select(id, cx);
    }

    fn select(&mut self, id: ThreadId, cx: &mut Context<Self>) {
        if !self.open.contains_key(&id) {
            let Some(meta) = self.threads.iter().find(|meta| meta.id == id).cloned() else {
                return;
            };
            let harness = self.harnesses.get(&meta.harness);
            let store = self.store.clone();
            let view = cx.new(|_| ThreadView::new(meta, store, harness));
            let _meta_changed = cx.subscribe(&view, |this, view, _: &MetaChanged, cx| {
                let meta = view.read(cx).meta().clone();
                this.update_meta(meta);
                cx.notify();
            });
            self.open.insert(
                id.clone(),
                OpenThread {
                    view,
                    _meta_changed,
                },
            );
        }
        self.active = Some(id);
        cx.notify();
    }

    pub(crate) fn active_thread(&self) -> Option<Entity<ThreadView>> {
        let open = self.open.get(self.active.as_ref()?)?;
        Some(open.view.clone())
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

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let new_chat_buttons = self.harnesses.iter().enumerate().map(|(index, harness)| {
            let id = harness.id();
            button(
                ("new-chat", index),
                format!("New chat · {}", harness.name()),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.new_chat(id.clone(), cx)))
        });

        let rows = self.threads.iter().enumerate().map(|(index, meta)| {
            let id = meta.id.clone();
            let is_active = self.active.as_ref() == Some(&meta.id);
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
                .on_click(cx.listener(move |this, _, _, cx| this.select(id.clone(), cx)))
                .child(
                    div()
                        .text_sm()
                        .truncate()
                        .child(SharedString::from(meta.title.clone())),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::muted())
                        .child(self.harness_name(&meta.harness)),
                )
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
                    .gap_2()
                    .p_3()
                    .child(div().font_weight(FontWeight::MEDIUM).child("Polar Chat"))
                    .children(new_chat_buttons),
            )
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
                    .pb_2()
                    .children(rows),
            )
    }
}

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let main = match self.active_thread() {
            Some(view) => div().flex_1().min_w_0().h_full().child(view),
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
