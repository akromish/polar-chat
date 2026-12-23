use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, App, Bounds, Context, Div, Entity, EventEmitter, FocusHandle, FontWeight,
    HighlightStyle, KeyDownEvent, ListAlignment, ListOffset, ListState, MouseButton, Pixels, Role,
    ScrollHandle, StyledText, Subscription, Task, WeakEntity, Window, canvas, div, list,
    prelude::*, px, relative,
};
use polar_quran::{
    Font, FontName, Found, Problem, Quran, QuranSource, Saved, Surah, Verse, VerseKey, Word,
    WordKey,
};

use crate::panel::TOGGLE_ROOM;
use crate::quran_fonts::QuranFonts;
use crate::quran_keys::{KeysSaved, QuranKeys};
use crate::theme;
use crate::ui::{
    self, Icon, LineInput, LineInputEvent, MushafLayout, MushafText, MushafWord, Placement,
    WordEvent, control, disclosure, icon, icon_button, mushaf_text, pane, popup, segments,
    selectable_text, title_bar, title_row,
};

const TOOLBAR_HEIGHT: f32 = 44.;
const COLUMN_WIDTH: f32 = 720.;
const COLUMN_PADDING: f32 = 24.;
const ROW_PADDING: f32 = 16.;
const ARABIC_SIZE: f32 = 28.;
const SURAH_NAME_SIZE: f32 = 30.;
const LISTED_NAME_SIZE: f32 = 22.;
const SURAH_NAME_WIDTH: f32 = 4.;
const KEY_DOT: f32 = 10.;
const PROSE_LINE_HEIGHT: f32 = 1.5;
const LINE_STEP: f32 = 60.;
const PAGE_STEP: f32 = 0.85;
const OVERDRAW: f32 = 1000.;
const PLACE_PAUSE: Duration = Duration::from_secs(1);
pub(crate) const LOOK_AGAIN: Duration = Duration::from_secs(60 * 60);
const FONTS_AT_ONCE: usize = 8;
const QURAN_COM: &str = "https://quran.com";
const PROVIDED_BY: &str = "Quran text, tajweed, translations, recordings and fonts provided by Quran Foundation, quran.com";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Reading {
    #[default]
    Both,
    Arabic,
    English,
}

impl Reading {
    const ALL: [(Reading, &'static str); 3] = [
        (Reading::Both, "Both"),
        (Reading::Arabic, "Arabic"),
        (Reading::English, "English"),
    ];

    pub fn key(self) -> &'static str {
        match self {
            Reading::Both => "both",
            Reading::Arabic => "arabic",
            Reading::English => "english",
        }
    }

    pub fn of_key(key: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .map(|(reading, _)| reading)
            .find(|reading| reading.key() == key)
    }
}

