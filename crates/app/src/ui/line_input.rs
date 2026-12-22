use gpui::{
    App, Context, Entity, EventEmitter, Focusable, KeyDownEvent, Rgba, SharedString, Subscription,
    Window, div, prelude::*, px, rems,
};
use gpui_component::input::{Input, InputEvent, InputState};

use crate::theme;

pub const LINE_INPUT_PADDING: f32 = 10.;
const LINE_HEIGHT: f32 = 1.25;

pub fn field_border(focused: bool) -> Rgba {
    match focused {
        true => theme::accent(),
        false => theme::border(),
    }
}

pub enum LineInputEvent {
    Submitted(String),
    Changed(String),
    Stepped(isize),
    Cancelled,
}

pub struct LineInput {
    state: Entity<InputState>,
    placeholder: SharedString,
    placeholder_ink: fn() -> Rgba,
    _events: Subscription,
}

impl EventEmitter<LineInputEvent> for LineInput {}

impl LineInput {
    pub fn new(
        placeholder: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = cx.new(|cx| InputState::new(window, cx));
        Self::of(state, placeholder.into(), window, cx)
    }

    pub fn secret(
        placeholder: impl Into<SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = cx.new(|cx| InputState::new(window, cx).masked(true));
        Self::of(state, placeholder.into(), window, cx)
    }

    pub fn placeholder_ink(mut self, ink: fn() -> Rgba) -> Self {
        self.placeholder_ink = ink;
        self
    }

    fn of(
        state: Entity<InputState>,
        placeholder: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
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
        Self {
            state,
            placeholder,
            placeholder_ink: theme::muted,
            _events,
        }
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
        let placeholder = self.text(cx).is_empty().then(|| {
            div()
                .absolute()
                .inset_0()
                .px(px(LINE_INPUT_PADDING))
                .flex()
                .items_center()
                .text_size(px(theme::LABEL_SIZE))
                .line_height(rems(LINE_HEIGHT))
                .text_color((self.placeholder_ink)())
                .child(div().min_w_0().truncate().child(self.placeholder.clone()))
        });
        div()
            .relative()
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
            .children(placeholder)
            .child(
                Input::new(&self.state)
                    .appearance(false)
                    .bordered(false)
                    .text_size(px(theme::LABEL_SIZE))
                    .aria_label(self.placeholder.clone()),
            )
    }
}
