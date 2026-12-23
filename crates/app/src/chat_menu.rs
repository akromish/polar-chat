use std::ops::Range;

use gpui::{App, Div, Role, SharedString, Stateful, Window, div, prelude::*, px};
use polar_core::{ChatRef, Query, ThreadId, ThreadMeta};

use crate::theme;
use crate::ui::{Icon, MenuKey, control, icon, title_text};

const MENU_WIDTH: f32 = 360.;

const ROW_HEIGHT: f32 = 28.;

const MOST_SHOWN: usize = 8;

const COMPLETED: &str = "completed";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownChat {
    pub chat: ChatRef,
    pub completed: bool,
    pub machine: Option<String>,
}

#[derive(Default)]
pub struct KnownChats {
    chats: Vec<KnownChat>,
}

impl KnownChats {
    pub fn refresh(&mut self, threads: &[ThreadMeta]) {
        let is_same = |(known, meta): (&KnownChat, &ThreadMeta)| {
            known.chat.id == meta.id
                && known.chat.title == meta.title
                && known.completed == meta.is_completed()
                && known.machine == meta.machine
        };
        if self.chats.len() == threads.len() && self.chats.iter().zip(threads).all(is_same) {
            return;
        }
        self.chats = threads
            .iter()
            .map(|meta| KnownChat {
                chat: ChatRef::from(meta),
                completed: meta.is_completed(),
                machine: meta.machine.clone(),
            })
            .collect();
    }

    pub fn get(&self, id: &ThreadId) -> Option<&ChatRef> {
        let known = self.chats.iter().find(|known| known.chat.id == *id);
        known.map(|known| &known.chat)
    }

    pub fn machine_of(&self, id: &ThreadId) -> Option<&str> {
        let known = self.chats.iter().find(|known| known.chat.id == *id)?;
        known.machine.as_deref()
    }

    pub fn title_now(&self, chat: &ChatRef) -> SharedString {
        let known = self.get(&chat.id).unwrap_or(chat);
        known.title.clone().into()
    }

