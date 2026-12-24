mod assets;
mod control;
mod fitted_image;
mod line_input;
mod markdown;
mod menu;
mod modal;
mod mushaf_text;
mod polar_scene;
mod scroll_box;
mod selectable_text;
mod slider;
mod source_view;
mod tall_list;
mod text_input;
mod thin_text;
mod tooltip;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

#[cfg(test)]
use gpui::AnyWindowHandle;
use gpui::{
    AnyView, App, AppContext as _, ClickEvent, Div, Easing, ElementId, Entity, ImageSource, Img,
    MouseButton, MouseDownEvent, ObjectFit, Pixels, Point, Rgba, Role, SharedString, Stateful, Svg,
    TextOverflow, TimedTransformation, Toggled, Transformation, Window, div, img, point,
    prelude::*, px, svg,
};
use gpui_component::theme::{Theme, ThemeMode};

pub use assets::Assets;
pub use control::{Control, control, icon_control, pane};
pub use fitted_image::{ShowImage, full_image, open_image};
pub use line_input::{LINE_INPUT_PADDING, LineInput, LineInputEvent, field_border};
pub use markdown::{
    COPIED_FOR, Document, Folders, FollowLink, Heading, OpenChat, OpenFile, RunCommand, markdown,
    reply, set_reply_width,
};
pub use menu::{Choice, Placement, menu, popup};
pub use modal::{PanelHeight, keep_focus, modal, modal_frame};
pub use mushaf_text::{MushafLayout, MushafText, MushafWord, WordEvent, mushaf_text};
pub use polar_scene::polar_scene;
pub use scroll_box::scroll_box;
pub use selectable_text::selectable_text;
#[cfg(test)]
pub use slider::last_painted_slider;
pub use slider::{SliderEvent, nearest_stop, slider, stop_position};
pub use source_view::SourceView;
pub use tall_list::{TallList, list_scrollbar};
pub use text_input::{MenuKey, Submit, TextInput, TextInputEvent};
pub use tooltip::{hinted_label, shortcut, shortcut_on_hover, word_hint};

use crate::theme;

pub fn init(cx: &mut App) {
    thin_text::prefer();
    gpui_component::init(cx);
}

pub fn apply_theme(scheme: theme::Scheme, cx: &mut App) {
    theme::set_scheme(scheme);
    let mode = match scheme {
        theme::Scheme::Dark => ThemeMode::Dark,
        theme::Scheme::Light => ThemeMode::Light,
    };
    Theme::change(mode, None, cx);

    Theme::update(cx, |colors| {
        colors.background = theme::background().into();
        colors.foreground = theme::text().into();
        colors.muted = theme::surface().into();
        colors.muted_foreground = theme::muted().into();
        colors.border = theme::border().into();
        colors.accent = theme::button().into();
        colors.link = theme::link().into();
        colors.link_hover = theme::link().into();
        colors.popover = theme::background().into();
        colors.table_head = theme::surface().into();
        colors.table_head_foreground = theme::muted().into();
        colors.table_hover = theme::hover().into();
        colors.description_list_label = theme::surface().into();
        colors.description_list_label_foreground = theme::muted().into();
        colors.selection = theme::selection().into();
        colors.mono_font_family = theme::MONO_FONT.into();
        colors.radius = px(theme::CONTROL_RADIUS);
        colors.radius_lg = px(theme::CARD_RADIUS);
        colors.font_size = px(theme::TEXT_SIZE);
        let highlights = Arc::make_mut(&mut colors.highlight_theme);
        highlights.style.editor_active_line = Some(theme::selected().into());
    });
    cx.refresh_windows();
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowUpRight,
    Book,
    Changes,
    Chat,
    Check,
    ChevronDown,
    ChevronRight,
    ChevronUp,
    Clock,
    Close,
    Code,
    Copy,
    Download,
    Expand,
    Eye,
    File,
    Folder,
    Gauge,
    Globe,
    Layers,
    Microphone,
    More,
    Outline,
    Panel,
    Paperclip,
    Pencil,
    Play,
    Plus,
    Question,
    Reload,
    Search,
    Settings,
    Shield,
    Shrink,
    SideChat,
    Sidebar,
    Steps,
    Stop,
    Subagents,
    Terminal,
    Unlock,
}

