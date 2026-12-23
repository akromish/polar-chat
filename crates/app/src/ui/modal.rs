use std::rc::Rc;

use gpui::{
    AnyElement, App, Div, FocusHandle, FontWeight, KeyDownEvent, MouseButton, Role, SharedString,
    Window, div, prelude::*, px, relative,
};
use gpui_base::FocusTrapElement;

use super::{Icon, icon, icon_control, title_bar_over_dialog};
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelHeight {
    Usual,
    Tall,
}

pub fn keep_focus(
    id: &'static str,
    role: Role,
    name: impl Into<SharedString>,
    focus: &FocusHandle,
    menu_open: bool,
    dialog: Div,
) -> impl StatefulInteractiveElement + IntoElement {
    dialog
        .id(id)
        .role(role)
        .aria_label(name)
        .when(!menu_open, |dialog| {
            dialog.a11y_synthetic_children(|dialog| dialog.parent_node().set_modal())
        })
        .focus_trap(id, focus)
}

pub fn modal(
    title: impl Into<SharedString>,
    focus: &FocusHandle,
    menu_open: bool,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
    body: Div,
) -> AnyElement {
    let title = title.into();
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
                .child(title.clone()),
        )
        .child(
            icon_control("close-modal", Role::Button, "Close")
                .p_1p5()
                .rounded(px(theme::CONTROL_RADIUS))
                .hover(|style| style.bg(theme::button()))
                .on_click({
                    let on_close = on_close.clone();
                    move |_, window, cx| on_close(window, cx)
                })
                .child(icon(Icon::Close).text_color(theme::muted())),
        );

    let content = div()
        .flex()
        .flex_col()
        .gap_2()
        .px_8()
        .py_6()
        .child(header)
        .child(body.flex_1().min_h_0());
    modal_frame(
        title,
        focus,
        menu_open,
        PanelHeight::Usual,
        move |window, cx| on_close(window, cx),
        content,
    )
}

pub fn modal_frame(
    name: impl Into<SharedString>,
    focus: &FocusHandle,
    menu_open: bool,
    height: PanelHeight,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
    content: Div,
) -> AnyElement {
    let on_close = Rc::new(on_close);
    let panel = content
        .w(relative(0.8))
        .max_w(px(860.))
        .map(|panel| match height {
            PanelHeight::Usual => panel.h(relative(0.8)).max_h(px(640.)),
            PanelHeight::Tall => panel.h(relative(0.9)),
        })
        .rounded(px(theme::PANEL_RADIUS))
        .border_1()
        .border_color(theme::border())
        .bg(theme::background())
        .shadow_lg()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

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
        .on_mouse_down(MouseButton::Left, {
            let on_close = on_close.clone();
            move |_, window, cx| on_close(window, cx)
        })
        .child(title_bar_over_dialog(move |window, cx| {
            on_close(window, cx)
        }))
        .child(panel);
    keep_focus("modal", Role::Dialog, name, focus, menu_open, dialog).into_any_element()
}
