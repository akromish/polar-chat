use gpui::{
    Action, Anchor, AnyView, App, AppContext as _, Bounds, Context, Div, ElementId, Modifiers,
    Pixels, Role, SharedString, Stateful, Window, anchored, deferred, div, prelude::*, px,
};

use crate::theme;

const BELOW_POINTER: f32 = 16.;
const EDGE_MARGIN: f32 = 8.;

struct Tooltip {
    label: SharedString,
    shortcut: Option<SharedString>,
}

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().pt(px(BELOW_POINTER)).child(
            bubble()
                .flex()
                .items_center()
                .gap_2()
                .child(self.label.clone())
                .children(
                    self.shortcut
                        .clone()
                        .map(|keys| div().text_color(theme::muted_on_text()).child(keys)),
                ),
        )
    }
}

fn bubble() -> Div {
    div()
        .px_2()
        .py_1()
        .rounded(px(theme::CONTROL_RADIUS))
        .bg(theme::text())
        .shadow_lg()
        .whitespace_nowrap()
        .text_size(px(theme::SMALL_SIZE))
        .text_color(theme::background())
}

pub fn word_hint(
    words: impl Into<SharedString>,
    problem: Option<SharedString>,
    over: Bounds<Pixels>,
) -> impl IntoElement {
    let hint = bubble()
        .text_size(px(theme::TEXT_SIZE))
        .child(words.into())
        .children(problem.map(|problem| {
            div()
                .text_size(px(theme::SMALL_SIZE))
                .text_color(theme::muted_on_text())
                .child(problem)
        }));
    let placed = anchored()
        .anchor(Anchor::BottomCenter)
        .attach(over, Anchor::TopCenter)
        .snap_to_window_with_margin(px(EDGE_MARGIN));
    deferred(placed.child(hint))
}

pub fn tooltip(
    label: SharedString,
    action: Option<Box<dyn Action>>,
) -> impl Fn(&mut Window, &mut App) -> AnyView {
    move |window, cx| {
        let label = label.clone();
        let shortcut = action
            .as_deref()
            .and_then(|action| shortcut(action, window));
        cx.new(|_| Tooltip { label, shortcut }).into()
    }
}

pub fn hinted_label(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    hint: impl Into<SharedString>,
) -> Stateful<Div> {
    let (label, hint) = (label.into(), hint.into());
    div()
        .id(id)
        .role(Role::Label)
        .aria_label(format!("{label}, {hint}"))
        .child(label)
        .tooltip(tooltip(hint, None))
}

pub fn shortcut_on_hover(group: &'static str, action: &dyn Action, window: &Window) -> Option<Div> {
    shortcut(action, window).map(|keys| {
        div()
            .flex_none()
            .ml_auto()
            .text_size(px(theme::SMALL_SIZE))
            .text_color(theme::sidebar_muted())
            .invisible()
            .group_hover(group, |hint| hint.visible())
            .child(keys)
    })
}

pub fn shortcut(action: &dyn Action, window: &Window) -> Option<SharedString> {
    let binding = window.highest_precedence_binding_for_action(action)?;
    let keys: Vec<String> = binding
        .keystrokes()
        .iter()
        .map(|keystroke| written(keystroke.modifiers(), keystroke.key()))
        .collect();
    Some(keys.join(" ").into())
}

fn written(modifiers: &Modifiers, key: &str) -> String {
    let symbols = [
        (modifiers.control, '\u{2303}'),
        (modifiers.alt, '\u{2325}'),
        (modifiers.shift, '\u{21e7}'),
        (modifiers.platform, '\u{2318}'),
    ];
    symbols
        .into_iter()
        .filter_map(|(held, symbol)| held.then_some(symbol))
        .chain(key.to_uppercase().chars())
        .collect()
}

#[cfg(test)]
mod tests {
    use gpui::Keystroke;

    use super::*;

    #[test]
    fn a_shortcut_is_written_in_the_order_macos_uses() {
        for (keys, expected) in [("cmd-n", "\u{2318}N"), ("cmd-shift-d", "\u{21e7}\u{2318}D")] {
            let keystroke = Keystroke::parse(keys).unwrap();
            assert_eq!(written(&keystroke.modifiers, &keystroke.key), expected);
        }
    }
}
