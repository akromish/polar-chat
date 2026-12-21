use std::cell::{Ref, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::panic::Location;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, AvailableSpace, Bounds, Corners, Element, ElementId, Global, GlobalElementId, Hsla,
    InspectorElementId, LayoutId, Pixels, RenderImage, Rgba, SharedString, Size, Style, Window,
    point, px, relative, size,
};
use image::{Frame, RgbaImage};
use polar_quran::{Font, FontId, Palette, Shaped};

use crate::theme::{self, Scheme};

const LINE_HEIGHT: f32 = 2.;
const BASELINE: f32 = 1.32;
const WORD_SPACE: f32 = 0.12;
const LOOSEST_SPACE: f32 = 0.5;
const JOINING_TAIL: f32 = 0.8;
const PRINTED_LINE: f32 = 17.;
const PRINTED_SIZES: Range<f32> = 22. ..34.;
const MOST_IMAGE_BYTES: usize = 64 << 20;
const MOST_SHAPES: usize = 1 << 15;

#[derive(Clone)]
pub struct MushafWord {
    pub font: Arc<Font>,
    pub text: SharedString,
    pub line: u16,
    pub centered: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MushafLayout {
    Start,
    Center,
    Page,
}

type Placed = Box<dyn Fn(&[Pixels], Bounds<Pixels>, &mut Window, &mut App)>;

pub struct MushafText {
    words: Rc<[MushafWord]>,
    size: f32,
    layout: MushafLayout,
    placed: Option<Placed>,
}

pub fn mushaf_text(words: impl Into<Rc<[MushafWord]>>, size: f32) -> MushafText {
    MushafText {
        words: words.into(),
        size,
        layout: MushafLayout::Start,
        placed: None,
    }
}

impl MushafText {
    pub fn layout(mut self, layout: MushafLayout) -> Self {
        self.layout = layout;
        self
    }

    pub fn on_placed(
        mut self,
        placed: impl Fn(&[Pixels], Bounds<Pixels>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.placed = Some(Box::new(placed));
        self
    }
}

struct Drawn {
    image: Option<Arc<RenderImage>>,
    left: i32,
    top: i32,
    size: (u32, u32),
    used: u64,
}

#[derive(PartialEq, Eq, Hash)]
struct DrawnAs {
    font: FontId,
    glyph: u16,
    size: u32,
    palette: Palette,
    ink: [u8; 3],
}

#[derive(Default)]
struct Glyphs {
    shapes: HashMap<(FontId, SharedString), Rc<Shaped>>,
    images: HashMap<DrawnAs, Drawn>,
    bytes: usize,
    paints: u64,
}

impl Global for Glyphs {}

impl Drawn {
    fn bytes(&self) -> usize {
        self.size.0 as usize * self.size.1 as usize * 4
    }
}

impl Glyphs {
    fn shape(&mut self, word: &MushafWord) -> Rc<Shaped> {
        if self.shapes.len() > MOST_SHAPES {
            self.shapes.clear();
        }
        self.shapes
            .entry((word.font.id(), word.text.clone()))
            .or_insert_with(|| Rc::new(word.font.shape(&word.text, 1.)))
            .clone()
    }

    fn image(&mut self, font: &Font, glyph: u16, size: f32, ink: [u8; 3]) -> &Drawn {
        let palette = match theme::scheme() {
            Scheme::Dark => Palette::Dark,
            Scheme::Light => Palette::Light,
        };
        let drawn_as = DrawnAs {
            font: font.id(),
            glyph,
            size: size.to_bits(),
            palette,
            ink,
        };
        let drawn = self.images.entry(drawn_as).or_insert_with(|| {
            let drawing = font.draw(glyph, size, palette, ink);
            let size = (drawing.width, drawing.height);
            let drawn = Drawn {
                image: RgbaImage::from_raw(size.0, size.1, drawing.bgra)
                    .filter(|image| !image.is_empty())
                    .map(|image| Arc::new(RenderImage::new(vec![Frame::new(image)]))),
                left: drawing.left,
                top: drawing.top,
                size,
                used: 0,
            };
            self.bytes += drawn.bytes();
            drawn
        });
        drawn.used = self.paints;
        drawn
    }

