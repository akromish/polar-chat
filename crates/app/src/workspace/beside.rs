use std::time::Duration;

use gpui::{App, Context, Entity, Window, prelude::*};
use polar_core::delegation::{self, Outline};
use polar_core::{Activity, ItemKind, ThreadId, Transcript, Unseen};
use polar_engine::office;

use super::{CHAT_IS_GONE, OpenThread, Workspace};
use crate::message_input::MessageInput;
use crate::thread::Thread;
use crate::thread_view::ThreadView;

const WORKTREE_IS_BEING_MADE: &str =
    "This chat's worktree is still being made. Open a side chat once it is there.";
const LOOK_AGAIN: Duration = Duration::from_secs(1);

pub(super) fn see_news(thread: &Entity<Thread>, cx: &mut Context<Workspace>) {
    if thread.read(cx).state().meta().unseen != Some(Unseen::Marked) {
        thread.update(cx, |thread, cx| thread.mark_seen(cx));
    }
}

impl Workspace {
    pub fn open_chat(&mut self, chat: ThreadId, window: &mut Window, cx: &mut Context<Self>) {
        let is_known = self.threads.iter().any(|meta| meta.id == chat);
        if !is_known {
            self.problem = Some(CHAT_IS_GONE.into());
        } else if self.is_under_active(&chat) {
            self.open_beside(&chat, window, cx);
        } else {
            self.select(chat, window, cx);
        }
        cx.notify();
    }