pub fn icon(icon: Icon) -> Svg {
    let name = match icon {
        Icon::ArrowDown => "arrow-down",
        Icon::ArrowLeft => "arrow-left",
        Icon::ArrowRight => "arrow-right",
        Icon::ArrowUp => "arrow-up",
        Icon::ArrowUpRight => "arrow-up-right",
        Icon::Book => "book",
        Icon::Changes => "changes",
        Icon::Chat => "chat",
        Icon::Check => "check",
        Icon::ChevronDown => "chevron-down",
        Icon::ChevronRight => "chevron-right",
        Icon::ChevronUp => "chevron-up",
        Icon::Clock => "clock",
        Icon::Close => "close",
        Icon::Code => "code",
        Icon::Copy => "copy",
        Icon::Download => "download",
        Icon::Expand => "expand",
        Icon::Eye => "eye",
        Icon::File => "file",
        Icon::Folder => "folder",
        Icon::Gauge => "gauge",
        Icon::Globe => "globe",
        Icon::Layers => "layers",
        Icon::Microphone => "microphone",
        Icon::More => "more",
        Icon::Outline => "outline",
        Icon::Panel => "panel",
        Icon::Paperclip => "paperclip",
        Icon::Pencil => "pencil",
        Icon::Play => "play",
        Icon::Plus => "plus",
        Icon::Question => "question",
        Icon::Reload => "reload",
        Icon::Search => "search",
        Icon::Settings => "settings",
        Icon::Shield => "shield",
        Icon::Shrink => "shrink",
        Icon::SideChat => "side-chat",
        Icon::Sidebar => "sidebar",
        Icon::Steps => "steps",
        Icon::Stop => "stop",
        Icon::Subagents => "subagents",
        Icon::Terminal => "terminal",
        Icon::Unlock => "unlock",
    };
    svg()
        .path(SharedString::from(format!("icons/{name}.svg")))
        .size(px(theme::ICON_SIZE))
        .flex_none()
}

pub fn mark() -> Svg {
    svg()
        .path("brand/mark.svg")
        .size(px(theme::ICON_SIZE))
        .flex_none()
}

pub fn check_slot(checked: bool) -> Div {
    div()
        .flex_none()
        .size(px(theme::COMPACT_ICON_SIZE))
        .when(checked, |slot| {
            slot.child(
                icon(Icon::Check)
                    .size(px(theme::COMPACT_ICON_SIZE))
                    .text_color(theme::accent()),
            )
        })
}

const CENTERED_WORDS_WIDTH: f32 = 360.;
const WORKING_PULSE: Duration = Duration::from_millis(1800);
const WORKING_DIM: f32 = 0.25;

pub fn working(size: Pixels, color: Rgba) -> Div {
    let part = |path: &'static str| {
        svg()
            .path(path)
            .absolute()
            .inset_0()
            .size_full()
            .text_color(color)
    };
    div()
        .relative()
        .flex_none()
        .size(size)
        .child(part("brand/mark-tip.svg"))
        .child(
            part("brand/mark-lines.svg").with_timed_transformation(
                TimedTransformation::new(WORKING_PULSE)
                    .to(Transformation::alpha(WORKING_DIM))
                    .with_easing(Easing::EaseInOut)
                    .alternate(),
            ),
        )
}

pub fn harness_logo(harness_id: &str) -> Option<Img> {
    let path = format!("icons/harness-{harness_id}.svg");
    Assets::has(&path).then(|| {
        img(SharedString::from(path))
            .size(px(theme::COMPACT_ICON_SIZE))
            .flex_none()
    })
}

