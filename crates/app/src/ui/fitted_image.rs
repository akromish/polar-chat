use std::path::PathBuf;

use gpui::{
    App, ImgResourceLoader, IntoElement, ObjectFit, RenderOnce, Resource, Window, div, img,
    prelude::*, px,
};

use crate::theme;

#[derive(IntoElement)]
pub struct FittedImage {
    path: PathBuf,
    max: (f32, f32),
}

pub fn fitted_image(path: PathBuf, max: (f32, f32)) -> FittedImage {
    FittedImage { path, max }
}

impl RenderOnce for FittedImage {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let source = Resource::Path(self.path.clone().into());
        let Some(Ok(decoded)) = window.use_asset::<ImgResourceLoader>(&source, cx) else {
            return div().into_any_element();
        };
        let size = decoded.size(0);
        let (width, height) = fit((size.width.0 as f32, size.height.0 as f32), self.max);
        img(self.path)
            .w(px(width))
            .h(px(height))
            .object_fit(ObjectFit::Fill)
            .rounded(px(theme::CARD_RADIUS))
            .into_any_element()
    }
}

fn fit(size: (f32, f32), max: (f32, f32)) -> (f32, f32) {
    let scale = (max.0 / size.0.max(1.)).min(max.1 / size.1.max(1.)).min(1.);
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
}