    fn matching(
        &self,
        typed: &str,
        machine: Option<&str>,
        except: Option<&ThreadId>,
    ) -> Vec<KnownChat> {
        let query = Query::parse(typed);
        let mut found: Vec<&KnownChat> = self
            .chats
            .iter()
            .filter(|known| Some(&known.chat.id) != except)
            .filter(|known| known.machine.as_deref() == machine)
            .filter(|known| {
                query
                    .as_ref()
                    .is_none_or(|query| query.matches(&known.chat.title))
            })
            .collect();
        found.sort_by_key(|known| known.completed);
        found.into_iter().take(MOST_SHOWN).cloned().collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMenu {
    typed_at: Range<usize>,
    found: Vec<KnownChat>,
    cursor: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Picking {
    On,
    Chose(ChatRef),
    Closed,
}

impl ChatMenu {
    pub fn of(
        typed_at: Range<usize>,
        typed: &str,
        known: &KnownChats,
        machine: Option<&str>,
        except: Option<&ThreadId>,
    ) -> Option<Self> {
        let found = known.matching(typed, machine, except);
        (!found.is_empty()).then_some(Self {
            typed_at,
            found,
            cursor: 0,
        })
    }

    pub fn starts_at(&self) -> usize {
        self.typed_at.start
    }

    pub fn chat(&self, index: usize) -> Option<&ChatRef> {
        self.found.get(index).map(|known| &known.chat)
    }

    pub fn press(&mut self, key: MenuKey) -> Picking {
        let last = self.found.len().saturating_sub(1);
        match key {
            MenuKey::Up => self.cursor = self.cursor.checked_sub(1).unwrap_or(last),
            MenuKey::Down if self.cursor == last => self.cursor = 0,
            MenuKey::Down => self.cursor += 1,
            MenuKey::Pick => {
                return match self.chat(self.cursor) {
                    Some(chat) => Picking::Chose(chat.clone()),
                    None => Picking::Closed,
                };
            }
            MenuKey::Close => return Picking::Closed,
        }
        Picking::On
    }

    pub fn render(
        &self,
        on_pick: impl Fn(&usize, &mut Window, &mut App) + Clone + 'static,
    ) -> Stateful<Div> {
        let rows = self.found.iter().enumerate().map(|(index, known)| {
            let on_pick = on_pick.clone();
            let title = SharedString::from(known.chat.title.clone());
            let name = match known.completed {
                true => format!("{title}, {COMPLETED}").into(),
                false => title.clone(),
            };
            control(("mention-chat", index), Role::MenuItem, name)
                .reached_by_arrows()
                .aria_selected(index == self.cursor)
                .h(px(ROW_HEIGHT))
                .flex_none()
                .flex()
                .items_center()
                .gap_2()
                .px_2p5()
                .rounded(px(theme::CONTROL_RADIUS))
                .when(index == self.cursor, |row| row.bg(theme::button()))
                .hover(|row| row.bg(theme::button()))
                .on_click(move |_, window, cx| on_pick(&index, window, cx))
                .child(icon(Icon::Chat).text_color(theme::muted()))
                .child(title_text(title).flex_1())
                .when(known.completed, |row| {
                    row.child(
                        div()
                            .flex_none()
                            .text_size(px(theme::SMALL_SIZE))
                            .text_color(theme::muted())
                            .child(COMPLETED),
                    )
                })
        });
        div()
            .id("mention-chats")
            .role(Role::Menu)
            .aria_label("Mention a chat")
            .w(px(MENU_WIDTH))
            .flex()
            .flex_col()
            .p_1()
            .rounded(px(theme::PANEL_RADIUS))
            .border_1()
            .border_color(theme::border())
            .bg(theme::surface())
            .shadow_lg()
            .text_size(px(theme::LABEL_SIZE))
            .text_color(theme::text())
            .children(rows)
    }
}

#[cfg(test)]
mod tests {
    use polar_core::HarnessId;

    use super::*;

    fn chats(titles: &[&str]) -> Vec<ThreadMeta> {
        let chat = |title: &&str| {
            ThreadMeta::new(
                ThreadId::generate(),
                *title,
                HarnessId::new("replay"),
                "/tmp".into(),
            )
        };
        titles.iter().map(chat).collect()
    }

    fn titles(menu: &ChatMenu) -> Vec<&str> {
        let found = menu.found.iter();
        found.map(|known| known.chat.title.as_str()).collect()
    }

    #[test]
    fn a_mention_finds_other_chats_with_open_ones_first() {
        let mut threads = chats(&["Fix the login", "Fix the logout", "Write docs", "Fix it"]);
        threads[0].set_completed(true);
        let mut known = KnownChats::default();
        known.refresh(&threads);
        let here = threads[3].id.clone();

        let menu = ChatMenu::of(0..4, "fix", &known, None, Some(&here)).unwrap();
        assert_eq!(titles(&menu), ["Fix the logout", "Fix the login"]);
        assert_eq!(ChatMenu::of(0..4, "nothing", &known, None, None), None);

        threads[2].machine = Some("pc".into());
        known.refresh(&threads);
        assert_eq!(ChatMenu::of(0..4, "docs", &known, None, None), None);
        let there = ChatMenu::of(0..4, "docs", &known, Some("pc"), None).unwrap();
        assert_eq!(titles(&there), ["Write docs"]);

        threads[2].rename("Write the guide");
        known.refresh(&threads);
        let before = ChatRef {
            id: threads[2].id.clone(),
            title: "Write docs".into(),
        };
        assert_eq!(known.title_now(&before).as_ref(), "Write the guide");
    }

    #[test]
    fn the_arrows_go_round_and_return_picks() {
        let threads = chats(&["One", "Two"]);
        let mut known = KnownChats::default();
        known.refresh(&threads);
        let mut menu = ChatMenu::of(0..1, "", &known, None, None).unwrap();
        assert_eq!(menu.press(MenuKey::Up), Picking::On);
        let two = ChatRef::from(&threads[1]);
        assert_eq!(menu.press(MenuKey::Pick), Picking::Chose(two));
        assert_eq!(menu.press(MenuKey::Down), Picking::On);
        let one = ChatRef::from(&threads[0]);
        assert_eq!(menu.press(MenuKey::Pick), Picking::Chose(one));
        assert_eq!(menu.press(MenuKey::Close), Picking::Closed);
    }
}