pub fn round_button(
    id: impl Into<ElementId>,
    glyph: Icon,
    name: &'static str,
    prominent: bool,
) -> Control {
    let (fill, hover, ink) = match prominent {
        true => (theme::accent(), theme::accent(), theme::background()),
        false => (theme::button(), theme::button_hover(), theme::text()),
    };
    icon_control(id, Role::Button, name)
        .when(prominent, Control::on_accent)
        .flex_none()
        .size_8()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(fill)
        .hover(move |style| style.bg(hover))
        .child(icon(glyph).text_color(ink))
}

pub fn window_root(
    view: impl Into<AnyView>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<gpui_component::Root> {
    cx.new(|cx| gpui_component::Root::new(view, window, cx).bg(gpui::transparent_black()))
}

#[cfg(test)]
pub fn window_content<V: 'static>(window: AnyWindowHandle, cx: &App) -> Entity<V> {
    let root = window.downcast::<gpui_component::Root>().unwrap();
    let content = root.read(cx).unwrap().view().clone();
    content.downcast().ok().unwrap()
}

pub const TITLE_BAR_HEIGHT: f32 = 48.;

const TOOLBAR_HEIGHT: f32 = 40.;

const WINDOW_BUTTONS_END: f32 = 86.;

const FULLSCREEN_START: f32 = 12.;

pub const ICON_BUTTON_SIZE: f32 = 28.;

pub const COMPACT_ICON_BUTTON_SIZE: f32 = 24.;

const SMALL_ICON_BUTTON_SIZE: f32 = 18.;

const KEY_HINT_SIZE: f32 = 20.;

pub fn sidebar_toggle_left(window: &Window) -> Pixels {
    match window.is_fullscreen() {
        true => px(FULLSCREEN_START),
        false => px(WINDOW_BUTTONS_END),
    }
}

pub fn after_sidebar_toggle(window: &Window) -> Pixels {
    sidebar_toggle_left(window) + px(ICON_BUTTON_SIZE + 8.)
}

pub fn icon_button(
    id: impl Into<ElementId>,
    glyph: Icon,
    name: impl Into<SharedString>,
) -> Control {
    icon_button_in(theme::muted(), id, glyph, name)
}

pub fn icon_button_in(
    ink: Rgba,
    id: impl Into<ElementId>,
    glyph: Icon,
    name: impl Into<SharedString>,
) -> Control {
    icon_button_sized(ink, id, glyph, name, ICON_BUTTON_SIZE, theme::ICON_SIZE)
}

pub fn compact_icon_button(
    id: impl Into<ElementId>,
    glyph: Icon,
    name: impl Into<SharedString>,
) -> Control {
    icon_button_sized(
        theme::muted(),
        id,
        glyph,
        name,
        COMPACT_ICON_BUTTON_SIZE,
        theme::COMPACT_ICON_SIZE,
    )
}

pub fn small_icon_button(
    id: impl Into<ElementId>,
    glyph: Icon,
    name: impl Into<SharedString>,
) -> Control {
    icon_button_sized(
        theme::muted(),
        id,
        glyph,
        name,
        SMALL_ICON_BUTTON_SIZE,
        theme::SMALL_ICON_SIZE,
    )
}

fn icon_button_sized(
    ink: Rgba,
    id: impl Into<ElementId>,
    glyph: Icon,
    name: impl Into<SharedString>,
    size: f32,
    icon_size: f32,
) -> Control {
    icon_control(id, Role::Button, name)
        .flex_none()
        .size(px(size))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(theme::CONTROL_RADIUS))
        .hover(|style| style.bg(theme::hover()))
        .child(icon(glyph).size(px(icon_size)).text_color(ink))
}

