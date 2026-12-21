use gpui::{ElementId, IntoElement, Rgba, SharedString};
use gpui_base::SelectableText;

pub fn selectable_text(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    selection: Rgba,
) -> impl IntoElement {
    SelectableText::new(id, text).selection_color(selection.into())
}
