use gpui::{
    AnyElement, App, ElementId, IntoElement, Pixels, RenderOnce, ScrollHandle, Window, div,
    prelude::*,
};
use gpui_base::{Scrollbar, ScrollbarMode};

#[derive(IntoElement)]
pub struct ScrollBox {
    id: ElementId,
    max_height: Pixels,
    body: AnyElement,
}

pub fn scroll_box(
    id: impl Into<ElementId>,
    max_height: Pixels,
    body: impl IntoElement,
) -> ScrollBox {
    ScrollBox {
        id: id.into(),
        max_height,
        body: body.into_any_element(),
    }
}

impl RenderOnce for ScrollBox {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let handle = window
            .use_keyed_state(self.id.clone(), cx, |_, _| ScrollHandle::default())
            .read(cx)
            .clone();
        let scrolled = handle.clone();
        div()
            .relative()
            .on_scroll(move |_, _, cx| {
                if scrolled.max_offset().y > Pixels::ZERO {
                    cx.stop_propagation();
                }
            })
            .child(
                div()
                    .id((self.id.clone(), "area"))
                    .max_h(self.max_height)
                    .overflow_y_scroll()
                    .track_scroll(&handle)
                    .child(self.body),
            )
            .child(
                div().absolute().inset_0().child(
                    Scrollbar::vertical(&handle)
                        .id((self.id, "bar"))
                        .mode(ScrollbarMode::Always),
                ),
            )
    }
}
