use gpui::{
    AnyElement, App, ClickEvent, Div, DragMoveEvent, ElementId, Entity, ExternalPaths, InputEvent,
    MouseDownEvent, Rgba, Role, SharedString, Window, div, prelude::*, px,
};
use polar_core::{Effort, PermissionMode};

use crate::message_input::MessageInput;
use crate::theme;
use crate::ui::{
    Choice, Control, ICON_BUTTON_SIZE, Icon, Placement, control, icon, icon_button, icon_switch,
    menu, popup,
};

const COMPOSER_WIDTH: f32 = 768.;

const COMPOSER_GUTTER: f32 = 12.;

const COLUMN_INSET: f32 = 20.;

const FRAME_PADDING: f32 = 7.;

const ONE_LINE_PADDING: f32 = 3.;

const FRAME_BORDER: f32 = 1.;

const FRAME_GAP: f32 = 4.;

const ROUND_BUTTON_SIZE: f32 = 2. * theme::TEXT_SIZE;

fn centered(gutter: f32) -> Div {
    div()
        .w_full()
        .max_w(px(COMPOSER_WIDTH + 2. * COMPOSER_GUTTER))
        .px(px(gutter))
}

pub fn column() -> Div {
    centered(COMPOSER_GUTTER + COLUMN_INSET)
}

pub fn composer_column() -> Div {
    centered(COMPOSER_GUTTER)
}

pub fn composer_room(page_width: f32) -> f32 {
    (page_width - 2. * COMPOSER_GUTTER).min(COMPOSER_WIDTH)
}

pub fn column_room(page_width: f32) -> f32 {
    composer_room(page_width) - 2. * COLUMN_INSET
}

fn room_in_frame(composer_width: f32) -> f32 {
    composer_width - 2. * (FRAME_BORDER + FRAME_PADDING)
}

fn one_line_room(composer_width: f32, switches: usize, controls: usize) -> f32 {
    let switches = switches as f32 * (ICON_BUTTON_SIZE + FRAME_GAP);
    let controls = controls as f32 * (ROUND_BUTTON_SIZE + FRAME_GAP);
    room_in_frame(composer_width) - switches - controls
}

pub const HOME_WIDTH: f32 = 570.;

const DROP_ZONE: &str = "drop-zone";

const DROP_HINT: &str = "Drop to attach";

const PERMISSION_MODE: &str = "Permission mode";

pub fn drop_zone(area: Div, input: &Entity<MessageInput>) -> Div {
    let input = input.clone();
    area.group(DROP_ZONE)
        .on_drag_move(|dragged: &DragMoveEvent<ExternalPaths>, window, cx| {
            if window.last_input_was_keyboard() {
                let pointer = dragged.event.clone();
                window.defer(cx, move |window, cx| {
                    window.dispatch_event(pointer.to_platform_input(), cx);
                });
            }
        })
        .on_drop(move |dropped: &ExternalPaths, window, cx| {
            input.update(cx, |input, cx| {
                input.attach_paths(dropped.paths(), window, cx)
            });
        })
}