pub fn icon_button_when(
    enabled: bool,
    id: impl Into<ElementId>,
    glyph: Icon,
    name: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Control {
    match enabled {
        true => icon_button(id, glyph, name).on_click(on_click),
        false => unavailable_icon_button(id, glyph, name),
    }
}

pub fn unavailable_icon_button(
    id: impl Into<ElementId>,
    glyph: Icon,
    name: impl Into<SharedString>,
) -> Control {
    icon_control(id, Role::Button, name)
        .unavailable()
        .flex_none()
        .size(px(ICON_BUTTON_SIZE))
        .flex()
        .items_center()
        .justify_center()
        .child(icon(glyph).text_color(theme::border()))
}

const SWITCH_WIDTH: f32 = 26.;
const SWITCH_HEIGHT: f32 = 16.;
const SWITCH_KNOB: f32 = 10.;

pub fn switch(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool) -> Control {
    let (outline, knob, ink) = match on {
        true => (theme::accent(), theme::accent(), theme::text()),
        false => (theme::muted(), theme::muted(), theme::muted()),
    };
    let label = label.into();
    control(id, Role::Switch, label.clone())
        .aria_toggled(Toggled::from(on))
        .flex_none()
        .flex()
        .items_center()
        .gap_1p5()
        .with_room_for_focus()
        .py_0p5()
        .rounded(px(theme::CONTROL_RADIUS))
        .text_size(px(theme::SMALL_SIZE))
        .text_color(ink)
        .hover(|style| style.text_color(theme::text()))
        .child(label)
        .child(
            div()
                .flex_none()
                .w(px(SWITCH_WIDTH))
                .h(px(SWITCH_HEIGHT))
                .px(px(2.))
                .flex()
                .items_center()
                .when(on, |track| track.justify_end())
                .rounded_full()
                .border_1()
                .border_color(outline)
                .child(div().size(px(SWITCH_KNOB)).rounded_full().bg(knob)),
        )
}

pub fn icon_switch(id: impl Into<ElementId>, glyph: Icon, name: &'static str, on: bool) -> Control {
    let (rest, ink) = match on {
        true => (theme::button(), theme::accent()),
        false => (theme::surface(), theme::muted()),
    };
    icon_control(id, Role::Switch, name)
        .aria_toggled(Toggled::from(on))
        .flex_none()
        .size(px(ICON_BUTTON_SIZE))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(theme::CONTROL_RADIUS))
        .bg(rest)
        .hover(move |style| {
            style.bg(match on {
                true => theme::button_hover(),
                false => theme::hover(),
            })
        })
        .child(icon(glyph).text_color(ink))
}

pub fn window_buttons_position() -> Point<Pixels> {
    point(px(16.), px(17.))
}

pub fn title_row() -> Div {
    div()
        .flex_none()
        .h(px(TITLE_BAR_HEIGHT))
        .flex()
        .items_center()
}

pub fn title_bar() -> Div {
    title_row().on_mouse_down(MouseButton::Left, |event, window, _| {
        press_title_bar(event, window)
    })
}

pub fn toolbar() -> Div {
    div()
        .flex_none()
        .h(px(TOOLBAR_HEIGHT))
        .flex()
        .items_center()
        .px_2()
        .border_b_1()
        .border_color(theme::border())
}

pub fn move_window_by_empty_space(event: &MouseDownEvent, window: &mut Window, _: &mut App) {
    if !window.default_prevented() {
        press_title_bar(event, window);
    }
}

#[cfg(not(test))]
fn press_title_bar(event: &MouseDownEvent, window: &Window) {
    match event.click_count {
        2 => window.titlebar_double_click(),
        _ => window.start_window_move(),
    }
}

#[cfg(test)]
thread_local! {
    static WINDOW_MOVES: Cell<usize> = const { Cell::new(0) };
}

#[cfg(test)]
fn press_title_bar(_: &MouseDownEvent, _: &Window) {
    WINDOW_MOVES.with(|moves| moves.set(moves.get() + 1));
}

#[cfg(test)]
pub fn window_moves() -> usize {
    WINDOW_MOVES.with(Cell::get)
}

const WINDOW_DRAG_START: f32 = 4.;

