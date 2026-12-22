use gpui::{
    AnyElement, App, BoxShadow, ClickEvent, Context, Div, ElementId, FocusHandle, Interactivity,
    MouseButton, Rgba, Role, SharedString, Stateful, StyleRefinement, Window, div, prelude::*, px,
};

use crate::theme;

const FOCUS_BORDER: f32 = 1.;
const FOCUS_BORDER_ON_ACCENT: f32 = 3.;
const FOCUS_ROOM: f32 = 4.;

fn border_within(color: Rgba, width: f32) -> BoxShadow {
    BoxShadow::new(px(0.), px(0.), color.into())
        .spread_radius(px(width))
        .inset()
}

pub struct Control(Stateful<Div>);

pub fn control(id: impl Into<ElementId>, role: Role, name: impl Into<SharedString>) -> Control {
    let element = div()
        .id(id)
        .role(role)
        .aria_label(name)
        .tab_index(0)
        .cursor_pointer()
        .on_any_mouse_down(|_, window, _| window.prevent_default());
    Control(element).focus_border(|| vec![border_within(theme::accent(), FOCUS_BORDER)])
}

pub fn icon_control(
    id: impl Into<ElementId>,
    role: Role,
    name: impl Into<SharedString>,
) -> Control {
    let name = name.into();
    control(id, role, name.clone())
        .tooltip(move |_, cx| cx.new(|_| Tooltip { name: name.clone() }).into())
}

impl Control {
    #[expect(
        clippy::disallowed_methods,
        reason = "a control has a name and a role by the time it can be clicked"
    )]
    pub fn on_click(self, listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        Self(self.0.on_click(listener))
    }

    fn focus_border(self, borders: impl FnOnce() -> Vec<BoxShadow>) -> Self {
        Self(self.0.focus_visible(|style| style.shadow(borders())))
    }

    pub fn on_sidebar(self) -> Self {
        self.focus_border(|| vec![border_within(theme::sidebar_accent(), FOCUS_BORDER)])
    }

    pub fn on_accent(self) -> Self {
        self.focus_border(|| {
            vec![
                border_within(theme::background(), FOCUS_BORDER_ON_ACCENT),
                border_within(theme::accent(), FOCUS_BORDER),
            ]
        })
    }

    pub fn with_room_for_focus(self) -> Self {
        self.mx(px(-FOCUS_ROOM)).px(px(FOCUS_ROOM))
    }

    pub fn covering(self) -> Self {
        self.absolute().inset_0()
    }

    pub fn reached_by_arrows(self) -> Self {
        self.tab_stop(false)
    }

    pub fn unavailable(self) -> Self {
        self.tab_stop(false)
            .cursor_default()
            .a11y_synthetic_children(|control| control.parent_node().set_disabled())
    }
}

impl InteractiveElement for Control {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.0.interactivity()
    }
}

impl StatefulInteractiveElement for Control {}

impl Styled for Control {
    fn style(&mut self) -> &mut StyleRefinement {
        self.0.style()
    }
}

impl ParentElement for Control {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.0.extend(elements);
    }
}

impl IntoElement for Control {
    type Element = Stateful<Div>;

    fn into_element(self) -> Self::Element {
        self.0
    }
}

struct Tooltip {
    name: SharedString,
}

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(theme::border())
            .bg(theme::surface())
            .shadow_md()
            .text_size(px(theme::SMALL_SIZE))
            .text_color(theme::text())
            .child(self.name.clone())
    }
}

pub fn pane(
    id: impl Into<ElementId>,
    role: Role,
    name: impl Into<SharedString>,
    focus: &FocusHandle,
) -> Stateful<Div> {
    let pressed = focus.clone();
    div()
        .id(id)
        .role(role)
        .aria_label(name)
        .track_focus(focus)
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            if !pressed.contains_focused(window, cx) {
                window.focus(&pressed, cx);
            }
        })
}