pub fn frame<C: IntoElement>(
    input: &Entity<MessageInput>,
    controls: impl IntoIterator<Item = C>,
    folds_within: Option<f32>,
    window: &Window,
    cx: &App,
) -> Div {
    let controls: Vec<AnyElement> = controls
        .into_iter()
        .map(IntoElement::into_any_element)
        .collect();
    let writing = input.read(cx);
    let dictate = writing.offers_dictation(cx).then(|| {
        let dictating = writing.is_dictating();
        let hint = match dictating {
            true => "Finish dictating",
            false => "Dictate",
        };
        icon_switch("dictate", Icon::Microphone, "Dictate", dictating)
            .hint_with_shortcut(hint, crate::ToggleDictation)
            .on_hover({
                let input = input.clone();
                move |hovered, _, cx| {
                    if *hovered {
                        input.read(cx).prepare_dictation(cx);
                    }
                }
            })
            .on_click({
                let input = input.clone();
                move |_, window, cx| {
                    input.update(cx, |input, cx| input.toggle_dictation(window, cx));
                }
            })
    });
    let attach = icon_button("attach", Icon::Paperclip, "Attach files").on_click({
        let input = input.clone();
        move |_, window, cx| input.update(cx, |input, cx| input.choose_files(window, cx))
    });
    let one_line = folds_within.filter(|&width| {
        let switches = 1 + usize::from(dictate.is_some());
        let room = one_line_room(width, switches, controls.len());
        writing.fits_one_line(px(room), window, cx)
    });
    let hint = div()
        .group("drop-hint")
        .invisible()
        .text_size(px(theme::LABEL_SIZE))
        .text_color(theme::accent())
        .group_drag_over::<ExternalPaths>(DROP_ZONE, |hint| hint.visible())
        .child(DROP_HINT);
    let frame = div()
        .group("composer")
        .flex()
        .gap(px(FRAME_GAP))
        .px(px(FRAME_PADDING))
        .rounded(px(theme::PANEL_RADIUS))
        .border_1()
        .border_color(theme::border())
        .bg(theme::surface())
        .group_drag_over::<ExternalPaths>(DROP_ZONE, |frame| frame.border_color(theme::accent()));
    if let Some(width) = one_line {
        return frame
            .items_center()
            .py(px(ONE_LINE_PADDING))
            .child(attach)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .child(div().w(px(room_in_frame(width))).child(input.clone()))
                    .child(
                        hint.absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .bg(theme::surface()),
                    ),
            )
            .children(dictate)
            .children(controls);
    }
    frame
        .flex_col()
        .py(px(FRAME_PADDING))
        .child(input.clone())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(FRAME_GAP))
                .min_h_8()
                .child(attach)
                .child(hint.flex_1())
                .children(dictate)
                .children(controls),
        )
}

pub fn picker(
    id: impl Into<ElementId>,
    name: &'static str,
    lead: Option<impl IntoElement>,
    label: impl Into<SharedString>,
    detail: Option<SharedString>,
    color: Rgba,
) -> Control {
    let label = label.into();
    let current = match &detail {
        Some(detail) => format!("{label}, {detail}").into(),
        None => label.clone(),
    };
    control(id, Role::ComboBox, name)
        .aria_value(current)
        .flex_none()
        .flex()
        .items_center()
        .gap_1p5()
        .px_2()
        .py_1()
        .rounded(px(theme::CONTROL_RADIUS))
        .text_size(px(theme::LABEL_SIZE))
        .text_color(color)
        .hover(|style| style.bg(theme::button()))
        .children(lead.map(IntoElement::into_any_element))
        .child(div().min_w_0().truncate().child(label))
        .children(detail.map(|detail| div().text_color(theme::muted()).child(detail)))
        .child(
            icon(Icon::ChevronDown)
                .size(px(theme::SMALL_ICON_SIZE))
                .text_color(theme::muted()),
        )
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

pub fn effort_name(effort: Effort) -> &'static str {
    match effort {
        Effort::Low => "Low",
        Effort::Medium => "Medium",
        Effort::High => "High",
        Effort::ExtraHigh => "Extra high",
        Effort::Max => "Max",
    }
}

pub fn permission_label(mode: PermissionMode) -> &'static str {
    match mode {
        PermissionMode::Ask => "Ask for approval",
        PermissionMode::AcceptEdits => "Accept edits",
        PermissionMode::Auto => "Approve for me",
        PermissionMode::Plan => "Plan only",
        PermissionMode::FullAccess => "Full access",
    }
}

pub fn permission_description(mode: PermissionMode) -> &'static str {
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
        PERMISSION_MODE,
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
        let list = menu(
            PERMISSION_MODE,
            Some(PERMISSION_MODE),
            rows,
            move |index, window, cx| {
                if let Some(mode) = choices.get(*index) {
                    on_pick(mode, window, cx);
                }
            },
        );
        wrapper.child(popup(Placement::AboveRight, list, window, on_dismiss))
    })
}
