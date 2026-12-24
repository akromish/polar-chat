use gpui::{App, Context, Div, Window, div, prelude::*};
use polar_core::{Direction, ThreadId, Visit};

use super::Workspace;
use crate::home_view::Turn;
use crate::theme;
use crate::ui::{Control, Icon, step_button};

impl Workspace {
    pub fn go(&mut self, direction: Direction, window: &mut Window, cx: &mut Context<Self>) {
        if self.dialog.is_some() || self.asking.is_some() {
            return;
        }
        self.note_page_left(cx);
        let mut visits = self.visits.clone();
        let Some(visit) = visits.go(direction, |visit| self.is_there(visit, cx)) else {
            return;
        };
        let is_shown = match visit {
            Visit::Chat(id) => self.show_chat(id, window, cx),
            Visit::Blank => {
                self.show_blank(window, cx);
                true
            }
            Visit::Draft(id) => {
                let mode = self.permission_choice.resolve(&self.threads);
                self.show_home(Turn::ToDraft(id, mode), window, cx);
                true
            }
        };
        if is_shown {
            self.visits = visits;
        }
    }

    pub(super) fn note_page_left(&mut self, cx: &App) {
        if *self.visits.current() == Visit::Blank
            && let Some(page) = self.home.read(cx).written_page(cx)
        {
            self.visits.replace(Visit::Draft(page.clone()));
        }
    }

    pub(super) fn note_page_became(&mut self, chat: &ThreadId) {
        if self.active.is_none() {
            self.visits.replace(Visit::Chat(chat.clone()));
        }
    }

    pub(crate) fn can_go(&self, direction: Direction, cx: &App) -> bool {
        self.visits
            .can_go(direction, |visit| self.is_there(visit, cx))
    }

    fn is_there(&self, visit: &Visit, cx: &App) -> bool {
        match visit {
            Visit::Blank => true,
            Visit::Draft(id) => self.home.read(cx).has_page(id),
            Visit::Chat(id) => self.threads.get(id).is_some(),
        }
    }

    pub(super) fn render_top_row(&self, new_chat: Control, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .child(new_chat)
            .child(self.render_step(Direction::Back, cx))
            .child(self.render_step(Direction::Forward, cx))
    }

    fn render_step(&self, direction: Direction, cx: &mut Context<Self>) -> Control {
        let is_offered = self.can_go(direction, cx);
        let ink = theme::sidebar_muted();
        let button = match direction {
            Direction::Back => step_button(ink, "go-back", Icon::ArrowLeft, "Go back", is_offered)
                .hint_with_shortcut("Go back", crate::GoBack),
            Direction::Forward => step_button(
                ink,
                "go-forward",
                Icon::ArrowRight,
                "Go forward",
                is_offered,
            )
            .hint_with_shortcut("Go forward", crate::GoForward),
        };
        button.on_sidebar().when(is_offered, |button| {
            button.on_click(cx.listener(move |this, _, window, cx| this.go(direction, window, cx)))
        })
    }
}
