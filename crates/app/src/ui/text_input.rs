//! A multi-line text field that grows with its content.
//!
//! Enter submits, Shift+Enter starts a new line.

use gpui::{App, Context, Entity, EventEmitter, SharedString, Window, div, prelude::*};
use gpui_component::input::{Enter, Textarea, TextareaState};

const MAX_ROWS: usize = 8;

pub enum TextInputEvent {
    /// The user asked to submit this text. It is never blank. The field is
    /// left as it is; whoever handles this decides whether to clear it.
    Submitted(String),
}

pub struct TextInput {
    state: Entity<TextareaState>,
}

impl EventEmitter<TextInputEvent> for TextInput {}

impl TextInput {
    /// The field is `min_rows` tall when empty and grows from there.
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

    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_text("", window, cx);
    }

    /// Submits the current text, as pressing Enter does. Blank text is ignored.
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
        // With submit-on-enter, the field passes a plain Enter up to its
        // parent instead of inserting a line break. Handling it here is what
        // marks the key press as used; left unhandled, the key would fall
        // through and be typed into the field as a newline.
        // Shift+Enter never reaches this: the field inserts the line break.
        div()
            .w_full()
            .on_action(cx.listener(|this, _: &Enter, _, cx| this.submit(cx)))
            // The surrounding composer draws the border and background.
            .child(Textarea::new(&self.state).appearance(false).bordered(false))
    }
}
