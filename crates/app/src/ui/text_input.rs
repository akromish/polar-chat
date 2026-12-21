use std::path::PathBuf;

use gpui::{
    App, ClipboardEntry, ClipboardItem, Context, Entity, EventEmitter, Image, SharedString, Window,
    div, prelude::*,
};
use gpui_component::input::{Enter, Textarea, TextareaState};

const MAX_ROWS: usize = 8;

pub enum TextInputEvent {
    Submitted(String),
    PastedFiles(Vec<PathBuf>),
    PastedImage(Image),
}

pub struct TextInput {
    state: Entity<TextareaState>,
}

impl EventEmitter<TextInputEvent> for TextInput {}

impl TextInput {
    pub fn new(
        placeholder: impl Into<SharedString>,
        min_rows: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(placeholder)
                .submit_on_enter(true)
                .auto_grow(min_rows, MAX_ROWS)
        });
        Self { state }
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

    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_text("", window, cx);
    }

    pub fn submit(&mut self, cx: &mut Context<Self>) {
        cx.emit(TextInputEvent::Submitted(self.text(cx)));
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.focus(window, cx));
    }
}

impl Render for TextInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let input = cx.entity().downgrade();
        let field = Textarea::new(&self.state)
            .appearance(false)
            .bordered(false)
            .on_paste(move |item, _, cx| {
                let Some(event) = attachable(item) else {
                    return false;
                };
                input.update(cx, |_, cx| cx.emit(event)).is_ok()
            });
        div()
            .w_full()
            .on_action(cx.listener(|this, _: &Enter, _, cx| this.submit(cx)))
            .child(field)
    }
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
    if item.text().is_some() {
        return None;
    }
    item.entries.iter().find_map(|entry| match entry {
        ClipboardEntry::Image(image) => Some(TextInputEvent::PastedImage(image.clone())),
        _ => None,
    })
}
