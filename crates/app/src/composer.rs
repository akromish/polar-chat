use gpui::{
    App, ClickEvent, Div, DragMoveEvent, ElementId, Entity, ExternalPaths, InputEvent,
    MouseDownEvent, Rgba, Role, SharedString, Svg, Window, div, prelude::*, px,
};
use polar_core::{Effort, FollowUp, PermissionMode};

use crate::message_input::MessageInput;
use crate::theme;
use crate::ui::{
    Choice, Control, ICON_BUTTON_SIZE, Icon, Placement, button, control, icon, icon_button,
    icon_switch, menu, popup,
};

const COMPOSER_WIDTH: f32 = 768.;

const COMPOSER_GUTTER: f32 = 12.;

const COLUMN_INSET: f32 = 20.;

const FRAME_PADDING: f32 = 7.;

const ONE_LINE_PADDING: f32 = 3.;

const FRAME_BORDER: f32 = 1.;

const FRAME_GAP: f32 = 4.;

const ROUND_BUTTON_SIZE: f32 = 2. * theme::TEXT_SIZE;

const OTHER_WAY_WIDTH: f32 = 60.;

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

fn one_line_room(composer_width: f32, switches: usize, actions: &[Action]) -> f32 {
    let switches = switches as f32 * (ICON_BUTTON_SIZE + FRAME_GAP);
    let actions: f32 = actions.iter().map(|action| action.width + FRAME_GAP).sum();
    room_in_frame(composer_width) - switches - actions
}

pub struct Action {
    control: Control,
    width: f32,
}

impl Action {
    pub fn round(control: Control) -> Self {
        Self {
            control,
            width: ROUND_BUTTON_SIZE,
        }
    }

    pub fn other_way(follow_up: FollowUp) -> Self {
        let (label, means) = match follow_up {
            FollowUp::Steer => ("Steer", "Add to this turn"),
            FollowUp::Queue => ("Queue", "Send after this turn"),
        };
        let control = button("other-way", label)
            .hint(format!("{means}  \u{2318}\u{21a9}"))
            .flex_none()
            .w(px(OTHER_WAY_WIDTH))
            .h(px(ROUND_BUTTON_SIZE))
            .px_0()
            .py_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full();
        Self {
            control,
            width: OTHER_WAY_WIDTH,
        }
    }

    pub fn on_click(self, listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        Self {
            control: self.control.on_click(listener),
            ..self
        }
    }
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

pub fn frame(
    input: &Entity<MessageInput>,
    actions: Vec<Action>,
    folds_within: Option<f32>,
    window: &Window,
    cx: &App,
) -> Div {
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
        let room = one_line_room(width, switches, &actions);
        writing.fits_one_line(px(room), window, cx)
    });
    let controls = actions.into_iter().map(|action| action.control);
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

pub fn level_label(level: Option<Effort>) -> &'static str {
    level.map_or("Auto", effort_label)
}

pub fn level_name(level: Option<Effort>) -> &'static str {
    level.map_or("Left to the model", effort_name)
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

pub fn permission_icon(mode: PermissionMode) -> Svg {
    let glyph = match mode {
        PermissionMode::Ask => Icon::Question,
        PermissionMode::AcceptEdits => Icon::Pencil,
        PermissionMode::Auto => Icon::Shield,
        PermissionMode::Plan => Icon::Steps,
        PermissionMode::FullAccess => Icon::Unlock,
    };
    icon(glyph)
        .size(px(theme::COMPACT_ICON_SIZE))
        .text_color(theme::muted())
}

pub fn permission_choice(mode: PermissionMode, still_asks: Option<&str>) -> Choice {
    let is_full = mode == PermissionMode::FullAccess;
    let still_asks = still_asks.filter(|_| is_full);
    let means = std::iter::once(permission_description(mode)).chain(still_asks);
    let lead = permission_icon(mode).when(is_full, |lock| lock.text_color(theme::danger()));
    Choice::new(mode.label())
        .description(means.collect::<Vec<_>>().join(" "))
        .lead(Some(lead))
        .danger(is_full)
}

pub struct Permissions<'a> {
    pub current: PermissionMode,
    pub choices: Vec<PermissionMode>,
    pub still_asks: Option<&'a str>,
}

pub fn permission_picker(
    permissions: Permissions,
    open: bool,
    window: &Window,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_pick: impl Fn(&PermissionMode, &mut Window, &mut App) + 'static,
    on_dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let Permissions {
        current,
        choices,
        still_asks,
    } = permissions;
    let trigger = picker(
        "permission-mode",
        PERMISSION_MODE,
        Some(permission_icon(current)),
        current.label(),
        None,
        theme::muted(),
    )
    .on_click(on_toggle);

    div().relative().child(trigger).when(open, |wrapper| {
        let rows = choices
            .iter()
            .map(|mode| permission_choice(*mode, still_asks).selected(*mode == current))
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
