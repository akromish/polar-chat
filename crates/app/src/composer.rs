use gpui::{
    App, ClickEvent, Div, ElementId, MouseDownEvent, Rgba, SharedString, Stateful, Window, div,
    prelude::*, px, relative,
};
use polar_core::{Effort, PermissionMode};

use crate::theme;
use crate::ui::{Choice, Icon, Placement, icon, menu, popup, working};

pub const CONTENT_WIDTH: f32 = 760.;

const COLUMN_SHARE: f32 = 0.9;

pub fn column() -> Div {
    div()
        .w(relative(COLUMN_SHARE))
        .max_w(px(CONTENT_WIDTH))
        .px_6()
}

pub const HOME_WIDTH: f32 = 570.;

pub fn frame<C: IntoElement>(
    input: impl IntoElement,
    status: Option<impl IntoElement>,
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
                .gap_1()
                .min_h_8()
                .child(div().flex_1().min_w_0().children(status))
                .children(controls),
        )
}

pub fn working_status() -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .pl_2p5()
        .text_sm()
        .text_color(theme::muted())
        .child(working().text_color(theme::muted()))
        .child(RESPONDING)
}

pub const RESPONDING: &str = "Responding\u{2026}";

pub fn picker(
    id: impl Into<ElementId>,
    lead: Option<impl IntoElement>,
    label: impl Into<SharedString>,
    detail: Option<SharedString>,
    color: Rgba,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .flex()
        .items_center()
        .gap_1p5()
        .px_2()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .text_sm()
        .text_color(color)
        .hover(|style| style.bg(theme::button()))
        .children(lead.map(IntoElement::into_any_element))
        .child(label.into())
        .children(detail.map(|detail| div().text_color(theme::muted()).child(detail)))
        .child(icon(Icon::ChevronDown).size_3().text_color(theme::muted()))
}

pub fn effort_label(effort: Effort) -> &'static str {
    match effort {
        Effort::Low => "Low",
        Effort::Medium => "Med",
        Effort::High => "High",
        Effort::ExtraHigh => "Xhigh",
        Effort::Max => "Max",
    }
}

fn permission_label(mode: PermissionMode) -> &'static str {
    match mode {
        PermissionMode::Ask => "Ask for approval",
        PermissionMode::AcceptEdits => "Accept edits",
        PermissionMode::Auto => "Approve for me",
        PermissionMode::Plan => "Plan only",
        PermissionMode::FullAccess => "Full access",
    }
}

fn permission_description(mode: PermissionMode) -> &'static str {
    match mode {
        PermissionMode::Ask => "Asks before changing files or running commands.",
        PermissionMode::AcceptEdits => "Changes files on its own. Asks before running commands.",
        PermissionMode::Auto => "Decides for you what is safe to run. Asks about the rest.",
        PermissionMode::Plan => "Looks and plans. Changes nothing.",
        PermissionMode::FullAccess => "Does everything without asking.",
    }
}

pub fn permission_picker(
    current: PermissionMode,
    choices: Vec<PermissionMode>,
    open: bool,
    window: &Window,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_pick: impl Fn(&PermissionMode, &mut Window, &mut App) + 'static,
    on_dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let trigger = picker(
        "permission-mode",
        None::<Div>,
        permission_label(current),
        None,
        theme::muted(),
    )
    .on_click(on_toggle);

    div().relative().child(trigger).when(open, |wrapper| {
        let rows = choices
            .iter()
            .map(|mode| {
                Choice::new(permission_label(*mode))
                    .description(permission_description(*mode))
                    .selected(*mode == current)
                    .danger(*mode == PermissionMode::FullAccess)
            })
            .collect();
        let list = menu(Some("Permission mode"), rows, move |index, window, cx| {
            if let Some(mode) = choices.get(*index) {
                on_pick(mode, window, cx);
            }
        });
        wrapper.child(popup(Placement::AboveRight, list, window, on_dismiss))
    })
}