pub enum QuranEvent {
    PlaceChanged(VerseKey),
    ReadingChanged(Reading),
    SizeToggled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Row {
    Heading,
    Verse(usize),
    Page(Range<usize>),
    End,
}

struct Index {
    input: Entity<LineInput>,
    found: Vec<Found>,
    cursor: usize,
    scroll: ScrollHandle,
    _events: Subscription,
}

struct PointedWord {
    key: WordKey,
    bounds: Bounds<Pixels>,
    problem: Option<Problem>,
}

pub struct QuranView {
    source: Arc<dyn QuranSource>,
    saved: Option<Arc<Saved>>,
    problem: Option<Problem>,
    fonts: QuranFonts,
    refreshing: Option<Task<()>>,
    fetching_fonts: Option<Task<()>>,
    adding_keys: bool,
    keys: Option<(Entity<QuranKeys>, Subscription)>,
    _keeping_current: Task<()>,
    place: VerseKey,
    reading: Reading,
    rows: Vec<Row>,
    list: ListState,
    verse_tops: HashMap<u16, Pixels>,
    page_width: Pixels,
    turning_to: Option<u16>,
    open_notes: HashSet<u16>,
    index: Option<Index>,
    key_open: bool,
    large: bool,
    pointed: Option<PointedWord>,
    pronouncing: Option<Task<()>>,
    saving: Option<Task<()>>,
    focus_handle: FocusHandle,
}

impl EventEmitter<QuranEvent> for QuranView {}

fn rows_of(surah: &Surah, reading: Reading) -> Vec<Row> {
    let mut rows = vec![Row::Heading];
    match reading {
        Reading::Both => rows.extend((0..surah.verses.len()).map(Row::Verse)),
        Reading::Arabic | Reading::English => rows.extend(surah.pages().map(|page| {
            let first = usize::from(page[0].number) - 1;
            Row::Page(first..first + page.len())
        })),
    }
    rows.push(Row::End);
    rows
}

fn row_of(rows: &[Row], verse: u16) -> usize {
    let index = usize::from(verse) - 1;
    rows.iter()
        .position(|row| match row {
            Row::Verse(at) => *at == index,
            Row::Page(range) => range.contains(&index),
            Row::Heading | Row::End => false,
        })
        .unwrap_or(0)
}

fn words_in(font: &Arc<Font>, quran: &Quran, page: u16, words: &[Word]) -> Vec<MushafWord> {
    let word = |word: &Word| MushafWord {
        font: font.clone(),
        text: word.text.clone().into(),
        line: word.line,
        centered: quran.is_centered(page, word.line),
        can_be_pressed: word.meaning.is_some(),
    };
    words.iter().map(word).collect()
}

fn keys_of(verse: VerseKey, words: &[Word]) -> impl Iterator<Item = WordKey> {
    (1..)
        .zip(words)
        .map(move |(word, _)| WordKey { verse, word })
}

fn spoken(
    text: MushafText,
    keys: Vec<WordKey>,
    pointed: Option<WordKey>,
    view: WeakEntity<QuranView>,
) -> MushafText {
    let highlighted = keys.iter().position(|&key| Some(key) == pointed);
    text.highlighted(highlighted).on_word(move |event, cx| {
        view.update(cx, |view, cx| match event {
            WordEvent::Entered(word, bounds) => view.point_at(keys[word], bounds, cx),
            WordEvent::Left(word) => view.point_away_from(keys[word], cx),
            WordEvent::Pressed(word) => view.pronounce(keys[word], cx),
        })
        .ok();
    })
}

fn surah_name(font: Option<Arc<Font>>, surah: &Surah, size: f32) -> Div {
    let name = div().flex_none().w(px(size * SURAH_NAME_WIDTH));
    match font {
        Some(font) => {
            let word = MushafWord {
                font,
                text: format!("{:03}", surah.number).into(),
                line: 1,
                centered: false,
                can_be_pressed: false,
            };
            name.child(mushaf_text([word], size))
        }
        None => name
            .text_right()
            .text_size(px(size * 0.7))
            .child(surah.arabic_name.clone()),
    }
}

fn column() -> Div {
    div()
        .w_full()
        .max_w(px(COLUMN_WIDTH))
        .px(px(COLUMN_PADDING))
}

fn prose() -> Div {
    div().line_height(relative(PROSE_LINE_HEIGHT))
}

impl QuranView {
    pub fn new(
        source: Arc<dyn QuranSource>,
        place: Option<&str>,
        reading: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Self {
        let list = ListState::new(0, ListAlignment::Top, px(OVERDRAW));
        list.set_scroll_handler({
            let this = cx.weak_entity();
            move |_, _, cx| {
                let this = this.clone();
                cx.defer(move |cx| {
                    this.update(cx, |this, cx| this.scrolled(cx)).ok();
                });
            }
        });
        Self {
            fonts: QuranFonts::new(source.clone(), HashSet::new()),
            _keeping_current: Self::keep_current(source.clone(), cx),
            source,
            saved: None,
            problem: None,
            refreshing: None,
            fetching_fonts: None,
            adding_keys: false,
            keys: None,
            place: place
                .and_then(|place| place.parse().ok())
                .unwrap_or(VerseKey::START),
            reading: reading.and_then(Reading::of_key).unwrap_or_default(),
            rows: Vec::new(),
            list,
            verse_tops: HashMap::new(),
            page_width: px(0.),
            turning_to: None,
            open_notes: HashSet::new(),
            index: None,
            key_open: false,
            large: false,
            pointed: None,
            pronouncing: None,
            saving: None,
            focus_handle: cx.focus_handle(),
        }
    }

    fn keep_current(source: Arc<dyn QuranSource>, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            let opened = cx.background_spawn(async move {
                let saved = source.saved()?;
                Some((saved, source.missing_fonts()))
            });
            if let Some((saved, missing)) = opened.await {
                this.update(cx, |this, cx| this.take(saved, missing, cx))
                    .ok();
            }
            loop {
                let looked = this.update(cx, |this, cx| {
                    if this.saved.as_ref().is_none_or(|saved| saved.is_due()) {
                        this.refresh(cx);
                    }
                });
                if looked.is_err() {
                    return;
                }
                cx.background_executor().timer(LOOK_AGAIN).await;
            }
        })
    }

