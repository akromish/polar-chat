use gpui::{
    Action, AnyElement, App, BoxShadow, ClickEvent, Div, ElementId, FocusHandle, Interactivity,
    MouseButton, Rgba, Role, SharedString, Stateful, StyleRefinement, Window, div, prelude::*, px,
};

use super::tooltip::tooltip;
use crate::theme;

const FOCUS_BORDER: f32 = 1.;
const FOCUS_BORDER_ON_ACCENT: f32 = 3.;
const FOCUS_ROOM: f32 = 4.;

fn border_within(color: Rgba, width: f32) -> BoxShadow {
    BoxShadow::new(px(0.), px(0.), color.into())
        .spread_radius(px(width))
        .inset()
}

pub struct Control {
    element: Stateful<Div>,
    hint: Option<Hint>,
}

struct Hint {
    words: SharedString,
    shortcut: Option<Box<dyn Action>>,
}

pub fn control(id: impl Into<ElementId>, role: Role, name: impl Into<SharedString>) -> Control {
    let element = div()
        .id(id)
        .role(role)
        .aria_label(name)
        .tab_index(0)
        .cursor_pointer()
        .on_any_mouse_down(|_, window, _| window.prevent_default());
    let control = Control {
        element,
        hint: None,
    };
    control.focus_border(|| vec![border_within(theme::accent(), FOCUS_BORDER)])
}

pub fn icon_control(
    id: impl Into<ElementId>,
    role: Role,
    name: impl Into<SharedString>,
) -> Control {
    let name = name.into();
    control(id, role, name.clone()).hint(name)
}

impl Control {
    #[expect(
        clippy::disallowed_methods,
        reason = "a control has a name and a role by the time it can be clicked"
    )]
    pub fn on_click(self, listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        Self {
            element: self.element.on_click(listener),
            ..self
        }
    }

    pub fn hint(self, words: impl Into<SharedString>) -> Self {
        self.hinted(words.into(), None)
    }

    pub fn without_hint(self) -> Self {
        Self { hint: None, ..self }
    }

    pub fn hint_with_shortcut(self, words: impl Into<SharedString>, action: impl Action) -> Self {
        self.hinted(words.into(), Some(Box::new(action)))
    }

    fn hinted(self, words: SharedString, shortcut: Option<Box<dyn Action>>) -> Self {
        Self {
            hint: Some(Hint { words, shortcut }),
            ..self
        }
    }

    fn focus_border(self, borders: impl FnOnce() -> Vec<BoxShadow>) -> Self {
        Self {
            element: self.element.focus_visible(|style| style.shadow(borders())),
            ..self
        }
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
        self.element.interactivity()
    }
}

impl StatefulInteractiveElement for Control {}

impl Styled for Control {
    fn style(&mut self) -> &mut StyleRefinement {
        self.element.style()
    }
}

impl ParentElement for Control {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.element.extend(elements);
    }
}

impl IntoElement for Control {
    type Element = Stateful<Div>;

    fn into_element(self) -> Self::Element {
        let Some(Hint { words, shortcut }) = self.hint else {
            return self.element;
        };
        self.element.child(
            div()
                .id(words.clone())
                .absolute()
                .inset_0()
                .tooltip(tooltip(words, shortcut)),
        )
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
