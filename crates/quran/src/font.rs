use std::cell::RefCell;
use std::fmt;

use swash::scale::outline::Outline;
use swash::scale::{ScaleContext, Scaler};
use swash::shape::{Direction, ShapeContext};
use swash::text::Script;
use swash::zeno::{Mask, Origin, PathData, Placement};
use swash::{CacheKey, FontRef, StringId};

use crate::FontName;

thread_local! {
    static CONTEXTS: RefCell<(ShapeContext, ScaleContext)> =
        RefCell::new((ShapeContext::new(), ScaleContext::new()));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Palette {
    Light,
    Dark,
}

impl Palette {
    fn index(self) -> u16 {
        match self {
            Palette::Light => 0,
            Palette::Dark => 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FontId(CacheKey);

pub struct Font {
    bytes: Vec<u8>,
    offset: u32,
    key: CacheKey,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glyph {
    pub id: u16,
    pub x: f32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shaped {
    pub glyphs: Vec<Glyph>,
    pub width: f32,
    pub tail: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Drawing {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

impl fmt::Debug for Font {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Font({})", self.family())
    }
}

impl FontName {
    pub(crate) fn family(self) -> String {
        match self {
            FontName::SurahNames => "sura_names".into(),
            FontName::Page(page) => format!("QCF4{page:03}_COLOR"),
        }
    }
}

impl Font {
    pub fn read(bytes: Vec<u8>) -> Option<Self> {
        let font = FontRef::from_index(&bytes, 0)?;
        let (offset, key) = (font.offset, font.key);
        Some(Self { bytes, offset, key })
    }

    fn font(&self) -> FontRef<'_> {
        FontRef {
            data: &self.bytes,
            offset: self.offset,
            key: self.key,
        }
    }

    pub fn id(&self) -> FontId {
        FontId(self.key)
    }

    pub fn family(&self) -> String {
        self.font()
            .localized_strings()
            .find_by_id(StringId::Family, None)
            .map(|name| name.to_string())
            .unwrap_or_default()
    }

    pub fn draws(&self, text: &str) -> bool {
        let letters = self.font().charmap();
        text.chars().all(|letter| letters.map(letter) != 0)
    }

    pub fn shape(&self, text: &str, size: f32) -> Shaped {
        CONTEXTS.with_borrow_mut(|(context, scaling)| {
            let runs_left = text.chars().next().is_some_and(|first| !first.is_ascii());
            let direction = match runs_left {
                true => Direction::RightToLeft,
                false => Direction::LeftToRight,
            };
            let mut systems = self.font().writing_systems();
            let script = match systems.any(|system| system.script() == Some(Script::Arabic)) {
                true => Script::Arabic,
                false => Script::Latin,
            };
            let mut shaper = context
                .builder(self.font())
                .script(script)
                .direction(direction)
                .size(size)
                .build();
            shaper.add_str(text);
            let mut advances = Vec::new();
            let mut glyphs = Vec::new();
            shaper.shape_with(|cluster| {
                for glyph in cluster.glyphs {
                    advances.push(glyph.advance);
                    glyphs.push(Glyph {
                        id: glyph.id,
                        x: glyph.x,
                    });
                }
            });
            let (starts, width) = starts(&advances, runs_left);
            for (glyph, start) in glyphs.iter_mut().zip(starts) {
                glyph.x += start;
            }
            let mut scaler = scaling.builder(self.font()).size(size).build();
            let tail = glyphs
                .iter()
                .map(|glyph| -glyph.x - outline(&mut scaler, glyph.id).bounds().min.x)
                .fold(0., f32::max);
            Shaped {
                glyphs,
                width,
                tail,
            }
        })
    }

    pub fn draw(&self, glyph: u16, size: f32, palette: Palette, ink: [u8; 3]) -> Drawing {
        CONTEXTS.with_borrow_mut(|(_, context)| {
            let mut scaler = context.builder(self.font()).size(size).build();
            let layers = self.layers(&mut scaler, glyph, palette, ink);
            composite(&layers)
        })
    }

    fn layers(
        &self,
        scaler: &mut Scaler<'_>,
        glyph: u16,
        palette: Palette,
        ink: [u8; 3],
    ) -> Vec<Layer> {
        let colors = self
            .font()
            .color_palettes()
            .nth(usize::from(palette.index()));
        let outline = outline(scaler, glyph);
        (0..outline.len())
            .filter_map(|index| {
                let layer = outline.get(index)?;
                let color = layer
                    .color_index()
                    .zip(colors)
                    .filter(|(index, colors)| *index < colors.len())
                    .map_or([ink[0], ink[1], ink[2], 255], |(index, colors)| {
                        colors.get(index)
                    });
                let (coverage, place) = rasterized(layer.path());
                Some(Layer {
                    coverage,
                    place,
                    color,
                })
            })
            .filter(|layer| layer.place.width > 0 && layer.place.height > 0)
            .collect()
    }
}

fn outline(scaler: &mut Scaler<'_>, glyph: u16) -> Outline {
    scaler
        .scale_color_outline(glyph)
        .or_else(|| scaler.scale_outline(glyph))
        .unwrap_or_default()
}

fn starts(advances: &[f32], runs_left: bool) -> (Vec<f32>, f32) {
    let width = advances.iter().sum();
    let mut used = 0.;
    let starts = advances
        .iter()
        .map(|advance| {
            let before = used;
            used += advance;
            if runs_left { width - used } else { before }
        })
        .collect();
    (starts, width)
}

fn rasterized(path: impl PathData) -> (Vec<u8>, Placement) {
    Mask::new(path)
        .origin(Origin::BottomLeft)
        .inspect(|_, _, _| {})
        .render()
}

struct Layer {
    coverage: Vec<u8>,
    place: Placement,
    color: [u8; 4],
}

fn composite(layers: &[Layer]) -> Drawing {
    let places = || layers.iter().map(|layer| layer.place);
    let (Some(left), Some(top), Some(right), Some(bottom)) = (
        places().map(|place| place.left).min(),
        places().map(|place| place.top).max(),
        places().map(|place| place.left + place.width as i32).max(),
        places().map(|place| place.top - place.height as i32).min(),
    ) else {
        return Drawing::default();
    };
    let (width, height) = ((right - left) as usize, (top - bottom) as usize);
    let mut pixels = vec![[0_f32; 4]; width * height];
    for layer in layers {
        let start_x = (layer.place.left - left) as usize;
        let start_y = (top - layer.place.top) as usize;
        let rows = layer.coverage.chunks_exact(layer.place.width as usize);
        for (y, row) in rows.enumerate() {
            let start = (start_y + y) * width + start_x;
            for (pixel, &coverage) in pixels[start..].iter_mut().zip(row) {
                let [red, green, blue, opacity] = layer.color.map(f32::from);
                let alpha = f32::from(coverage) * opacity / (255. * 255.);
                for (channel, color) in pixel.iter_mut().zip([red, green, blue, 255.]) {
                    *channel = *channel * (1. - alpha) + color * alpha;
                }
            }
        }
    }
    let straight = |channel: f32, alpha: f32| (channel * 255. / alpha).round().min(255.) as u8;
    let bgra = pixels
        .into_iter()
        .flat_map(|[red, green, blue, alpha]| match alpha > 0. {
            true => [
                straight(blue, alpha),
                straight(green, alpha),
                straight(red, alpha),
                alpha.round().min(255.) as u8,
            ],
            false => [0; 4],
        })
        .collect();
    Drawing {
        left,
        top,
        width: width as u32,
        height: height as u32,
        bgra,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(left: i32, top: i32, coverage: [u8; 2], color: [u8; 4]) -> Layer {
        Layer {
            coverage: coverage.into(),
            place: Placement {
                left,
                top,
                width: 2,
                height: 1,
            },
            color,
        }
    }

    #[test]
    fn layers_keep_their_own_colors_up_to_their_edges() {
        let red = [200, 0, 0, 255];
        let blue = [0, 0, 100, 255];
        let drawing = composite(&[layer(0, 1, [255, 128], red), layer(1, 0, [255, 51], blue)]);
        assert_eq!((drawing.left, drawing.top), (0, 1));
        assert_eq!((drawing.width, drawing.height), (3, 2));
        let pixel = |x: usize, y: usize| &drawing.bgra[(y * 3 + x) * 4..][..4];
        assert_eq!(pixel(0, 0), [0, 0, 200, 255]);
        assert_eq!(pixel(1, 0), [0, 0, 200, 128], "a soft edge is not darker");
        assert_eq!(pixel(0, 1), [0; 4]);
        assert_eq!(pixel(1, 1), [100, 0, 0, 255]);
        assert_eq!(pixel(2, 1), [100, 0, 0, 51]);

        let over = composite(&[layer(0, 0, [255, 255], red), layer(0, 0, [255, 0], blue)]);
        assert_eq!(over.bgra, [100, 0, 0, 255, 0, 0, 200, 255]);
        assert_eq!(composite(&[]), Drawing::default());
    }

    #[test]
    fn a_layer_is_placed_by_its_top_edge_above_the_baseline() {
        let (coverage, place) = rasterized("M2,10 h3 v4 h-3 z");
        assert_eq!((place.left, place.top), (2, 14));
        assert_eq!((place.width, place.height), (3, 4));
        assert_eq!(coverage, [255; 12]);
    }

    #[test]
    fn the_first_letter_of_an_arabic_word_is_its_rightmost() {
        assert_eq!(starts(&[5., 0., 3.], true), (vec![3., 3., 0.], 8.));
        assert_eq!(starts(&[5., 0., 3.], false), (vec![0., 5., 5.], 8.));
    }

    #[test]
    fn a_page_font_is_known_by_its_name() {
        assert_eq!(FontName::Page(7).family(), "QCF4007_COLOR");
        assert_eq!(FontName::Page(604).family(), "QCF4604_COLOR");
        assert!(Font::read(b"<html>not found</html>".to_vec()).is_none());
    }
}
