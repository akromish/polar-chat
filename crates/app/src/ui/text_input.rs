use std::ops::Range;
use std::path::PathBuf;

use gpui::{
    App, ClipboardEntry, ClipboardItem, Context, Entity, EventEmitter, Focusable, Image, Pixels,
    SharedString, Subscription, Window, div, prelude::*, px,
};
use gpui_component::input::{
    Enter, Escape, IndentInline, InlineToken, InputContent, InputEvent, MoveDown, MoveUp, Textarea,
    TextareaState,
};
use polar_core::linked_chat;

use crate::theme;

const MAX_ROWS: usize = 8;

const ROOM_AROUND_TEXT: f32 = 32.;

const LONGEST_ONE_LINE: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Submit {
    Usual,
    Alternate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuKey {
    Up,
    Down,
    Pick,
    Close,
}

pub enum TextInputEvent {
    Menu(MenuKey),
    Submitted(String, Submit),
    Changed,
    PastedFiles(Vec<PathBuf>),
    PastedImage(Image),
    PastedChat(String),
}

pub struct TextInput {
    state: Entity<TextareaState>,
    name: SharedString,
    menu_open: bool,
    _changes: Subscription,
}

impl EventEmitter<TextInputEvent> for TextInput {}

impl TextInput {
    pub fn new(
        placeholder: impl Into<SharedString>,
        min_rows: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let name = placeholder.into();
        let state = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(name.clone())
                .submit_on_enter(true)
                .auto_grow(min_rows, MAX_ROWS)
        });
        let _changes = cx.subscribe(&state, |_, _, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                cx.emit(TextInputEvent::Changed);
            }
        });
        Self {
            state,
            name,
            menu_open: false,
            _changes,
        }
    }

    pub fn named(mut self, name: impl Into<SharedString>) -> Self {
        self.name = name.into();
        self
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.state.read(cx).focus_handle(cx).is_focused(window)
    }

    pub fn text(&self, cx: &App) -> String {
        self.state.read(cx).value().to_string()
    }

    pub fn set_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = text.to_owned();
        self.state
            .update(cx, |state, cx| state.set_value(text, window, cx));
    }

    pub fn append(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = text.to_owned();
        self.state.update(cx, |state, cx| {
            let end = state.value().len();
            state.set_selected_range(end..end, cx);
            state.insert(text, window, cx);
        });
    }

    pub fn insert_spoken(&mut self, spoken: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            let text = state.value().to_string();
            let cursor = state.selected_range().end;
            let (before, after) = text.split_at(cursor);
            let spoken = spaced(before, spoken, after);
            state.set_selected_range(cursor..cursor, cx);
            state.insert(spoken, window, cx);
        });
    }

    pub fn cursor(&self, cx: &App) -> usize {
        self.state.read(cx).selected_range().end
    }

    pub fn replace(
        &mut self,
        range: Range<usize>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = text.to_owned();
        self.state.update(cx, |state, cx| {
            state.set_selected_range(range, cx);
            state.replace(text, window, cx);
        });
    }

    pub fn write(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = text.to_owned();
        self.state
            .update(cx, |state, cx| state.replace(text, window, cx));
    }

    pub fn insert_mark(&mut self, mark: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            let text = state.value().to_string();
            let selected = state.selected_range();
            let (before, after) = (&text[..selected.start], &text[selected.end..]);
            let mark = match after.is_empty() {
                true => format!("{} ", spaced(before, mark, after)),
                false => spaced(before, mark, after),
            };
            state.replace(mark, window, cx);
        });
    }

    pub fn rewrite(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let cursor = self.cursor(cx).min(text.len());
        let cursor = (0..=cursor)
            .rev()
            .find(|at| text.is_char_boundary(*at))
            .unwrap_or_default();
        self.set_text(text, window, cx);
        self.state
            .update(cx, |state, cx| state.set_selected_range(cursor..cursor, cx));
    }

    pub fn show_as_one(&mut self, places: &[Range<usize>], cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            let text = state.value();
            let mut content = InputContent::new(text.clone());
            for place in places {
                let piece = text[place.clone()].to_owned();
                let label = piece.trim_matches(['[', ']']).to_owned();
                let token = InlineToken::new(label.clone(), piece).with_label(label);
                let Ok(with_token) = content.clone().with_token(place.clone(), token) else {
                    return;
                };
                content = with_token;
            }
            state.set_tokens(content, cx).ok();
        });
    }

    #[cfg(test)]
    pub fn shown_as_one(&self, cx: &App) -> Vec<String> {
        let state = self.state.read(cx);
        let tokens = state.tokens().iter();
        tokens
            .map(|span| span.token().label().to_string())
            .collect()
    }

    pub fn set_menu_open(&mut self, open: bool) {
        self.menu_open = open;
    }

    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_text("", window, cx);
    }

    pub fn is_blank(&self, cx: &App) -> bool {
        self.state.read(cx).value().trim().is_empty()
    }

    pub fn fits_one_line(&self, width: Pixels, window: &Window, cx: &App) -> bool {
        let text = self.text(cx);
        if text.len() > LONGEST_ONE_LINE || text.contains(['\n', '\r']) {
            return false;
        }
        let run = window.text_style().to_run(text.len());
        let line =
            window
                .text_system()
                .shape_line(text.into(), px(theme::PROSE_SIZE), &[run], None);
        line.width() + px(ROOM_AROUND_TEXT) <= width
    }

    pub fn submit(&mut self, how: Submit, cx: &mut Context<Self>) {
        cx.emit(TextInputEvent::Submitted(self.text(cx), how));
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.focus(window, cx));
    }
}