type OnPress = Box<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct TitleBarOverDialog {
    on_press: OnPress,
}

pub fn title_bar_over_dialog(
    on_press: impl Fn(&mut Window, &mut App) + 'static,
) -> TitleBarOverDialog {
    TitleBarOverDialog {
        on_press: Box::new(on_press),
    }
}

impl RenderOnce for TitleBarOverDialog {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let on_press = self.on_press;
        let pressed = window
            .use_keyed_state("title-bar-over-dialog", cx, |_, _| {
                Rc::new(Cell::new(None::<Point<Pixels>>))
            })
            .read(cx)
            .clone();
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(TITLE_BAR_HEIGHT))
            .on_mouse_down(MouseButton::Left, {
                let pressed = pressed.clone();
                move |event, _, cx| {
                    cx.stop_propagation();
                    pressed.set(Some(event.position));
                }
            })
            .on_mouse_move({
                let pressed = pressed.clone();
                move |event, window, _| {
                    let is_dragged = event.pressed_button == Some(MouseButton::Left)
                        && pressed.get().is_some_and(|start| {
                            (event.position - start).magnitude() > f64::from(WINDOW_DRAG_START)
                        });
                    if is_dragged {
                        pressed.set(None);
                        window.start_window_move();
                    }
                }
            })
            .on_mouse_up(MouseButton::Left, move |_, window, cx| {
                if pressed.take().is_some() {
                    on_press(window, cx);
                }
            })
    }
}

pub fn keep_double_click(event: &MouseDownEvent, _: &mut Window, cx: &mut App) {
    if event.click_count == 2 {
        cx.stop_propagation();
    }
}

pub fn disclosure(id: impl Into<ElementId>, name: impl Into<SharedString>, open: bool) -> Control {
    disclosure_in(theme::muted(), id, name, open).with_room_for_focus()
}

pub fn disclosure_in(
    ink: Rgba,
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    open: bool,
) -> Control {
    disclosure_line(ink, id, name, open).child(chevron(ink, open))
}

pub fn live_disclosure(
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    open: bool,
    words: impl IntoElement,
) -> Control {
    let ink = theme::muted();
    disclosure_line(ink, id, name, open)
        .with_room_for_focus()
        .child(working(px(theme::COMPACT_ICON_SIZE), ink))
        .child(words)
        .child(chevron(ink, open))
}

fn chevron(ink: Rgba, open: bool) -> Svg {
    let glyph = match open {
        true => Icon::ChevronDown,
        false => Icon::ChevronRight,
    };
    icon(glyph).size(px(theme::SMALL_ICON_SIZE)).text_color(ink)
}

fn disclosure_line(
    ink: Rgba,
    id: impl Into<ElementId>,
    name: impl Into<SharedString>,
    open: bool,
) -> Control {
    let state = match open {
        true => "expanded",
        false => "collapsed",
    };
    control(id, Role::DisclosureTriangle, name)
        .aria_expanded(open)
        .aria_value(state)
        .flex()
        .items_center()
        .gap_1p5()
        .py_1()
        .rounded(px(theme::CONTROL_RADIUS))
        .text_color(ink)
        .hover(|style| style.text_color(theme::text()))
}

pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Control {
    button_base(id, label).hover(|style| style.bg(theme::button_hover()))
}

pub fn choice_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    description: impl Into<SharedString>,
    picked: Option<bool>,
) -> Control {
    let (label, description) = (label.into(), description.into());
    let role = match picked {
        Some(_) => Role::CheckBox,
        None => Role::Button,
    };
    control(id, role, label.clone())
        .when_some(picked, |choice, picked| {
            choice.aria_toggled(Toggled::from(picked))
        })
        .when(!description.is_empty(), |choice| {
            choice.aria_description(description.clone())
        })
        .group("choice")
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .py_1p5()
        .rounded(px(theme::CONTROL_RADIUS))
        .bg(theme::button())
        .hover(|style| style.bg(theme::button_hover()))
        .text_size(px(theme::LABEL_SIZE))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(label)
                .when(!description.is_empty(), |text| {
                    text.child(
                        div()
                            .id("description")
                            .text_color(theme::muted())
                            .group_hover("choice", |style| style.text_color(theme::text()))
                            .child(description),
                    )
                }),
        )
        .children(picked.map(check_slot))
}

