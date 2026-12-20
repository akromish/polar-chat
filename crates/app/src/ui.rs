//! Small shared pieces of UI.

use gpui::{Div, ElementId, SharedString, Stateful, div, prelude::*};

use crate::theme;

/// A clickable button. Attach behavior with `.on_click(...)`.
pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .px_3()
        .py_1p5()
        .rounded_md()
        .bg(theme::button())
        .hover(|style| style.bg(theme::button_hover()))
        .cursor_pointer()
        .text_sm()
        .child(label.into())
}

/// A strip reporting something that went wrong.
pub fn problem_banner(message: SharedString) -> Div {
    div()
        .px_4()
        .py_2()
        .border_t_1()
        .border_color(theme::border())
        .text_sm()
        .text_color(theme::danger())
        .child(message)
}
