//! What the home screen's composer and a thread's composer share: the frame
//! around the text field, and the small text controls in and under it.

use gpui::{Div, ElementId, Rgba, SharedString, Stateful, div, prelude::*};
use polar_core::PermissionMode;

use crate::theme;

/// The widest the composer and the column of messages above it get.
pub const CONTENT_WIDTH: f32 = 760.;

/// The box around a composer: the text field on top, and under it a row of
/// controls, pushed to the right.
pub fn frame<C: IntoElement>(
    input: impl IntoElement,
    controls: impl IntoIterator<Item = C>,
) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .rounded_xl()
        .border_1()
        .border_color(theme::border())
        .bg(theme::surface())
        .child(input)
        .child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap_1()
                .children(controls),
        )
}

/// A setting shown as plain text, which a click changes. Attach the change
/// with `.on_click(...)`.
pub fn option(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    color: Rgba,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .px_2()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .text_sm()
        .text_color(color)
        .hover(|style| style.bg(theme::button()))
        .child(label.into())
}

/// A setting with nothing to change it to: the same text, not clickable.
pub fn fixed_option(label: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .px_2()
        .py_1()
        .text_sm()
        .text_color(theme::muted())
        .child(label.into())
}

/// The permission mode, as an [`option`]. Full access is drawn as a warning.
pub fn permission_mode_option(mode: PermissionMode) -> Stateful<Div> {
    let (label, color) = match mode {
        PermissionMode::Ask => ("Ask first", theme::muted()),
        PermissionMode::AcceptEdits => ("Accept edits", theme::muted()),
        PermissionMode::Plan => ("Plan only", theme::muted()),
        PermissionMode::FullAccess => ("Full access", theme::danger()),
    };
    option("permission-mode", label, color)
}