    fn take(&mut self, saved: Saved, missing: HashSet<FontName>, cx: &mut Context<Self>) {
        let is_same = self
            .saved
            .as_ref()
            .is_some_and(|current| current.quran == saved.quran);
        self.saved = Some(Arc::new(saved));
        if !is_same {
            self.fonts = QuranFonts::new(self.source.clone(), missing);
            self.index = None;
            self.lay_out();
        }
        self.fetch_fonts(cx);
        cx.notify();
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refreshing.is_some() {
            return;
        }
        let source = self.source.clone();
        let refreshed = cx.background_spawn(async move {
            let saved = source.refresh()?;
            Ok((saved, source.missing_fonts()))
        });
        self.refreshing = Some(cx.spawn(async move |this, cx| {
            let refreshed = refreshed.await;
            this.update(cx, |this, cx| {
                this.refreshing = None;
                this.problem = None;
                match refreshed {
                    Ok((saved, missing)) => {
                        this.adding_keys = false;
                        this.keys = None;
                        this.take(saved, missing, cx);
                    }
                    Err(problem) => {
                        if problem == Problem::Withdrawn {
                            this.saved = None;
                        }
                        this.problem = Some(problem);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn fetch_fonts(&mut self, cx: &mut Context<Self>) {
        if self.fetching_fonts.is_some() {
            return;
        }
        self.fonts.problem = None;
        self.fetching_fonts = Some(cx.spawn(async move |this, cx| {
            while let Ok((source, names)) = this.update(cx, |this, _| {
                let here = this
                    .saved
                    .as_ref()
                    .and_then(|saved| Some(saved.quran.verse(this.place)?.page));
                let names = this.fonts.next(here.unwrap_or(1), FONTS_AT_ONCE);
                (this.source.clone(), names)
            }) {
                if names.is_empty() {
                    break;
                }
                let downloads = names.into_iter().map(|name| {
                    let source = source.clone();
                    let download = cx.background_spawn(async move { source.download_font(name) });
                    (name, download)
                });
                for (name, download) in downloads.collect::<Vec<_>>() {
                    let result = download.await;
                    this.update(cx, |this, cx| this.font_arrived(name, result, cx))
                        .ok();
                }
            }
            this.update(cx, |this, cx| {
                this.fetching_fonts = None;
                cx.notify();
            })
            .ok();
        }));
    }

    fn font_arrived(
        &mut self,
        name: FontName,
        result: Result<(), Problem>,
        cx: &mut Context<Self>,
    ) {
        let Some(saved) = self.saved.clone() else {
            return;
        };
        self.fonts.arrived(name, result, &saved.quran);
        let Some(surah) = saved.quran.surah(self.place.surah) else {
            return;
        };
        for (index, row) in self.rows.iter().enumerate() {
            let shows_it = match (row, name) {
                (Row::Heading, FontName::SurahNames | FontName::Page(1)) => true,
                (Row::Verse(verse), FontName::Page(page)) => surah.verses[*verse].page == page,
                (Row::Page(range), FontName::Page(page)) => surah.verses[range.start].page == page,
                _ => false,
            };
            if shows_it {
                self.list.remeasure_items(index..index + 1);
                cx.notify();
            }
        }
    }

    fn font(&mut self, name: FontName, cx: &mut Context<Self>) -> Option<Arc<Font>> {
        let saved = self.saved.clone()?;
        let font = self.fonts.get(name, &saved.quran);
        if font.is_none() && self.fetching_fonts.is_none() && self.fonts.problem.is_none() {
            self.fetch_fonts(cx);
        }
        font
    }

    fn needs_keys(&self) -> bool {
        matches!(self.problem, Some(Problem::NoKeys | Problem::KeysRefused))
    }

    fn shows_keys(&self) -> bool {
        let is_readable = self.saved.as_ref().is_some_and(|saved| !saved.is_expired());
        self.adding_keys || self.needs_keys() && !is_readable
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        match (&self.index, &self.keys) {
            (_, Some((keys, _))) => keys.update(cx, |keys, cx| keys.focus(window, cx)),
            (Some(index), None) => index.input.update(cx, |input, cx| input.focus(window, cx)),
            (None, None) => window.focus(&self.focus_handle, cx),
        }
    }

    fn surah(&self) -> Option<&Surah> {
        self.saved.as_ref()?.quran.surah(self.place.surah)
    }

    fn lay_out(&mut self) {
        self.pointed = None;
        let is_unknown = |saved: &Arc<Saved>| saved.quran.verse(self.place).is_none();
        if self.saved.as_ref().is_some_and(is_unknown) {
            self.place = VerseKey::START;
        }
        self.fonts.close_pages();
        self.rows = self
            .surah()
            .map(|surah| rows_of(surah, self.reading))
            .unwrap_or_default();
        self.list.reset(self.rows.len());
        self.verse_tops.clear();
        self.open_notes.clear();
        self.turn_to_place();
    }

    fn turn_to_place(&mut self) {
        let verse = self.place.verse;
        if verse == 1 || self.rows.is_empty() {
            self.turning_to = None;
            self.list.scroll_to(ListOffset::default());
            return;
        }
        let item_ix = row_of(&self.rows, verse);
        self.list.scroll_to(ListOffset {
            item_ix,
            offset_in_item: px(0.),
        });
        self.turning_to = matches!(self.rows[item_ix], Row::Page(_)).then_some(verse);
    }

    pub(crate) fn open_place(&mut self, place: VerseKey, cx: &mut Context<Self>) {
        self.place = place;
        self.index = None;
        self.lay_out();
        self.save_place_soon(cx);
        cx.notify();
    }

    pub(crate) fn choose_reading(&mut self, reading: Reading, cx: &mut Context<Self>) {
        if self.reading == reading {
            return;
        }
        self.reading = reading;
        self.lay_out();
        cx.emit(QuranEvent::ReadingChanged(reading));
        cx.notify();
    }

    fn page_placed(&mut self, tops: Vec<(u16, Pixels)>, width: Pixels, cx: &mut Context<Self>) {
        self.verse_tops.extend(tops);
        if self.page_width != width {
            let resized = self.page_width != px(0.);
            self.page_width = width;
            if resized && self.turning_to.is_none() && self.place.verse > 1 {
                self.turning_to = Some(self.place.verse);
            }
        }
        let Some(verse) = self.turning_to else {
            return;
        };
        if let Some(&offset_in_item) = self.verse_tops.get(&verse) {
            self.turning_to = None;
            self.list.scroll_to(ListOffset {
                item_ix: row_of(&self.rows, verse),
                offset_in_item,
            });
            cx.notify();
        }
    }

    fn verse_on_screen(&self) -> u16 {
        const SLACK: Pixels = px(8.);
        let top = self.list.logical_scroll_top();
        let last = self.surah().map_or(1, |surah| surah.verses.len() as u16);
        match self.rows.get(top.item_ix) {
            Some(Row::Heading) => 1,
            Some(Row::Verse(index)) => *index as u16 + 1,
            Some(Row::Page(range)) => range
                .clone()
                .map(|index| index as u16 + 1)
                .take_while(|verse| {
                    self.verse_tops
                        .get(verse)
                        .is_some_and(|&verse_top| verse_top <= top.offset_in_item + SLACK)
                })
                .last()
                .unwrap_or(range.start as u16 + 1),
            Some(Row::End) | None => last,
        }
    }

    fn scrolled(&mut self, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        self.turning_to = None;
        self.pointed = None;
        let verse = self.verse_on_screen();
        if self.place.verse != verse {
            self.place.verse = verse;
            self.save_place_soon(cx);
        }
        cx.notify();
    }

    fn pointed_key(&self) -> Option<WordKey> {
        self.pointed.as_ref().map(|pointed| pointed.key)
    }

    fn point_at(&mut self, key: WordKey, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        self.pointed = Some(PointedWord {
            key,
            bounds,
            problem: None,
        });
        cx.notify();
    }

    fn point_away_from(&mut self, key: WordKey, cx: &mut Context<Self>) {
        if self.pointed_key() == Some(key) {
            self.pointed = None;
            cx.notify();
        }
    }

    fn pronounce(&mut self, key: WordKey, cx: &mut Context<Self>) {
        let source = self.source.clone();
        let recording = cx.background_spawn({
            let source = source.clone();
            async move { source.recording(key) }
        });
        self.pronouncing = Some(cx.spawn(async move |this, cx| {
            let problem = match recording.await {
                Ok(recording) => {
                    source.play(recording);
                    None
                }
                Err(problem) => Some(problem),
            };
            this.update(cx, |this, cx| {
                let pointed = this.pointed.as_mut().filter(|pointed| pointed.key == key);
                if let Some(pointed) = pointed {
                    pointed.problem = problem;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn render_meaning(&self, quran: &Quran) -> Option<impl IntoElement + use<>> {
        let pointed = self.pointed.as_ref()?;
        let verse = quran.verse(pointed.key.verse)?;
        let word = verse.words.get(usize::from(pointed.key.word) - 1)?;
        Some(ui::word_hint(
            word.meaning.clone()?,
            pointed
                .problem
                .as_ref()
                .map(|problem| problem.to_string().into()),
            pointed.bounds,
        ))
    }

    fn save_place_soon(&mut self, cx: &mut Context<Self>) {
        self.saving = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PLACE_PAUSE).await;
            this.update(cx, |this, cx| cx.emit(QuranEvent::PlaceChanged(this.place)))
                .ok();
        }));
    }

    fn scroll_by_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        if self.index.is_some() || modifiers.platform || modifiers.control || modifiers.alt {
            return;
        }
        let page = self.list.viewport_bounds().size.height * PAGE_STEP;
        let step = match (event.keystroke.key.as_str(), modifiers.shift) {
            ("down", _) => px(LINE_STEP),
            ("up", _) => px(-LINE_STEP),
            ("pagedown", _) | ("space", false) => page,
            ("pageup", _) | ("space", true) => -page,
            _ => return,
        };
        cx.stop_propagation();
        self.list.scroll_by(step);
        self.scrolled(cx);
    }

    pub(crate) fn toggle_index(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(saved) = self.saved.clone() else {
            return;
        };
        if self.index.take().is_none() {
            let input = cx.new(|cx| LineInput::new("Find a surah, or a verse as 7:24", window, cx));
            let _events = cx.subscribe_in(
                &input,
                window,
                |this, _, event: &LineInputEvent, window, cx| this.search(event, window, cx),
            );
            let cursor = usize::from(self.place.surah) - 1;
            let scroll = ScrollHandle::new();
            scroll.scroll_to_item(cursor);
            self.index = Some(Index {
                input,
                found: saved.quran.find(""),
                cursor,
                scroll,
                _events,
            });
        }
        self.focus(window, cx);
        cx.notify();
    }

    fn search(&mut self, event: &LineInputEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(index), Some(saved)) = (&mut self.index, &self.saved) else {
            return;
        };
        match event {
            LineInputEvent::Changed(text) => {
                index.found = saved.quran.find(text);
                index.cursor = 0;
                index.scroll.scroll_to_item(0);
            }
            LineInputEvent::Stepped(step) => {
                let last = index.found.len().saturating_sub(1);
                index.cursor = index.cursor.saturating_add_signed(*step).min(last);
                index.scroll.scroll_to_item(index.cursor);
            }
            LineInputEvent::Submitted(_) => {
                if let Some(&Found(place)) = index.found.get(index.cursor) {
                    self.open_place(place, cx);
                    self.focus(window, cx);
                }
            }
            LineInputEvent::Cancelled => self.toggle_index(window, cx),
        }
        cx.notify();
    }

    pub(crate) fn toggle_notes(&mut self, first_verse: u16, row: usize, cx: &mut Context<Self>) {
        if !self.open_notes.remove(&first_verse) {
            self.open_notes.insert(first_verse);
        }
        self.list.remeasure_items(row..row + 1);
        cx.notify();
    }

    pub(crate) fn toggle_tajweed_key(&mut self, cx: &mut Context<Self>) {
        self.key_open = !self.key_open;
        cx.notify();
    }

    pub(crate) fn set_large(&mut self, large: bool) {
        if self.large != large {
            self.large = large;
            self.pointed = None;
        }
    }

    pub(crate) fn menu_open(&self) -> bool {
        self.key_open
    }

    fn close_innermost(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let searching = self
            .index
            .as_ref()
            .map(|index| index.input.read(cx).is_focused(window, cx));
        match (self.key_open, searching) {
            (true, _) => self.toggle_tajweed_key(cx),
            (false, Some(false)) => self.toggle_index(window, cx),
            (false, Some(true)) => {}
            (false, None) => return,
        }
        cx.stop_propagation();
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let title = match self.surah() {
            Some(surah) => format!("{}. {}", surah.number, surah.name),
            None => "Quran".into(),
        };
        let has_index = self.saved.is_some() && !self.shows_keys();
        let heading = match has_index {
            true => control("quran-index", Role::ComboBox, "Surah")
                .aria_value(title.clone())
                .rounded(px(theme::CONTROL_RADIUS))
                .hover(|style| style.bg(theme::hover()))
                .on_mouse_down(MouseButton::Left, ui::keep_double_click)
                .on_click(cx.listener(|this, _, window, cx| this.toggle_index(window, cx)))
                .into_element(),
            false => div().id("quran-title"),
        };
        let (header, glyph, resize) = match self.large {
            true => (title_row().pr_2(), Icon::Shrink, "Show at the side"),
            false => (title_bar().pr(px(TOGGLE_ROOM)), Icon::Expand, "Enlarge"),
        };
        header
            .pl_2()
            .gap_2()
            .justify_between()
            .border_b_1()
            .border_color(theme::border())
            .child(
                heading
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1p5()
                    .child(icon(Icon::Book).text_color(theme::muted()))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .child(title),
                    )
                    .when(has_index, |title| {
                        title.child(
                            icon(Icon::ChevronDown)
                                .size(px(theme::SMALL_ICON_SIZE))
                                .text_color(theme::muted()),
                        )
                    }),
            )
            .child(
                icon_button("quran-size", glyph, resize)
                    .on_mouse_down(MouseButton::Left, ui::keep_double_click)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(QuranEvent::SizeToggled))),
            )
    }

    fn render_toolbar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        div()
            .flex_none()
            .h(px(TOOLBAR_HEIGHT))
            .px_2()
            .flex()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(theme::border())
            .child(segments(
                "quran-reading",
                "Reading",
                &Reading::ALL,
                self.reading,
                move |reading, _, cx| {
                    this.update(cx, |this, cx| this.choose_reading(reading, cx));
                },
            ))
            .when(self.reading != Reading::English, |toolbar| {
                toolbar.child(
                    div()
                        .relative()
                        .child(
                            control("tajweed-key", Role::Button, "Tajweed colors")
                                .flex()
                                .items_center()
                                .gap_2()
                                .px_3()
                                .py_1p5()
                                .rounded(px(theme::CONTROL_RADIUS))
                                .text_size(px(theme::LABEL_SIZE))
                                .text_color(theme::muted())
                                .hover(|style| style.bg(theme::hover()).text_color(theme::text()))
                                .child("Tajweed")
                                .child(
                                    icon(Icon::ChevronDown)
                                        .size(px(theme::SMALL_ICON_SIZE))
                                        .text_color(theme::muted()),
                                )
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.toggle_tajweed_key(cx)),
                                ),
                        )
                        .when(self.key_open, |button| {
                            button.child(popup(
                                Placement::BelowRight,
                                tajweed_key(),
                                window,
                                cx.listener(|this, _, _, cx| this.toggle_tajweed_key(cx)),
                            ))
                        }),
                )
            })
    }

    fn render_index(
        &self,
        index: &Index,
        saved: &Saved,
        names: Option<Arc<Font>>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let rows = index.found.iter().enumerate();
        let rows = rows.filter_map(|(position, &Found(place))| {
            let surah = saved.quran.surah(place.surah)?;
            let detail = match place.verse {
                1 => about(surah),
                verse => format!("Verse {verse}"),
            };
            let name = format!("{}. {}, {detail}", surah.number, surah.name);
            let row = control(("surah", usize::from(surah.number)), Role::Button, name)
                .reached_by_arrows()
                .flex_none()
                .flex()
                .items_center()
                .gap_3()
                .px_3()
                .py_1p5()
                .rounded(px(theme::CONTROL_RADIUS))
                .when(position == index.cursor, |row| row.bg(theme::selected()))
                .when(position != index.cursor, |row| {
                    row.hover(|style| style.bg(theme::hover()))
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_place(place, cx);
                    this.focus(window, cx);
                }))
                .child(
                    div()
                        .flex_none()
                        .w(px(28.))
                        .text_color(theme::muted())
                        .child(surah.number.to_string()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(surah.name.clone())
                        .child(
                            div()
                                .text_size(px(theme::SMALL_SIZE))
                                .text_color(theme::muted())
                                .child(detail),
                        ),
                )
                .child(surah_name(names.clone(), surah, LISTED_NAME_SIZE));
            Some(row)
        });
        let rows: Vec<_> = rows.collect();
        let nothing = rows.is_empty();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div().flex_none().p_2().child(
                    div()
                        .h(px(32.))
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2p5()
                        .rounded(px(theme::CONTROL_RADIUS))
                        .border_1()
                        .border_color(theme::accent())
                        .bg(theme::surface())
                        .text_size(px(theme::LABEL_SIZE))
                        .child(icon(Icon::Search).text_color(theme::muted()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .ml(px(-ui::LINE_INPUT_PADDING))
                                .child(index.input.clone()),
                        ),
                ),
            )
            .child(
                div()
                    .id("surahs")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&index.scroll)
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .px_2()
                    .pb_2()
                    .children(rows)
                    .when(nothing, |list| {
                        list.child(
                            div()
                                .px_3()
                                .py_2()
                                .text_color(theme::muted())
                                .child("No surah or verse found"),
                        )
                    }),
            )
    }

    fn render_row(&mut self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(saved) = self.saved.clone() else {
            return div().into_any_element();
        };
        let (Some(surah), Some(row)) = (
            saved.quran.surah(self.place.surah),
            self.rows.get(index).cloned(),
        ) else {
            return div().into_any_element();
        };
        let row = match row {
            Row::Heading => self
                .render_heading(&saved.quran, surah, cx)
                .into_any_element(),
            Row::Verse(verse) => self
                .render_verse(&saved.quran, &surah.verses[verse], index, cx)
                .into_any_element(),
            Row::Page(range) => self
                .render_page(&saved.quran, &surah.verses[range], index, cx)
                .into_any_element(),
            Row::End => {
                let next = saved.quran.surah(surah.number + 1);
                self.render_end(next, cx).into_any_element()
            }
        };
        div()
            .w_full()
            .flex()
            .justify_center()
            .child(row)
            .into_any_element()
    }

    fn render_heading(
        &mut self,
        quran: &Quran,
        surah: &Surah,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let is_arabic = self.reading != Reading::English;
        let basmala = match (surah.opens_with_basmala, is_arabic) {
            (false, _) => None,
            (true, false) => {
                let translated = prose().pt_4().child(quran.translated_basmala().to_owned());
                Some(translated.into_any_element())
            }
            (true, true) => {
                let words = self
                    .font(FontName::Page(1), cx)
                    .map(|font| words_in(&font, quran, 1, quran.basmala()));
                let keys = keys_of(VerseKey::START, quran.basmala()).collect();
                let (pointed, view) = (self.pointed_key(), cx.weak_entity());
                let words = words.map(|words| {
                    let basmala = mushaf_text(words, ARABIC_SIZE).layout(MushafLayout::Center);
                    let basmala = spoken(basmala, keys, pointed, view);
                    div().pt_2().child(basmala).into_any_element()
                });
                words.or_else(|| Some(self.render_waiting(cx).into_any_element()))
            }
        };
        let names = self.font(FontName::SurahNames, cx);
        column()
            .pt_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(20.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(surah.name.clone()),
                            )
                            .child(div().text_color(theme::muted()).child(about(surah))),
                    )
                    .when(is_arabic, |heading| {
                        heading.child(surah_name(names, surah, SURAH_NAME_SIZE))
                    }),
            )
            .children(basmala)
    }

