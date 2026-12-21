use gpui::{
    App, Context, Entity, EventEmitter, Focusable, SharedString, Subscription, Window, div,
    prelude::*,
};
use gpui_component::input::{Input, InputEvent, InputState};

pub enum LineInputEvent {
    Submitted(String),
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
                InputEvent::Change | InputEvent::Blur => {}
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
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w_full()
            .child(Input::new(&self.state).appearance(false).bordered(false))
    }
}
