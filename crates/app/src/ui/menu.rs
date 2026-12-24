use std::rc::Rc;

use gpui::{
    Anchor, AnyElement, App, Div, ElementId, MouseDownEvent, Pixels, Point, Role, SharedString,
    Stateful, Toggled, Window, anchored, deferred, div, point, prelude::*, px,
};

use super::{Control, check_slot, control};
use crate::theme;

pub struct Choice {
    label: SharedString,
    description: Option<SharedString>,
    lead: Option<AnyElement>,
    badge: Option<SharedString>,
    selected: bool,
    danger: bool,
    depth: usize,
}

impl Choice {
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            description: None,
            lead: None,
            badge: None,
            selected: false,
            danger: false,
            depth: 0,
        }
    }

    pub fn badge(mut self, badge: Option<impl Into<SharedString>>) -> Self {
        self.badge = badge.map(Into::into);
        self
    }

    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn lead(mut self, lead: Option<impl IntoElement>) -> Self {
        self.lead = lead.map(IntoElement::into_any_element);
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn depth(mut self, depth: usize) -> Self {
        self.depth = depth;
        self
    }

    pub fn danger(mut self, danger: bool) -> Self {
        self.danger = danger;
        self
    }
}

fn choice_row(id: impl Into<ElementId>, choice: Choice, exclusive: bool) -> Control {
    let label_color = match choice.danger {
        true => theme::danger(),
        false => theme::text(),
    };
    let name = match &choice.badge {
        Some(badge) => format!("{}, {badge}", choice.label).into(),
        None => choice.label.clone(),
    };
    let role = match exclusive {
        true => Role::MenuItemRadio,
        false => Role::MenuItem,
    };
    control(id, role, name)
        .when(exclusive, |row| {
            row.aria_toggled(Toggled::from(choice.selected))
        })
        .when_some(choice.description.clone(), |row, description| {
            row.aria_description(description)
        })
        .flex()
        .items_center()
        .gap_3()
        .px_2p5()
        .py_1()
        .rounded(px(theme::CONTROL_RADIUS))
        .text_size(px(theme::LABEL_SIZE))
        .hover(|style| style.bg(theme::button()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .pl(px(DEPTH_INDENT * choice.depth as f32))
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_color(label_color)
                        .children(choice.lead)
                        .child(choice.label)
                        .children(choice.badge.map(|badge| {
                            div()
                                .flex_none()
                                .text_size(px(theme::SMALL_SIZE))
                                .text_color(theme::aurora())
                                .child(badge)
                        })),
                )
                .children(choice.description.map(|description| {
                    div()
                        .text_size(px(theme::SMALL_SIZE))
                        .text_color(theme::muted())
                        .child(description)
                })),
        )
        .child(check_slot(choice.selected))
}

const DEPTH_INDENT: f32 = 12.;

const MENU_MAX_HEIGHT: f32 = 320.;

pub fn menu(
    name: &'static str,
    title: Option<&'static str>,
    choices: Vec<Choice>,
    on_pick: impl Fn(&usize, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let on_pick = Rc::new(on_pick);
    let exclusive = choices.iter().any(|choice| choice.selected);
    let rows = choices.into_iter().enumerate().map(|(index, choice)| {
        let on_pick = on_pick.clone();
        choice_row(("choice", index), choice, exclusive)
            .on_click(move |_, window, cx| on_pick(&index, window, cx))
    });

    div()
        .id("menu")
        .role(Role::Menu)
        .aria_label(name)
        .flex()
        .flex_col()
        .min_w(px(200.))
        .max_w(px(300.))
        .p_1()
        .rounded(px(theme::PANEL_RADIUS))
        .border_1()
        .border_color(theme::border())
        .bg(theme::surface())
        .shadow_lg()
        .text_color(theme::text())
        .children(title.map(|title| {
            div()
                .px_2p5()
                .pt_1p5()
                .pb_1()
                .text_size(px(theme::SMALL_SIZE))
                .text_color(theme::muted())
                .child(title)
        }))
        .child(
            div()
                .id("choices")
                .min_h_0()
                .max_h(px(MENU_MAX_HEIGHT))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .children(rows.map(Styled::flex_none)),
        )
}

#[derive(Clone, Copy)]
pub enum Placement {
    AboveLeft,
    AboveRight,
    BelowRight,
    Pointer(Point<Pixels>),
}

pub fn popup(
    placement: Placement,
    content: impl IntoElement,
    window: &Window,
    on_dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> Div {
    const GAP: f32 = 6.;
    let viewport = window.viewport_size();
    let catcher = div()
        .w(viewport.width)
        .h(viewport.height)
        .occlude()
        .on_any_mouse_down(on_dismiss);
    let (holder, anchor, content) = match placement {
        Placement::AboveLeft => (
            div().top_0().left_0(),
            Anchor::BottomLeft,
            div().pb(px(GAP)).child(content),
        ),
        Placement::AboveRight => (
            div().top_0().right_0(),
            Anchor::BottomRight,
            div().pb(px(GAP)).child(content),
        ),
        Placement::BelowRight => (
            div().bottom_0().right_0(),
            Anchor::TopRight,
            div().pt(px(GAP)).child(content),
        ),
        Placement::Pointer(_) => (div(), Anchor::TopLeft, div().child(content)),
    };
    let placed = anchored().anchor(anchor).snap_to_window_with_margin(px(8.));
    let placed = match placement {
        Placement::Pointer(position) => placed.position(position),
        _ => placed,
    };
    holder
        .absolute()
        .child(deferred(anchored().position(point(px(0.), px(0.))).child(catcher)).with_priority(1))
        .child(deferred(placed.child(content.occlude())).with_priority(2))
}