    fn render_waiting(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let waiting = div()
            .py_3()
            .text_size(px(theme::LABEL_SIZE))
            .text_color(theme::muted());
        match &self.fonts.problem {
            None => waiting.child("Getting this page from quran.com…"),
            Some(problem) => waiting
                .flex()
                .flex_col()
                .items_start()
                .gap_2()
                .child(format!("This page is not here yet. {problem}"))
                .child(
                    ui::button("fetch-fonts", "Try again")
                        .text_color(theme::text())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.fetch_fonts(cx);
                            cx.notify();
                        })),
                ),
        }
    }

    fn render_verse(
        &mut self,
        quran: &Quran,
        verse: &Verse,
        row: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let key = VerseKey {
            surah: self.place.surah,
            verse: verse.number,
        };
        let arabic = match self.font(FontName::Page(verse.page), cx) {
            Some(font) => {
                let words = words_in(&font, quran, verse.page, &verse.words);
                let keys = keys_of(key, &verse.words).collect();
                let text = mushaf_text(words, ARABIC_SIZE);
                spoken(text, keys, self.pointed_key(), cx.weak_entity()).into_any_element()
            }
            None => self.render_waiting(cx).into_any_element(),
        };
        column().child(
            div()
                .py(px(ROW_PADDING))
                .border_b_1()
                .border_color(theme::border())
                .child(
                    div()
                        .text_size(px(theme::SMALL_SIZE))
                        .text_color(theme::muted())
                        .child(key.to_string()),
                )
                .child(arabic)
                .child(prose().pt_2().child(selectable_text(
                    ("translation", usize::from(verse.number)),
                    verse.marked_translation(1),
                    theme::selection(),
                )))
                .children(self.render_notes(std::slice::from_ref(verse), row, cx)),
        )
    }

    fn render_page(
        &mut self,
        quran: &Quran,
        verses: &[Verse],
        row: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let this = cx.weak_entity();
        let page = verses[0].page;
        let (text, notes) = match self.reading {
            Reading::English => (
                english_page(verses, this).into_any_element(),
                self.render_notes(verses, row, cx),
            ),
            Reading::Both | Reading::Arabic => {
                let text = match self.font(FontName::Page(page), cx) {
                    Some(font) => {
                        let mut keys = Vec::new();
                        for verse in verses {
                            let key = VerseKey {
                                surah: self.place.surah,
                                verse: verse.number,
                            };
                            keys.extend(keys_of(key, &verse.words));
                        }
                        let text = arabic_page(&font, quran, verses, this.clone());
                        spoken(text, keys, self.pointed_key(), this).into_any_element()
                    }
                    None => self.render_waiting(cx).into_any_element(),
                };
                (text, None)
            }
        };
        column().child(
            div()
                .py(px(ROW_PADDING))
                .border_b_1()
                .border_color(theme::border())
                .child(text)
                .children(notes)
                .child(
                    div()
                        .pt_3()
                        .text_size(px(theme::SMALL_SIZE))
                        .text_color(theme::muted())
                        .child(format!("Page {page}")),
                ),
        )
    }

    fn render_notes(
        &self,
        verses: &[Verse],
        row: usize,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let count: usize = verses.iter().map(|verse| verse.notes.len()).sum();
        let first = verses.first()?.number;
        let open = self.open_notes.contains(&first);
        let label = match count {
            1 => "1 note".to_owned(),
            count => format!("{count} notes"),
        };
        (count > 0).then(|| {
            div()
                .pt_1()
                .child(
                    disclosure(("notes", usize::from(first)), label.clone(), open)
                        .text_size(px(theme::SMALL_SIZE))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_notes(first, row, cx);
                        }))
                        .child(label),
                )
                .when(open, |notes| {
                    let noted = verses.iter().filter(|verse| !verse.notes.is_empty());
                    let mut first_note = 1;
                    notes.children(noted.map(|verse| {
                        let text = verse.numbered_notes(first_note);
                        first_note += verse.notes.len();
                        prose()
                            .pt_1()
                            .text_color(theme::muted())
                            .child(selectable_text(
                                ("note", usize::from(verse.number)),
                                text,
                                theme::selection(),
                            ))
                    }))
                })
        })
    }

    fn render_end(&self, next: Option<&Surah>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let next = next.map(|next| {
            let place = VerseKey {
                surah: next.number,
                verse: 1,
            };
            ui::button(
                "next-surah",
                format!("Next: {}. {}", next.number, next.name),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.open_place(place, cx)))
        });
        column()
            .py_6()
            .flex()
            .flex_col()
            .items_start()
            .gap_6()
            .children(next)
            .child(credits())
    }

    fn render_reminder(&self, saved: &Saved, cx: &mut Context<Self>) -> Option<Div> {
        let what = match self.problem.as_ref()? {
            Problem::NoKeys => "Your quran.com keys are missing.",
            Problem::KeysRefused => "quran.com refused your keys.",
            _ => return None,
        };
        let days = match saved.days_left() {
            1 => "1 more day".to_owned(),
            days => format!("{days} more days"),
        };
        let reminder = div()
            .flex_none()
            .px_4()
            .py_2()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .border_b_1()
            .border_color(theme::border())
            .bg(theme::surface())
            .text_size(px(theme::LABEL_SIZE))
            .child(div().min_w_0().child(format!(
                "{what} Without them, this copy can be read for {days}."
            )))
            .child(
                ui::button("add-quran-keys", "Add keys")
                    .on_click(cx.listener(|this, _, window, cx| this.add_keys(window, cx))),
            );
        Some(reminder)
    }

    pub(crate) fn add_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.adding_keys = true;
        self.open_keys(window, cx);
        self.focus(window, cx);
        cx.notify();
    }

    fn open_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<QuranKeys> {
        if let Some((keys, _)) = &self.keys {
            return keys.clone();
        }
        let were_refused = self.problem == Some(Problem::KeysRefused);
        let source = self.source.clone();
        let keys = cx.new(|cx| QuranKeys::new(source, were_refused, window, cx));
        let saved = cx.subscribe_in(&keys, window, |this, _, _: &KeysSaved, window, cx| {
            this.close_keys(window, cx);
            this.problem = None;
            this.refresh(cx);
        });
        self.keys = Some((keys.clone(), saved));
        keys
    }

    fn close_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.adding_keys = false;
        self.keys = None;
        self.focus(window, cx);
        cx.notify();
    }

    fn render_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let can_wait = self.adding_keys && self.saved.as_ref().is_some_and(|s| !s.is_expired());
        div()
            .flex_1()
            .p_6()
            .flex()
            .flex_col()
            .items_start()
            .gap_2()
            .child(self.open_keys(window, cx))
            .when(can_wait, |page| {
                page.child(
                    ui::button("close-quran-keys", "Back to reading")
                        .on_click(cx.listener(|this, _, window, cx| this.close_keys(window, cx))),
                )
            })
    }

    fn render_nothing_yet(&self, cx: &mut Context<Self>) -> Div {
        let page = div()
            .flex_1()
            .p_6()
            .flex()
            .flex_col()
            .items_start()
            .gap_3()
            .text_color(theme::muted());
        match &self.problem {
            Some(problem) if self.refreshing.is_none() => page.child(problem.to_string()).child(
                ui::button("fetch-quran", "Try again")
                    .text_color(theme::text())
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            ),
            _ if self.refreshing.is_some() => page.child("Getting the Quran from quran.com…"),
            _ => page,
        }
    }
}

