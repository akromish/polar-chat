use std::cell::{Ref, RefCell};
use std::collections::HashMap;
use std::ops::Range;
use std::panic::Location;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, AvailableSpace, Bounds, Corners, CursorStyle, DispatchPhase, Edges, Element, ElementId,
    Global, GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, LayoutId,
    MouseButton, MouseDownEvent, MouseExitEvent, MouseMoveEvent, Pixels, RenderImage, Rgba,
    SharedString, Size, Style, Window, fill, point, px, relative, size,
};
use image::{Frame, RgbaImage};
use polar_quran::{Font, FontId, Palette, Shaped};

use crate::theme::{self, Scheme};

const LINE_HEIGHT: f32 = 2.;
const BASELINE: f32 = 1.32;
const WORD_SPACE: f32 = 0.12;
const LOOSEST_SPACE: f32 = 0.5;
const HIGHLIGHT_ROOM: f32 = 0.1;
const HIGHLIGHT_INSET: f32 = 0.1;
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
    pub can_be_pressed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WordEvent {
    Entered(usize, Bounds<Pixels>),
    Left(usize),
    Pressed(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MushafLayout {
    Start,
    Center,
    Page,
}

type Placed = Box<dyn Fn(&[Pixels], Bounds<Pixels>, &mut Window, &mut App)>;
type OnWord = Rc<dyn Fn(WordEvent, &mut App)>;

pub struct MushafText {
    words: Rc<[MushafWord]>,
    size: f32,
    layout: MushafLayout,
    placed: Option<Placed>,
    highlighted: Option<usize>,
    on_word: Option<OnWord>,
}

pub fn mushaf_text(words: impl Into<Rc<[MushafWord]>>, size: f32) -> MushafText {
    MushafText {
        words: words.into(),
        size,
        layout: MushafLayout::Start,
        placed: None,
        highlighted: None,
        on_word: None,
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

    pub fn highlighted(mut self, word: Option<usize>) -> Self {
        self.highlighted = word;
        self
    }

    pub fn on_word(mut self, on_word: impl Fn(WordEvent, &mut App) + 'static) -> Self {
        self.on_word = Some(Rc::new(on_word));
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

struct PlacedWord {
    index: usize,
    bounds: Bounds<Pixels>,
    space: f32,
}

impl Shapes {
    fn visible_words(
        &self,
        lines: &Lines,
        bounds: Bounds<Pixels>,
        visible: Bounds<Pixels>,
    ) -> Vec<PlacedWord> {
        let line_height = px(lines.size * LINE_HEIGHT);
        let mut words = Vec::new();
        for (index, (line, fill)) in lines.lines.iter().enumerate() {
            let top = bounds.top() + line_height * index as f32;
            if top - line_height > visible.bottom() || top + line_height * 2. < visible.top() {
                continue;
            }
            let (indent, space) = indent_and_space(&self.measured[line.clone()], *fill, lines);
            let mut right = f32::from(bounds.right()) - lines.indent - indent;
            for index in line.clone() {
                let width = self.measured[index].width * lines.size;
                let left = right - width;
                words.push(PlacedWord {
                    index,
                    bounds: Bounds::new(point(px(left), top), size(px(width), line_height)),
                    space,
                });
                right = left - space;
            }
        }
        words
    }
}

fn bytes_of(ink: Hsla) -> [u8; 3] {
    let ink = Rgba::from(ink);
    [ink.r, ink.g, ink.b].map(|channel| (channel * 255.).round() as u8)
}

pub struct Target {
    word: usize,
    bounds: Bounds<Pixels>,
    hitbox: Hitbox,
}

impl MushafText {
    fn follow_the_mouse(&self, targets: Vec<Target>, window: &mut Window) {
        let Some(on_word) = self.on_word.clone() else {
            return;
        };
        for target in &targets {
            window.set_cursor_style(CursorStyle::PointingHand, &target.hitbox);
        }
        let targets: Rc<[Target]> = targets.into();
        let highlighted = self.highlighted;
        window.on_mouse_event({
            let (targets, on_word) = (targets.clone(), on_word.clone());
            move |_: &MouseMoveEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                let under = under_the_mouse(&targets, window);
                let entered = under.filter(|target| Some(target.word) != highlighted);
                match (entered, under, highlighted) {
                    (Some(target), ..) => {
                        on_word(WordEvent::Entered(target.word, target.bounds), cx);
                    }
                    (None, None, Some(word)) => on_word(WordEvent::Left(word), cx),
                    _ => {}
                }
            }
        });
        window.on_mouse_event({
            let on_word = on_word.clone();
            move |_: &MouseExitEvent, _, _, cx| {
                if let Some(word) = highlighted {
                    on_word(WordEvent::Left(word), cx);
                }
            }
        });
        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                return;
            }
            if let Some(target) = under_the_mouse(&targets, window) {
                on_word(WordEvent::Pressed(target.word), cx);
            }
        });
    }
}

fn under_the_mouse<'a>(targets: &'a [Target], window: &Window) -> Option<&'a Target> {
    targets
        .iter()
        .find(|target| target.hitbox.is_hovered(window))
}

