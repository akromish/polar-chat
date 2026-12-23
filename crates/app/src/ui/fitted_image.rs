use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    Action, AnyElement, App, Corners, Div, ElementId, FocusHandle, ImgResourceLoader, IntoElement,
    KeyDownEvent, MouseButton, ObjectFit, RenderImage, RenderOnce, Resource, Rgba, Role,
    SharedString, Window, canvas, div, img, prelude::*, px,
};

use super::{
    ICON_BUTTON_SIZE, Icon, TITLE_BAR_HEIGHT, control, icon, icon_control, keep_focus,
    title_bar_over_dialog,
};
use crate::theme;

const SMALLEST_TRIMMED: f32 = 8.;
const FULL_IMAGE_MARGIN: f32 = TITLE_BAR_HEIGHT;

#[derive(Debug, Clone, PartialEq, Action)]
#[action(namespace = images, no_json)]
pub struct ShowImage {
    pub name: SharedString,
    pub path: PathBuf,
}

#[derive(IntoElement)]
pub struct FittedImage {
    path: PathBuf,
    name: SharedString,
    max: (f32, f32),
    enlarged: bool,
    ink: Rgba,
}

impl RenderOnce for FittedImage {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let source = Resource::Path(self.path.clone().into());
        let decoded = match window.use_asset::<ImgResourceLoader>(&source, cx) {
            Some(Ok(decoded)) => decoded,
            Some(Err(_)) => {
                return div()
                    .text_color(self.ink)
                    .child(self.name)
                    .into_any_element();
            }
            None => return div().into_any_element(),
        };
        let size = decoded.size(0);
        let size = (size.width.0 as f32, size.height.0 as f32);
        let (width, height) = match self.enlarged {
            true => fill(size, self.max),
            false => fit(size, self.max),
        };
        if width > size.0 {
            return enlarged(decoded, size, (width, height)).into_any_element();
        }
        img(self.path)
            .w(px(width))
            .h(px(height))
            .object_fit(ObjectFit::Fill)
            .rounded(px(theme::CARD_RADIUS))
            .into_any_element()
    }
}

fn enlarged(decoded: Arc<RenderImage>, size: (f32, f32), shown: (f32, f32)) -> impl IntoElement {
    let source_pixel = shown.0 / size.0;
    let edge = match size.0.min(size.1) > SMALLEST_TRIMMED {
        true => source_pixel,
        false => 0.,
    };
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let whole = bounds.dilate(px(edge));
            let corners = Corners::all(px(theme::CARD_RADIUS));
            if let Err(error) = window.paint_image(bounds, whole, corners, decoded, 0, false) {
                eprintln!("An image could not be drawn: {error:#}");
            }
        },
    )
    .w(px(shown.0))
    .h(px(shown.1))
}

pub fn open_image(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    path: PathBuf,
    max: (f32, f32),
) -> Div {
    let name = name.into();
    let shown = ShowImage {
        name: name.clone(),
        path: path.clone(),
    };
    let open = control(id, Role::Button, format!("Open {name}"))
        .covering()
        .rounded(px(theme::CARD_RADIUS))
        .border_1()
        .border_color(gpui::transparent_black())
        .hover(|style| {
            style
                .bg(theme::image_highlight())
                .border_color(theme::muted())
        })
        .on_click(move |_, window, cx| {
            window.dispatch_action(Box::new(shown.clone()), cx);
        });
    div()
        .relative()
        .flex_none()
        .child(FittedImage {
            path,
            name,
            max,
            enlarged: false,
            ink: theme::muted(),
        })
        .child(open)
}

pub fn full_image(
    image: ShowImage,
    focus: &FocusHandle,
    window: &Window,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let ShowImage { name, path } = image;
    let on_close = Rc::new(on_close);
    let room = window.viewport_size();
    let max = (
        (f32::from(room.width) - 2. * FULL_IMAGE_MARGIN).max(1.),
        (f32::from(room.height) - 2. * FULL_IMAGE_MARGIN).max(1.),
    );
    let close = icon_control("close-image", Role::Button, "Close")
        .absolute()
        .top(px((TITLE_BAR_HEIGHT - ICON_BUTTON_SIZE) / 2.))
        .right(px((TITLE_BAR_HEIGHT - ICON_BUTTON_SIZE) / 2.))
        .size(px(ICON_BUTTON_SIZE))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(theme::CONTROL_RADIUS))
        .occlude()
        .hover(|style| style.bg(theme::on_image_scrim_hover()))
        .on_click({
            let on_close = on_close.clone();
            move |_, window, cx| on_close(window, cx)
        })
        .child(icon(Icon::Close).text_color(theme::on_image_scrim()));
    let dialog = div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(theme::image_scrim())
        .text_size(px(theme::TEXT_SIZE))
        .occlude()
        .on_key_down({
            let on_close = on_close.clone();
            move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    on_close(window, cx);
                }
            }
        })
        .on_mouse_down(MouseButton::Left, {
            let on_close = on_close.clone();
            move |_, window, cx| on_close(window, cx)
        })
        .child(
            div()
                .flex_none()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(FittedImage {
                    path,
                    name: name.clone(),
                    max,
                    enlarged: true,
                    ink: theme::on_image_scrim(),
                }),
        )
        .child(title_bar_over_dialog(move |window, cx| {
            on_close(window, cx)
        }))
        .child(close);
    keep_focus("full-image", Role::Dialog, name, focus, false, dialog).into_any_element()
}

fn fill(size: (f32, f32), max: (f32, f32)) -> (f32, f32) {
    scaled(size, room_for(size, max))
}

fn fit(size: (f32, f32), max: (f32, f32)) -> (f32, f32) {
    scaled(size, room_for(size, max).min(1.))
}

fn room_for(size: (f32, f32), max: (f32, f32)) -> f32 {
    (max.0 / size.0.max(1.)).min(max.1 / size.1.max(1.))
}

fn scaled(size: (f32, f32), scale: f32) -> (f32, f32) {
    (size.0 * scale, size.1 * scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_keeps_its_shape_and_is_never_enlarged() {
        let max = (320., 240.);
        assert_eq!(fit((1024., 1024.), max), (240., 240.));
        assert_eq!(fit((640., 160.), max), (320., 80.));
        assert_eq!(fit((32., 16.), max), (32., 16.));
        assert_eq!(fit((0., 0.), max), (0., 0.));
    }

    #[test]
    fn a_full_image_takes_all_the_room_its_shape_allows() {
        let max = (1200., 900.);
        assert_eq!(fill((400., 200.), max), (1200., 600.));
        assert_eq!(fill((1800., 1800.), max), (900., 900.));
        assert_eq!(fill((0., 0.), max), (0., 0.));
    }
}