fn about(surah: &Surah) -> String {
    format!("{} \u{b7} {} verses", surah.revealed_in, surah.verses.len())
}

fn arabic_page(
    font: &Arc<Font>,
    quran: &Quran,
    verses: &[Verse],
    view: WeakEntity<QuranView>,
) -> MushafText {
    let mut starts = Vec::with_capacity(verses.len());
    let mut words = Vec::new();
    for verse in verses {
        starts.push((verse.number, words.len()));
        words.extend(words_in(font, quran, verse.page, &verse.words));
    }
    mushaf_text(words, ARABIC_SIZE)
        .layout(MushafLayout::Page)
        .on_placed(move |tops, bounds, _, cx| {
            let tops = starts
                .iter()
                .map(|&(verse, word)| (verse, tops[word]))
                .collect();
            report(&view, tops, bounds.size.width, cx);
        })
}

fn english_page(verses: &[Verse], view: WeakEntity<QuranView>) -> impl IntoElement + use<> {
    let mut starts = Vec::with_capacity(verses.len());
    let mut text = String::new();
    let mut numbers = Vec::with_capacity(verses.len());
    let mut first_note = 1;
    for verse in verses {
        if !text.is_empty() {
            text.push(' ');
        }
        let start = text.len();
        starts.push((verse.number, start));
        text.push_str(&verse.number.to_string());
        let number = HighlightStyle {
            color: Some(theme::muted().into()),
            ..HighlightStyle::default()
        };
        numbers.push((start..text.len(), number));
        text.push('\u{a0}');
        text.push_str(&verse.marked_translation(first_note));
        first_note += verse.notes.len();
    }
    let text = StyledText::new(text).with_highlights(numbers);
    let layout = text.layout().clone();
    prose().relative().child(text).child(
        canvas(
            move |bounds, _, cx| {
                let tops = starts
                    .iter()
                    .filter_map(|&(verse, start)| {
                        let position = layout.position_for_index(start)?;
                        Some((verse, position.y - bounds.top()))
                    })
                    .collect();
                report(&view, tops, bounds.size.width, cx);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full(),
    )
}

fn report(view: &WeakEntity<QuranView>, tops: Vec<(u16, Pixels)>, width: Pixels, cx: &mut App) {
    let view = view.clone();
    cx.defer(move |cx| {
        let tops = tops
            .into_iter()
            .map(|(verse, top)| (verse, top + px(ROW_PADDING)))
            .collect();
        view.update(cx, |view, cx| view.page_placed(tops, width, cx))
            .ok();
    });
}

fn tajweed_key() -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .p_3()
        .rounded(px(theme::PANEL_RADIUS))
        .border_1()
        .border_color(theme::border())
        .bg(theme::surface())
        .shadow_lg()
        .text_size(px(theme::LABEL_SIZE))
        .children(theme::TAJWEED.iter().map(|rule| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .whitespace_nowrap()
                .child(div().size(px(KEY_DOT)).rounded_full().bg(rule.color()))
                .child(rule.name)
        }))
}