impl Element for MushafText {
    type RequestLayoutState = Rc<Shapes>;
    type PrepaintState = Vec<Target>;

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
    ) -> Vec<Target> {
        let fitted = shapes.fit(bounds.size.width, self.size, self.layout);
        let lines = &fitted.1;
        if let Some(placed) = &self.placed {
            let mut tops = Vec::with_capacity(self.words.len());
            for (index, (line, _)) in lines.lines.iter().enumerate() {
                let top = px(lines.size * LINE_HEIGHT * index as f32);
                tops.extend(line.clone().map(|_| top));
            }
            placed(&tops, bounds, window, cx);
        }
        if self.on_word.is_none() {
            return Vec::new();
        }
        shapes
            .visible_words(lines, bounds, window.content_mask().bounds)
            .into_iter()
            .filter(|word| self.words[word.index].can_be_pressed)
            .map(|word| {
                let half_the_gaps = Edges {
                    left: px(word.space / 2.),
                    right: px(word.space / 2.),
                    ..Edges::default()
                };
                let reach = word.bounds.extend(half_the_gaps);
                Target {
                    word: word.index,
                    bounds: word.bounds,
                    hitbox: window.insert_hitbox(reach, HitboxBehavior::Normal),
                }
            })
            .collect()
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        shapes: &mut Rc<Shapes>,
        targets: &mut Vec<Target>,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.follow_the_mouse(std::mem::take(targets), window);
        let ink = bytes_of(window.text_style().color);
        let scale = window.scale_factor();
        let visible = window.content_mask().bounds;
        let fitted = shapes.fit(bounds.size.width, self.size, self.layout);
        let lines = &fitted.1;
        let mut images = Vec::new();
        let mut highlight = None;
        let glyphs = cx.default_global::<Glyphs>();
        glyphs.paints += 1;
        for word in shapes.visible_words(lines, bounds, visible) {
            if self.highlighted == Some(word.index) {
                highlight = Some(word.bounds.extend(Edges {
                    left: px(HIGHLIGHT_ROOM * lines.size),
                    right: px(HIGHLIGHT_ROOM * lines.size),
                    top: px(-HIGHLIGHT_INSET * lines.size),
                    bottom: px(-HIGHLIGHT_INSET * lines.size),
                }));
            }
            let left = f32::from(word.bounds.left());
            let baseline = f32::from(word.bounds.top() + px(lines.size * BASELINE)) * scale;
            let font = &self.words[word.index].font;
            for glyph in &shapes.shaped[word.index].glyphs {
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
        }
        let unused = glyphs.take_unused();
        if let Some(highlight) = highlight {
            let radius = px(theme::SMALL_RADIUS);
            window.paint_quad(fill(highlight, theme::selected()).corner_radii(radius));
        }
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
