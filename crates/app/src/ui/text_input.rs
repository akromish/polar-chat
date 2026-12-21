use gpui::{App, Context, Entity, EventEmitter, SharedString, Window, div, prelude::*};
use gpui_component::input::{Enter, Textarea, TextareaState};

const MAX_ROWS: usize = 8;

pub enum TextInputEvent {
    Submitted(String),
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
        let text = self.text(cx);
        if !text.trim().is_empty() {
            cx.emit(TextInputEvent::Submitted(text));
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.focus(window, cx));
    }
}

impl Render for TextInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w_full()
            .on_action(cx.listener(|this, _: &Enter, _, cx| this.submit(cx)))
            .child(Textarea::new(&self.state).appearance(false).bordered(false))
    }
}