    fn is_under_active(&self, chat: &ThreadId) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| delegation::is_under(chat, active, &self.threads))
    }

    pub(super) fn open_side_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.active_open() else {
            return;
        };
        let main = open.thread.read(cx).state().meta().clone();
        if main.wants_worktree {
            self.problem = Some(WORKTREE_IS_BEING_MADE.into());
            cx.notify();
            return;
        }
        let is_blank =
            |id: &&ThreadId| self.threads.get(id).is_none() && self.is_beside(id, &main.id, cx);
        let side = match self.open.keys().find(is_blank).cloned() {
            Some(blank) => blank,
            None => {
                let meta = main.side_chat();
                let id = meta.id.clone();
                match self.open_thread(meta, window, cx) {
                    Ok(open) => self.open.insert(id.clone(), open),
                    Err(error) => {
                        self.problem = Some(format!("{error:#}").into());
                        cx.notify();
                        return;
                    }
                };
                id
            }
        };
        self.show_beside(&side, window, cx);
    }

    fn is_beside(&self, id: &ThreadId, main: &ThreadId, cx: &App) -> bool {
        let beside = self
            .open
            .get(id)
            .and_then(|open| open.thread.read(cx).state().meta().beside.as_ref());
        beside.is_some_and(|beside| beside.chat == *main)
    }

    pub(super) fn list_once_started(
        &mut self,
        id: &ThreadId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.open.get(id).filter(|_| self.threads.get(id).is_none()) else {
            return;
        };
        let state = open.thread.read(cx).state();
        let said = state
            .transcript()
            .items()
            .iter()
            .find_map(|item| match &item.kind {
                ItemKind::UserMessage { text, .. } => Some(text.clone()),
                _ => None,
            });
        let meta = state.meta().clone();
        if let Some(said) = said.filter(|_| meta.machine.is_none()) {
            self.threads.add(meta);
            office::name_chat(&mut self.desk(window, cx), id, &said);
        }
    }

    fn open_beside(&mut self, chat: &ThreadId, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(error) = self.ensure_open(chat, window, cx) {
            self.problem = Some(format!("{error:#}").into());
            return;
        }
        self.problem.take_if(|problem| problem == CHAT_IS_GONE);
        self.show_beside(chat, window, cx);
    }

    fn show_beside(&mut self, chat: &ThreadId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.open.get(chat).map(|open| open.view.clone()) else {
            return;
        };
        self.open_in_panel(window, cx, |panel, _, cx| panel.open_chat(view, cx));
    }

    pub(super) fn show_subagents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_in_panel(window, cx, |panel, _, cx| panel.open_subagents(cx));
    }

    pub(crate) fn show_background(
        &mut self,
        chat: &ThreadId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let thread = self.open.get(chat).map(|open| open.thread.clone());
        self.open_in_panel(window, cx, |panel, _, cx| panel.open_background(thread, cx));
    }

    pub(super) fn view_beside(&self, cx: &App) -> Option<Entity<ThreadView>> {
        let open = self.active_open()?;
        let is_shown = open.panel_open && !self.quran_open;
        let panel = is_shown.then(|| open.panel.read(cx))?;
        panel.chat_shown().cloned()
    }

    pub(super) fn beside(&self, cx: &App) -> Option<ThreadId> {
        Some(self.view_beside(cx)?.read(cx).chat(cx))
    }

    pub(super) fn is_on_screen(&self, chat: &ThreadId, cx: &App) -> bool {
        self.on_page() == Some(chat) || self.beside(cx).as_ref() == Some(chat)
    }

    pub(super) fn panel_fills_window(&self) -> bool {
        let fills = |open: &OpenThread| open.panel_open && open.panel_full;
        !self.quran_open && self.active_open().is_some_and(fills)
    }

    fn on_page(&self) -> Option<&ThreadId> {
        self.active.as_ref().filter(|_| !self.panel_fills_window())
    }

    pub(super) fn fill_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.active_open_mut() else {
            return;
        };
        open.panel_full = true;
        let (input, panel) = (open.view.read(cx).input(), open.panel.clone());
        input.update(cx, |input, cx| input.leave_dictation(cx));
        panel.update(cx, |panel, cx| panel.focus(window, cx));
        cx.notify();
    }

    pub(super) fn show_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.active_open_mut() else {
            return;
        };
        open.panel_full = false;
        open.view
            .clone()
            .update(cx, |view, cx| view.focus_input(window, cx));
        self.mark_shown_chats_seen(cx);
        cx.notify();
    }

    pub(super) fn mark_shown_chats_seen(&self, cx: &mut Context<Self>) {
        let shown = self.on_page().cloned().into_iter().chain(self.beside(cx));
        for chat in shown.collect::<Vec<_>>() {
            if let Some(open) = self.open.get(&chat) {
                see_news(&open.thread, cx);
            }
        }
    }

    pub(super) fn composer_in_use(&self, window: &Window, cx: &App) -> Entity<MessageInput> {
        self.view_beside(cx)
            .filter(|view| view.read(cx).has_keyboard(window, cx))
            .map_or_else(|| self.composer(cx), |view| view.read(cx).input())
    }

    pub(super) fn follow_beside(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.look_at_subagents(cx);
        let shown = self.beside(cx);
        if shown == self.was_beside {
            return;
        }
        let left = std::mem::replace(&mut self.was_beside, shown.clone());
        cx.defer_in(window, move |this, _, cx| {
            if let Some(left) = left
                && !this.is_on_screen(&left, cx)
                && let Some(open) = this.open.get(&left)
            {
                let input = open.view.read(cx).input();
                input.update(cx, |input, cx| input.leave_dictation(cx));
            }
            if let Some(open) = shown.and_then(|shown| this.open.get(&shown)) {
                open.thread.update(cx, |thread, cx| thread.mark_seen(cx));
            }
            this.mark_shown_chats_seen(cx);
        });
    }

    fn look_at_subagents(&mut self, cx: &mut Context<Self>) {
        let listing = self
            .active_open()
            .filter(|open| open.panel_open && !self.quran_open)
            .is_some_and(|open| open.panel.read(cx).shows_subagents());
        let Some(active) = &self.active else {
            self.subagents_clock = None;
            return;
        };
        let family: Vec<ThreadId> = delegation::family_under(active, &self.threads)
            .into_iter()
            .filter(|(meta, _)| listing || meta.reports_to.contains(active))
            .map(|(meta, _)| meta.id.clone())
            .collect();
        let works = |chat: &ThreadId| self.activity(chat, cx) == Activity::Working;
        match listing && family.iter().any(works) {
            false => self.subagents_clock = None,
            true if self.subagents_clock.is_some() => {}
            true => {
                self.subagents_clock = Some(cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor().timer(LOOK_AGAIN).await;
                        if this.update(cx, |_, cx| cx.notify()).is_err() {
                            return;
                        }
                    }
                }));
            }
        }
        for chat in family {
            self.read_outline(chat, cx);
        }
    }

    fn read_outline(&mut self, chat: ThreadId, cx: &mut Context<Self>) {
        if self.open.contains_key(&chat) || self.outlines.contains_key(&chat) {
            return;
        }
        self.outlines.insert(chat.clone(), None);
        let store = self.store.clone();
        let read = self.outline_there(&chat, cx).unwrap_or_else(|| {
            let chat = chat.clone();
            cx.background_spawn(async move {
                let transcript = Transcript::from_items(store.load_items(&chat).ok()?);
                Some(Outline::of(transcript.last_turn()))
            })
        });
        cx.spawn(async move |this, cx| {
            let outline = read.await;
            this.update(cx, |this, cx| {
                this.outlines.insert(chat, outline);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn outline_of(&self, chat: &ThreadId, cx: &App) -> Option<Outline> {
        match self.open.get(chat) {
            Some(open) => Some(open.thread.read(cx).state().outline()),
            None => self.outlines.get(chat).cloned().flatten(),
        }
    }

    pub(super) fn close_tabs_of(
        &mut self,
        chat: &ThreadId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.outlines.remove(chat);
        for open in self.open.values() {
            open.panel
                .update(cx, |panel, cx| panel.close_chat(chat, window, cx));
        }
    }
}