pub fn segments<T: Copy + PartialEq + 'static>(
    id: &'static str,
    name: &'static str,
    options: &[(T, &'static str)],
    chosen: T,
    on_choose: impl Fn(T, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let segments = options.iter().enumerate().map(|(index, &(option, label))| {
        let segment = control((id, index), Role::RadioButton, label)
            .px_3()
            .text_size(px(theme::LABEL_SIZE))
            .child(label);
        (option, segment)
    });
    segment_track(id, name, segments, chosen, on_choose)
}

pub fn icon_segments<T: Copy + PartialEq + 'static>(
    id: &'static str,
    name: &'static str,
    options: &[(T, Icon, &'static str)],
    chosen: T,
    on_choose: impl Fn(T, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let segments = options
        .iter()
        .enumerate()
        .map(|(index, &(option, glyph, label))| {
            let ink = match option == chosen {
                true => theme::text(),
                false => theme::muted(),
            };
            let segment = icon_control((id, index), Role::RadioButton, label)
                .px_2()
                .child(
                    icon(glyph)
                        .size(px(theme::COMPACT_ICON_SIZE))
                        .text_color(ink),
                );
            (option, segment)
        });
    segment_track(id, name, segments, chosen, on_choose)
}

fn segment_track<T: Copy + PartialEq + 'static>(
    id: &'static str,
    name: &'static str,
    segments: impl Iterator<Item = (T, Control)>,
    chosen: T,
    on_choose: impl Fn(T, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let on_choose = Rc::new(on_choose);
    div()
        .id(id)
        .role(Role::RadioGroup)
        .aria_label(name)
        .flex()
        .flex_none()
        .p_0p5()
        .gap_0p5()
        .rounded(px(theme::CARD_RADIUS))
        .bg(theme::button())
        .children(segments.map(|(option, segment)| {
            let on_choose = on_choose.clone();
            segment
                .aria_toggled(Toggled::from(option == chosen))
                .py_1()
                .rounded(px(theme::CONTROL_RADIUS))
                .map(|segment| match option == chosen {
                    true => segment.bg(theme::surface()),
                    false => segment
                        .text_color(theme::muted())
                        .hover(|style| style.text_color(theme::text())),
                })
                .on_click(move |_, window, cx| on_choose(option, window, cx))
        }))
}

pub fn danger_button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Control {
    button_base(id, label)
        .text_color(theme::danger())
        .hover(|style| style.bg(theme::removed()))
}

fn button_base(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Control {
    let label = label.into();
    control(id, Role::Button, label.clone())
        .flex_none()
        .px_3()
        .py_1p5()
        .rounded(px(theme::CONTROL_RADIUS))
        .bg(theme::button())
        .text_size(px(theme::LABEL_SIZE))
        .child(label)
}

pub fn quiet_icon_button(
    id: impl Into<ElementId>,
    glyph: Icon,
    label: impl Into<SharedString>,
) -> Control {
    quiet_icon_button_in(theme::muted(), id, glyph, label)
}

pub fn quiet_icon_button_in(
    ink: Rgba,
    id: impl Into<ElementId>,
    glyph: Icon,
    label: impl Into<SharedString>,
) -> Control {
    let label = label.into();
    control(id, Role::Button, label.clone())
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .py_1p5()
        .rounded(px(theme::SMALL_RADIUS))
        .text_size(px(theme::LABEL_SIZE))
        .text_color(ink)
        .hover(|style| style.bg(theme::hover()).text_color(theme::text()))
        .child(icon(glyph).text_color(ink))
        .child(label)
}

pub fn key_hint(key: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .min_w(px(KEY_HINT_SIZE))
        .h(px(KEY_HINT_SIZE))
        .px_1()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(theme::SMALL_RADIUS))
        .border_1()
        .border_color(theme::border())
        .text_size(px(theme::SMALL_SIZE))
        .text_color(theme::muted())
        .child(key.into())
}

pub fn title_text(title: impl Into<SharedString>) -> Div {
    let mut text = div().min_w_0().overflow_hidden().whitespace_nowrap();
    text.text_style().text_overflow = Some(TextOverflow::TruncateMiddle("\u{2026}".into()));
    text.child(title.into())
}

const CHIP_HEIGHT: f32 = 48.;

const CHIP_MAX_WIDTH: f32 = 240.;

const CHIP_IMAGE_SIZE: f32 = 38.;

pub fn chip_image(source: impl Into<ImageSource>) -> Img {
    img(source)
        .flex_none()
        .size(px(CHIP_IMAGE_SIZE))
        .rounded(px(theme::SMALL_RADIUS))
        .object_fit(ObjectFit::Cover)
}

pub fn chip_icon(glyph: Icon) -> Div {
    div()
        .flex_none()
        .pl_2()
        .child(icon(glyph).text_color(theme::muted()))
}

pub fn attachment_chip(
    lead: impl IntoElement,
    name: impl Into<SharedString>,
    detail: Option<String>,
) -> Div {
    div()
        .flex_none()
        .h(px(CHIP_HEIGHT))
        .max_w(px(CHIP_MAX_WIDTH))
        .flex()
        .items_center()
        .gap_2()
        .p_1()
        .pr_2()
        .rounded(px(theme::CARD_RADIUS))
        .border_1()
        .border_color(theme::border())
        .bg(theme::background())
        .child(lead)
        .child(
            div()
                .min_w_0()
                .flex()
                .flex_col()
                .child(title_text(name).text_size(px(theme::LABEL_SIZE)))
                .children(detail.map(|detail| {
                    title_text(detail)
                        .text_size(px(theme::SMALL_SIZE))
                        .text_color(theme::muted())
                })),
        )
}

pub fn centered_words(words: impl IntoElement) -> Div {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .p_6()
        .child(
            div()
                .max_w(px(CENTERED_WORDS_WIDTH))
                .text_center()
                .text_color(theme::muted())
                .child(words),
        )
}

pub fn problem_banner(message: SharedString) -> Div {
    div()
        .bg(theme::background())
        .px_4()
        .py_2()
        .border_t_1()
        .border_color(theme::border())
        .text_size(px(theme::LABEL_SIZE))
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

    #[test]
    fn text_sizes_come_from_the_theme() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        for size in ["xs", "sm"] {
            let scaled = [".text_", size, "("].concat();
            let offenders: Vec<_> = files
                .iter()
                .filter(|path| fs::read_to_string(path).unwrap().contains(&scaled))
                .collect();
            assert!(
                offenders.is_empty(),
                "{scaled}) is smaller than any size in the theme: {offenders:?}"
            );
        }
    }

    #[test]
    fn radii_come_from_the_theme() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        for step in ["xs", "sm", "md", "lg", "xl", "2xl", "3xl"] {
            let scaled = [".rounded_", step, "("].concat();
            let offenders: Vec<_> = files
                .iter()
                .filter(|path| fs::read_to_string(path).unwrap().contains(&scaled))
                .collect();
            assert!(
                offenders.is_empty(),
                "{scaled}) is not one of the theme's radii: {offenders:?}"
            );
        }
    }

    #[test]
    fn third_party_widgets_stay_in_ui() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let ui = src.join("ui");
        let mut files = Vec::new();
        rust_files(&src, &mut files);
        assert!(files.len() > 3, "expected to find the app's sources");

        for part in ["component", "base"] {
            let library = ["gpui", part].join("_");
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
}