impl Render for TextInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let input = cx.entity().downgrade();
        let field = Textarea::new(&self.state)
            .aria_label(self.name.clone())
            .appearance(false)
            .bordered(false)
            .text_size(px(theme::PROSE_SIZE))
            .line_height(px(theme::PROSE_LINE_HEIGHT))
            .on_paste(move |item, _, cx| {
                let Some(event) = attachable(item) else {
                    return false;
                };
                input.update(cx, |_, cx| cx.emit(event)).is_ok()
            });
        div()
            .w_full()
            .on_action(cx.listener(|this, enter: &Enter, _, cx| {
                let how = match enter.secondary {
                    true => Submit::Alternate,
                    false => Submit::Usual,
                };
                this.submit(how, cx);
            }))
            .when(self.menu_open, |around| {
                around
                    .capture_action(cx.listener(|_, _: &MoveUp, _, cx| in_menu(MenuKey::Up, cx)))
                    .capture_action(
                        cx.listener(|_, _: &MoveDown, _, cx| in_menu(MenuKey::Down, cx)),
                    )
                    .capture_action(
                        cx.listener(|_, _: &IndentInline, _, cx| in_menu(MenuKey::Pick, cx)),
                    )
                    .capture_action(cx.listener(|_, _: &Escape, _, cx| in_menu(MenuKey::Close, cx)))
                    .capture_action(cx.listener(|_, enter: &Enter, _, cx| {
                        if !enter.secondary && !enter.shift {
                            in_menu(MenuKey::Pick, cx);
                        }
                    }))
            })
            .child(field)
    }
}

fn in_menu(key: MenuKey, cx: &mut Context<TextInput>) {
    cx.stop_propagation();
    cx.emit(TextInputEvent::Menu(key));
}

fn spaced(before: &str, spoken: &str, after: &str) -> String {
    let lead = before
        .chars()
        .next_back()
        .is_some_and(|last| !last.is_whitespace() && !"([{".contains(last));
    let trail = after.chars().next().is_some_and(char::is_alphanumeric);
    let space = |wanted| if wanted { " " } else { "" };
    format!("{}{spoken}{}", space(lead), space(trail))
}

fn attachable(item: &ClipboardItem) -> Option<TextInputEvent> {
    let files: Vec<PathBuf> = item
        .entries
        .iter()
        .filter_map(|entry| match entry {
            ClipboardEntry::ExternalPaths(paths) => Some(paths.paths()),
            _ => None,
        })
        .flatten()
        .cloned()
        .collect();
    if !files.is_empty() {
        return Some(TextInputEvent::PastedFiles(files));
    }
    if let Some(text) = item.text() {
        return linked_chat(&text).map(|_| TextInputEvent::PastedChat(text));
    }
    item.entries.iter().find_map(|entry| match entry {
        ClipboardEntry::Image(image) => Some(TextInputEvent::PastedImage(image.clone())),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_spoken_is_set_apart_from_the_words_around_it() {
        assert_eq!(spaced("", "Fix it", ""), "Fix it");
        assert_eq!(spaced("First.", "Fix it", ""), " Fix it");
        assert_eq!(spaced("First. ", "Fix it", "now"), "Fix it ");
        assert_eq!(spaced("(", "fix it", ")"), "fix it");
        assert_eq!(spaced("line\n", "Fix it", " later"), "Fix it");
    }
}