    fn take_unused(&mut self) -> Vec<Arc<RenderImage>> {
        if self.bytes <= MOST_IMAGE_BYTES {
            return Vec::new();
        }
        let mut ages: Vec<_> = self.images.values().map(|drawn| drawn.used).collect();
        ages.sort_unstable();
        let newest_to_drop = ages[ages.len() / 2].min(self.paints.saturating_sub(1));
        let mut dropped = Vec::new();
        self.images.retain(|_, drawn| {
            if drawn.used > newest_to_drop {
                return true;
            }
            self.bytes -= drawn.bytes();
            dropped.extend(drawn.image.take());
            false
        });
        dropped
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fill {
    Start,
    Center,
    Justify,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Lines {
    size: f32,
    indent: f32,
    width: f32,
    loosest_space: f32,
    lines: Vec<(Range<usize>, Fill)>,
}

struct Measured {
    width: f32,
    is_joined: bool,
    line: u16,
    centered: bool,
}

pub struct Shapes {
    shaped: Vec<Rc<Shaped>>,
    measured: Vec<Measured>,
    lines: RefCell<(Pixels, Lines)>,
}

fn printed_lines(words: &[Measured], room: f32) -> Option<Lines> {
    let size = (room / PRINTED_LINE).min(PRINTED_SIZES.end);
    if size < PRINTED_SIZES.start {
        return None;
    }
    let width = size * PRINTED_LINE;
    let mut lines = Vec::new();
    let mut start = 0;
    for line in words.chunk_by(|a, b| a.line == b.line) {
        let fill = match line[0].centered {
            true => Fill::Center,
            false => Fill::Justify,
        };
        lines.push((start..start + line.len(), fill));
        start += line.len();
    }
    Some(Lines {
        size,
        indent: (room - width) / 2.,
        width,
        loosest_space: f32::INFINITY,
        lines,
    })
}

fn flowing_lines(words: &[Measured], size: f32, room: f32, fill: Fill) -> Lines {
    let mut breaks = Vec::new();
    let (mut start, mut used, mut index) = (0, 0., 0);
    while index < words.len() {
        let mut end = index + 1;
        while end < words.len() && words[end - 1].is_joined {
            end += 1;
        }
        let width = width_of(&words[index..end], size, WORD_SPACE * size);
        if index > start && used + WORD_SPACE * size + width > room {
            breaks.push(start..index);
            (start, used) = (index, width);
        } else {
            used += width + if index > start { WORD_SPACE * size } else { 0. };
        }
        index = end;
    }
    if start < words.len() {
        breaks.push(start..words.len());
    }
    let last = breaks.len().saturating_sub(1);
    let fill_of = |index: usize| match fill {
        Fill::Justify if index == last => Fill::Start,
        fill => fill,
    };
    let lines = breaks.into_iter().enumerate();
    Lines {
        size,
        indent: 0.,
        width: room,
        loosest_space: LOOSEST_SPACE * size,
        lines: lines.map(|(index, line)| (line, fill_of(index))).collect(),
    }
}

fn width_of(words: &[Measured], size: f32, space: f32) -> f32 {
    words.iter().map(|word| word.width * size).sum::<f32>()
        + space * words.len().saturating_sub(1) as f32
}

fn indent_and_space(words: &[Measured], fill: Fill, lines: &Lines) -> (f32, f32) {
    let gaps = words.len().saturating_sub(1).max(1) as f32;
    let spare = lines.width - width_of(words, lines.size, 0.);
    let space = (WORD_SPACE * lines.size).min((spare / gaps).max(0.));
    match fill {
        Fill::Start => (0., space),
        Fill::Center => ((spare - space * (words.len() - 1) as f32) / 2., space),
        Fill::Justify if spare / gaps > lines.loosest_space => (0., space),
        Fill::Justify => (0., spare / gaps),
    }
}

impl Shapes {
    fn fit(&self, room: Pixels, size: f32, layout: MushafLayout) -> Ref<'_, (Pixels, Lines)> {
        if self.lines.borrow().0 != room {
            let flowing = |fill| flowing_lines(&self.measured, size, room.into(), fill);
            let lines = match layout {
                MushafLayout::Start => flowing(Fill::Start),
                MushafLayout::Center => flowing(Fill::Center),
                MushafLayout::Page => printed_lines(&self.measured, room.into())
                    .unwrap_or_else(|| flowing(Fill::Justify)),
            };
            *self.lines.borrow_mut() = (room, lines);
        }
        self.lines.borrow()
    }
}

fn bytes_of(ink: Hsla) -> [u8; 3] {
    let ink = Rgba::from(ink);
    [ink.r, ink.g, ink.b].map(|channel| (channel * 255.).round() as u8)
}

impl Element for MushafText {
    type RequestLayoutState = Rc<Shapes>;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Rc<Shapes>) {
        let glyphs = cx.default_global::<Glyphs>();
        let shaped: Vec<_> = self.words.iter().map(|word| glyphs.shape(word)).collect();
        let measured = self
            .words
            .iter()
            .zip(&shaped)
            .map(|(word, shaped)| Measured {
                width: shaped.width,
                is_joined: shaped.tail > JOINING_TAIL,
                line: word.line,
                centered: word.centered,
            });
        let shapes = Rc::new(Shapes {
            measured: measured.collect(),
            shaped,
            lines: RefCell::new((px(-1.), Lines::default())),
        });
        let style = Style {
            size: Size {
                width: relative(1.).into(),
                ..Size::auto()
            },
            ..Style::default()
        };
        let layout = window.request_measured_layout(style, {
            let (shapes, text_size, layout) = (shapes.clone(), self.size, self.layout);
            move |known, available, _, _| {
                let room = known.width.unwrap_or(match available.width {
                    AvailableSpace::Definite(width) => width,
                    AvailableSpace::MinContent => px(0.),
                    AvailableSpace::MaxContent => px(PRINTED_LINE * PRINTED_SIZES.end),
                });
                let fitted = shapes.fit(room, text_size, layout);
                let height = fitted.1.size * LINE_HEIGHT * fitted.1.lines.len() as f32;
                size(room, px(height))
            }
        });
        (layout, shapes)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        shapes: &mut Rc<Shapes>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(placed) = &self.placed else {
            return;
        };
        let mut tops = Vec::with_capacity(self.words.len());
        let fitted = shapes.fit(bounds.size.width, self.size, self.layout);
        for (index, (line, _)) in fitted.1.lines.iter().enumerate() {
            let top = px(fitted.1.size * LINE_HEIGHT * index as f32);
            tops.extend(line.clone().map(|_| top));
        }
        placed(&tops, bounds, window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        shapes: &mut Rc<Shapes>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let ink = bytes_of(window.text_style().color);
        let scale = window.scale_factor();
        let visible = window.content_mask().bounds;
        let fitted = shapes.fit(bounds.size.width, self.size, self.layout);
        let lines = &fitted.1;
        let line_height = px(lines.size * LINE_HEIGHT);
        let mut images = Vec::new();
        let glyphs = cx.default_global::<Glyphs>();
        glyphs.paints += 1;
        for (index, (line, fill)) in lines.lines.iter().enumerate() {
            let top = bounds.top() + line_height * index as f32;
            if top - line_height > visible.bottom() || top + line_height * 2. < visible.top() {
                continue;
            }
            let (indent, space) = indent_and_space(&shapes.measured[line.clone()], *fill, lines);
            let baseline = f32::from(top + px(lines.size * BASELINE)) * scale;
            let mut right = f32::from(bounds.right()) - lines.indent - indent;
            for word in line.clone() {
                let shaped = &shapes.shaped[word];
                let left = right - shaped.width * lines.size;
                for glyph in &shaped.glyphs {
                    let font = &self.words[word].font;
                    let drawn = glyphs.image(font, glyph.id, lines.size * scale, ink);
                    let Some(image) = drawn.image.clone() else {
                        continue;
                    };
                    let x = ((left + glyph.x * lines.size) * scale).round() + drawn.left as f32;
                    let y = baseline.round() - drawn.top as f32;
                    let on_screen = |pixels: f32| px(pixels / scale);
                    let place = Bounds {
                        origin: point(on_screen(x), on_screen(y)),
                        size: size(
                            on_screen(drawn.size.0 as f32),
                            on_screen(drawn.size.1 as f32),
                        ),
                    };
                    images.push((place, image));
                }
                right = left - space;
            }
        }
        let unused = glyphs.take_unused();
        for (place, image) in images {
            window
                .paint_image(place, place, Corners::default(), image, 0, false)
                .ok();
        }
        for image in unused {
            cx.drop_image(image, Some(window));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(widths: &[f32]) -> Vec<Measured> {
        let word = |&width| Measured {
            width,
            is_joined: false,
            line: 1,
            centered: false,
        };
        widths.iter().map(word).collect()
    }

    fn ranges(lines: &Lines) -> Vec<Range<usize>> {
        lines.lines.iter().map(|(line, _)| line.clone()).collect()
    }

    #[test]
    fn words_fill_a_line_until_the_next_does_not_fit() {
        let mut words = words(&[3., 3., 3., 20., 1.]);
        let lines = |words: &[Measured], room| flowing_lines(words, 10., room, Fill::Justify);
        assert_eq!(ranges(&lines(&words, 92.5)), [0..3, 3..4, 4..5]);
        assert_eq!(ranges(&lines(&words, 92.3)), [0..2, 2..3, 3..4, 4..5]);
        assert!(lines(&[], 100.).lines.is_empty());
        words[1].is_joined = true;
        assert_eq!(
            ranges(&lines(&words, 92.3)),
            [0..1, 1..3, 3..4, 4..5],
            "a word stays with the one its tail runs under"
        );
        let fills = lines(&words, 92.5).lines.into_iter().map(|line| line.1);
        assert_eq!(
            fills.collect::<Vec<_>>(),
            [Fill::Justify, Fill::Justify, Fill::Start]
        );
    }

    #[test]
    fn a_page_keeps_its_printed_lines_wherever_they_can_be_read() {
        let mut words = words(&[8., 8., 5., 5.]);
        words[2].line = 2;
        words[3].line = 2;
        words[2].centered = true;
        words[3].centered = true;
        assert!(printed_lines(&words, 370.).is_none(), "too small to read");
        let page = printed_lines(&words, 425.).unwrap();
        assert_eq!((page.size, page.indent, page.width), (25., 0., 425.));
        assert_eq!(page.lines, [(0..2, Fill::Justify), (2..4, Fill::Center)]);
        assert_eq!(
            indent_and_space(&words[..2], Fill::Justify, &page),
            (0., 25.),
            "a justified line reaches both edges"
        );
        let (indent, space) = indent_and_space(&words[2..], Fill::Center, &page);
        assert_eq!(indent * 2. + space + 250., 425.);

        let wide = printed_lines(&words, 700.).unwrap();
        assert_eq!((wide.size, wide.indent, wide.width), (34., 61., 578.));
    }
}