fn credits() -> impl IntoElement {
    div()
        .text_size(px(theme::SMALL_SIZE))
        .text_color(theme::muted())
        .child("English: Saheeh International")
        .child(
            control("quran-source", Role::Link, PROVIDED_BY)
                .with_room_for_focus()
                .rounded(px(theme::SMALL_RADIUS))
                .hover(|style| style.text_color(theme::text()).underline())
                .on_click(|_, _, cx| cx.open_url(QURAN_COM))
                .child(PROVIDED_BY),
        )
}

impl Render for QuranView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = pane("quran", Role::Region, "Quran", &self.focus_handle)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close_innermost(window, cx);
                    return;
                }
                let presses_a_control =
                    event.keystroke.key == "space" && !this.focus_handle.is_focused(window);
                if !presses_a_control {
                    this.scroll_by_key(event, cx);
                }
            }))
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::background())
            .when(self.large, |view| view.rounded(px(theme::PANEL_RADIUS)))
            .text_size(px(theme::TEXT_SIZE))
            .child(self.render_header(cx));
        if self.shows_keys() {
            return view.child(self.render_keys(window, cx));
        }
        let Some(saved) = self.saved.clone() else {
            return view.child(self.render_nothing_yet(cx));
        };
        if self.index.is_some() {
            let names = self.font(FontName::SurahNames, cx);
            let index = self.index.as_ref();
            let index = index.map(|index| self.render_index(index, &saved, names, cx));
            return view.children(index);
        }
        let meaning = match window.last_input_was_keyboard() {
            true => None,
            false => self.render_meaning(&saved.quran),
        };
        view.child(self.render_toolbar(window, cx))
            .children(self.render_reminder(&saved, cx))
            .child(
                list(
                    self.list.clone(),
                    cx.processor(|this, index: usize, _, cx| this.render_row(index, cx)),
                )
                .flex_1()
                .min_h_0(),
            )
            .children(meaning)
    }
}

