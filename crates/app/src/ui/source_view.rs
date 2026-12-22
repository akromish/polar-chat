use gpui::{App, Context, Entity, Window, div, prelude::*, px};
use gpui_component::input::{Editor, EditorState};

use crate::theme;

const TEXT_SIZE: f32 = 12.;
const LINE_HEIGHT: f32 = 16.;

#[derive(Clone, Copy)]
enum Reveal {
    Nothing,
    Select(u32),
    Center(u32),
}

pub struct SourceView {
    state: Entity<EditorState>,
    reveal: Reveal,
}

impl SourceView {
    pub fn new(text: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let text = text.to_owned();
        let state = cx.new(|cx| {
            EditorState::new(window, cx)
                .folding(false)
                .active_line_only_when_focused(true)
                .default_value(text)
        });
        Self {
            state,
            reveal: Reveal::Nothing,
        }
    }

    pub fn set_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = text.to_owned();
        self.state.update(cx, |state, cx| {
            let place = state.scroll_offset();
            state.set_value(text, window, cx);
            state.set_scroll_offset(place, cx);
        });
    }

    pub fn show_line(&mut self, line: u32, cx: &mut Context<Self>) {
        self.reveal = Reveal::Select(line);
        cx.notify();
    }

    pub fn selection(&self, cx: &App) -> String {
        self.state.read(cx).selected_value().to_string()
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.focus(window, cx));
    }

    #[cfg(test)]
    pub fn text(&self, cx: &App) -> String {
        self.state.read(cx).value().to_string()
    }

    #[cfg(test)]
    pub fn visible_lines(&self, cx: &App) -> Option<std::ops::Range<usize>> {
        self.state.read(cx).visible_row_range()
    }

    fn continue_reveal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(visible) = self.state.read(cx).visible_row_range() else {
            return;
        };
        self.reveal = match self.reveal {
            Reveal::Nothing => Reveal::Nothing,
            Reveal::Select(line) => {
                self.select_line(line, window, cx);
                Reveal::Center(line)
            }
            Reveal::Center(line) => {
                let from_the_top = line as f64 - 1. - visible.start as f64;
                let too_low = from_the_top - (visible.len() / 3) as f64;
                self.state.update(cx, |state, cx| {
                    let place = state.scroll_y_f64() - too_low * f64::from(LINE_HEIGHT);
                    state.set_scroll_y_f64(place.min(0.), cx);
                });
                Reveal::Nothing
            }
        };
    }

    fn select_line(&mut self, line: u32, window: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            let text = state.value();
            let skipped = line.saturating_sub(1) as usize;
            let start: usize = text.split_inclusive('\n').take(skipped).map(str::len).sum();
            let length = text[start..].split('\n').next().map_or(0, str::len);
            state.set_active_line_only_when_focused(false, window, cx);
            state.set_selected_range(start..start + length, cx);
        });
    }
}

impl Render for SourceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !matches!(self.reveal, Reveal::Nothing) {
            cx.defer_in(window, |this, window, cx| {
                this.continue_reveal(window, cx);
                cx.notify();
            });
        }
        div().size_full().child(
            Editor::new(&self.state)
                .h(gpui::relative(1.))
                .appearance(false)
                .bordered(false)
                .readonly(true)
                .font_family(theme::MONO_FONT)
                .text_size(px(TEXT_SIZE))
                .line_height(px(LINE_HEIGHT)),
        )
    }
}
