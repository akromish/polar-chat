use gpui::{
    App, Context, Entity, EventEmitter, Focusable, KeyDownEvent, SharedString, Subscription,
    Window, div, prelude::*,
};
use gpui_component::input::{Input, InputEvent, InputState};

pub const LINE_INPUT_PADDING: f32 = 10.;

pub enum LineInputEvent {
    Submitted(String),
    Changed(String),
    Stepped(isize),
    Cancelled,
}

pub struct LineInput {
    state: Entity<InputState>,
    _events: Subscription,
}

impl EventEmitter<LineInputEvent> for LineInput {}

impl LineInput {
    pub fn new(
        placeholder: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        Self::of(state, window, cx)
    }

    pub fn secret(
        placeholder: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(placeholder)
                .masked(true)
        });
        Self::of(state, window, cx)
    }

    fn of(state: Entity<InputState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let _events = cx.subscribe_in(&state, window, |this, state, event, window, cx| {
            match event {
                InputEvent::PressEnter { .. } => {
                    let text = state.read(cx).value().to_string();
                    cx.emit(LineInputEvent::Submitted(text));
                }
                InputEvent::Focus => {
                    this.state
                        .update(cx, |state, cx| state.select_all(window, cx));
                }
                InputEvent::Change => {
                    let text = state.read(cx).value().to_string();
                    cx.emit(LineInputEvent::Changed(text));
                }
                InputEvent::Blur => {}
            }
            cx.notify();
        });
        Self { state, _events }
    }

    pub fn set_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = text.to_owned();
        self.state
            .update(cx, |state, cx| state.set_value(text, window, cx));
    }

    pub fn text(&self, cx: &App) -> String {
        self.state.read(cx).value().to_string()
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.focus(window, cx);
            state.select_all(window, cx);
        });
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.state.read(cx).focus_handle(cx).is_focused(window)
    }
}

impl Render for LineInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w_full()
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                match event.keystroke.key.as_str() {
                    "enter" => cx.stop_propagation(),
                    "up" => cx.emit(LineInputEvent::Stepped(-1)),
                    "down" => cx.emit(LineInputEvent::Stepped(1)),
                    "escape" => cx.emit(LineInputEvent::Cancelled),
                    _ => {}
                }
            }))
            .child(Input::new(&self.state).appearance(false).bordered(false))
    }
}