#[cfg(test)]
impl QuranView {
    pub(crate) fn keys_form(&self) -> Option<Entity<QuranKeys>> {
        self.keys.as_ref().map(|(keys, _)| keys.clone())
    }

    pub(crate) fn is_open(&self) -> bool {
        !self.rows.is_empty() && self.refreshing.is_none() && self.fetching_fonts.is_none()
    }

    pub(crate) fn place(&self) -> VerseKey {
        self.place
    }

    pub(crate) fn pointed(&self) -> Option<(WordKey, Bounds<Pixels>)> {
        self.pointed
            .as_ref()
            .map(|pointed| (pointed.key, pointed.bounds))
    }

    pub(crate) fn word_problem(&self) -> Option<Problem> {
        self.pointed.as_ref()?.problem.clone()
    }

    pub(crate) fn top_verse(&self) -> u16 {
        self.verse_on_screen()
    }

    pub(crate) fn scroll(&mut self, distance: f32, cx: &mut Context<Self>) {
        self.list.scroll_by(px(distance));
        self.scrolled(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_verse_has_one_row_in_every_reading() {
        for surah in polar_quran::made_up::quran().surahs() {
            for (reading, _) in Reading::ALL {
                let rows = rows_of(surah, reading);
                let verses: usize = rows
                    .iter()
                    .map(|row| match row {
                        Row::Verse(_) => 1,
                        Row::Page(range) => range.len(),
                        Row::Heading | Row::End => 0,
                    })
                    .sum();
                assert_eq!(verses, surah.verses.len());
                for verse in &surah.verses {
                    assert_ne!(row_of(&rows, verse.number), 0);
                }
            }
        }
    }

    #[test]
    fn a_saved_reading_is_read_back() {
        for (reading, _) in Reading::ALL {
            assert_eq!(Reading::of_key(reading.key()), Some(reading));
        }
        assert_eq!(Reading::of_key("https://quran.com"), None);
    }
}
