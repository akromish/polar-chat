use gpui::{App, Context, Window};
use polar_core::{Direction, ThreadId, Visit};

use super::Workspace;
use crate::home_view::Turn;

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

    #[cfg(test)]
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
}
