use std::rc::Rc;

use gpui::{
    AnyElement, App, Div, ElementId, FocusHandle, FontWeight, KeyDownEvent, MouseButton,
    SharedString, Window, div, prelude::*, px, relative,
};
use gpui_base::FocusTrapElement;

use super::{Icon, icon, title_bar_over_dialog};
use crate::theme;

pub fn keep_focus(id: impl Into<ElementId>, focus: &FocusHandle, dialog: Div) -> AnyElement {
    dialog.focus_trap(id, focus).into_any_element()
}

pub fn modal(
    title: impl Into<SharedString>,
    focus: &FocusHandle,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
    body: Div,
) -> AnyElement {
    let on_close = Rc::new(on_close);
    let header = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_between()
        .child(
            div()
                .text_xl()
                .font_weight(FontWeight::MEDIUM)
                .child(title.into()),
        )
        .child(
            div()
                .id("close-modal")
                .p_1p5()
                .rounded(px(theme::CONTROL_RADIUS))
                .cursor_pointer()
                .hover(|style| style.bg(theme::button()))
                .on_click({
                    let on_close = on_close.clone();
                    move |_, window, cx| on_close(window, cx)
                })
                .child(icon(Icon::Close).text_color(theme::muted())),
        );

    let panel = div()
        .w(relative(0.8))
        .h(relative(0.8))
        .max_w(px(860.))
        .max_h(px(640.))
        .flex()
        .flex_col()
        .gap_2()
        .px_8()
        .py_6()
        .rounded(px(theme::PANEL_RADIUS))
        .border_1()
        .border_color(theme::border())
        .bg(theme::background())
        .shadow_lg()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(header)
        .child(body.flex_1().min_h_0());

    let dialog = div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme::scrim())
        .text_color(theme::text())
        .occlude()
        .on_key_down({
            let on_close = on_close.clone();
            move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    on_close(window, cx);
                }
            }
        })
        .on_mouse_down(MouseButton::Left, move |_, window, cx| on_close(window, cx))
        .child(title_bar_over_dialog())
        .child(panel);
    keep_focus("modal", focus, dialog)
}
