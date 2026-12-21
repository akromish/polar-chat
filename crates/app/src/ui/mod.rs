//! Shared pieces of UI, and the one place third-party widgets are used.
//!
//! Everything from the `gpui_component` library is wrapped here, behind types
//! this app owns. The rest of the app never names that library, so replacing
//! it means rewriting this module and nothing else. A test below keeps it
//! that way.

mod markdown;
mod text_input;

use gpui::{
    AnyView, App, AppContext as _, Div, ElementId, Entity, SharedString, Stateful, Window, div,
    prelude::*,
};
use gpui_component::theme::{Theme, ThemeMode};

pub use markdown::markdown;
pub use text_input::{TextInput, TextInputEvent};

use crate::theme;

/// Sets up the widget library. Call once, before any window opens.
pub fn init(cx: &mut App) {
    gpui_component::init(cx);
    Theme::change(ThemeMode::Dark, None, cx);

    // The library paints from its own theme. Point the colors its widgets
    // use at this app's palette, so that a table or a code block inside a
    // message belongs to the same window as everything around it.
    Theme::update(cx, |colors| {
        colors.background = theme::background().into();
        colors.foreground = theme::text().into();
        colors.muted = theme::surface().into();
        colors.muted_foreground = theme::muted().into();
        colors.border = theme::border().into();
        colors.accent = theme::button().into();
        colors.link = theme::accent().into();
        colors.link_hover = theme::accent().into();
        // The library fills a table's body with its popover color.
        colors.popover = theme::background().into();
        colors.table_head = theme::surface().into();
        colors.table_head_foreground = theme::muted().into();
        colors.table_hover = theme::hover().into();
        colors.mono_font_family = theme::MONO_FONT.into();
    });
}

/// Wraps a window's top view in the layer the widget library needs for
/// focus, menus and overlays.
pub fn window_root(
    view: impl Into<AnyView>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<gpui_component::Root> {
    cx.new(|cx| gpui_component::Root::new(view, window, cx))
}

/// A clickable button. Attach behavior with `.on_click(...)`.
pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .px_3()
        .py_1p5()
        .rounded_md()
        .bg(theme::button())
        .hover(|style| style.bg(theme::button_hover()))
        .cursor_pointer()
        .text_sm()
        .child(label.into())
}

/// A button that stays out of the way: plain text until hovered. For actions
/// that sit beside a list with a selection, where a filled button would read
/// as a second highlighted row.
pub fn quiet_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .px_3()
        .py_1p5()
        .rounded_md()
        .cursor_pointer()
        .text_sm()
        .text_color(theme::muted())
        .hover(|style| style.bg(theme::hover()).text_color(theme::text()))
        .child(label.into())
}

/// A strip reporting something that went wrong.
pub fn problem_banner(message: SharedString) -> Div {
    div()
        .px_4()
        .py_2()
        .border_t_1()
        .border_color(theme::border())
        .text_sm()
        .text_color(theme::danger())
        .child(message)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    fn rust_files(dir: &Path, found: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                rust_files(&path, found);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                found.push(path);
            }
        }
    }

    /// The widget library may only be named inside this module, so that
    /// swapping it out stays a change to one folder.
    #[test]
    fn third_party_widgets_stay_in_ui() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let ui = src.join("ui");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        assert!(files.len() > 3, "expected to find the app's sources");

        let library = ["gpui", "component"].join("_");
        let offenders: Vec<_> = files
            .iter()
            .filter(|path| !path.starts_with(&ui))
            .filter(|path| fs::read_to_string(path).unwrap().contains(&library))
            .collect();
        assert!(
            offenders.is_empty(),
            "{library} is used outside src/ui: {offenders:?}"
        );
    }
}
