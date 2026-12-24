use gpui::{
    AnyElement, App, Context, Div, ElementId, Entity, Pixels, Role, ScrollStrategy, SharedString,
    Size, Stateful, Toggled, UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};
use polar_core::{Model, Query};

use crate::theme;
use crate::ui::{self, Control, Icon, LineInput, LineInputEvent, check_slot, control, icon};

const ROW_HEIGHT: f32 = 28.;

const SEARCH_HEIGHT: f32 = 36.;

const LIST_PADDING: f32 = 4.;

const BORDERS: f32 = 2.;

pub fn height_for(rows: usize) -> f32 {
    SEARCH_HEIGHT + LIST_PADDING * 2. + ROW_HEIGHT * rows as f32 + BORDERS
}

pub trait Searchable {
    fn matches(&self, query: &Query) -> bool;
}

impl Searchable for Model {
    fn matches(&self, query: &Query) -> bool {
        Model::matches(self, query)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Searched<T> {
    Chose(T),
    Cancelled,
}

pub struct ListSearch {
    input: Entity<LineInput>,
    query: Option<Query>,
    cursor: usize,
    scroll: UniformListScrollHandle,
}

impl ListSearch {
    pub fn new<V>(placeholder: &'static str, window: &mut Window, cx: &mut Context<V>) -> Self {
        Self {
            input: cx.new(|cx| LineInput::new(placeholder, window, cx)),
            query: None,
            cursor: 0,
            scroll: UniformListScrollHandle::new(),
        }
    }

    pub fn input(&self) -> &Entity<LineInput> {
        &self.input
    }

    pub fn clear(&mut self, window: &mut Window, cx: &mut App) {
        self.query = None;
        self.input
            .update(cx, |input, cx| input.set_text("", window, cx));
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    pub fn rest_on<T: Searchable>(&mut self, items: &[T], is_current: impl Fn(&T) -> bool) {
        let at = self.found(items).into_iter().position(is_current);
        self.move_to(at.unwrap_or(0));
    }

    pub fn handle<T: Searchable + Clone>(
        &mut self,
        event: &LineInputEvent,
        items: &[T],
    ) -> Option<Searched<T>> {
        match event {
            LineInputEvent::Changed(text) => {
                let query = Query::parse(text);
                if query != self.query {
                    self.query = query;
                    self.move_to(0);
                }
                None
            }
            LineInputEvent::Stepped(step) => {
                let last = self.found(items).len().saturating_sub(1);
                self.move_to(self.cursor.saturating_add_signed(*step).min(last));
                None
            }
            LineInputEvent::Submitted(_) => self
                .found(items)
                .get(self.cursor)
                .map(|item| Searched::Chose((*item).clone())),
            LineInputEvent::Cancelled => Some(Searched::Cancelled),
        }
    }

    fn found<'a, T: Searchable>(&self, items: &'a [T]) -> Vec<&'a T> {
        items
            .iter()
            .filter(|item| self.query.as_ref().is_none_or(|query| item.matches(query)))
            .collect()
    }

    fn move_to(&mut self, index: usize) {
        self.cursor = index;
        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
    }

    pub fn field(&self) -> Div {
        div()
            .flex_none()
            .h(px(SEARCH_HEIGHT))
            .flex()
            .items_center()
            .gap_2()
            .px(px(14.))
            .border_b_1()
            .border_color(theme::border())
            .child(icon(Icon::Search).text_color(theme::muted()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .ml(px(-ui::LINE_INPUT_PADDING))
                    .child(self.input.clone()),
            )
    }

    pub fn rows<T: Searchable + Clone + 'static>(
        &self,
        id: &'static str,
        items: &[T],
        none_found: &'static str,
        render: impl Fn(usize, &T) -> Control + 'static,
    ) -> AnyElement {
        let found: Vec<T> = self.found(items).into_iter().cloned().collect();
        if found.is_empty() {
            return div()
                .px_2p5()
                .py_1()
                .text_color(theme::muted())
                .child(none_found)
                .into_any_element();
        }
        let cursor = self.cursor;
        uniform_list(id, found.len(), move |range, _, _| {
            range
                .filter_map(|index| Some((index, found.get(index)?)))
                .map(|(index, item)| {
                    render(index, item)
                        .reached_by_arrows()
                        .when(index == cursor, |row| row.bg(theme::button()))
                })
                .collect()
        })
        .size_full()
        .track_scroll(&self.scroll)
        .into_any_element()
    }
}

pub fn frame(id: &'static str, name: &'static str, size: Size<Pixels>) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Group)
        .aria_label(name)
        .w(size.width)
        .h(size.height)
        .flex()
        .flex_col()
        .rounded(px(theme::PANEL_RADIUS))
        .border_1()
        .border_color(theme::border())
        .bg(theme::surface())
        .shadow_lg()
        .text_size(px(theme::LABEL_SIZE))
        .text_color(theme::text())
}

pub fn list(id: &'static str, name: &'static str, rows: AnyElement) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Menu)
        .aria_label(name)
        .flex_1()
        .min_h_0()
        .p(px(LIST_PADDING))
        .child(rows)
}

pub fn row(
    id: impl Into<ElementId>,
    name: SharedString,
    spoken: SharedString,
    detail: Option<Div>,
    figure: Option<Div>,
    selected: bool,
) -> Control {
    control(id, Role::MenuItemRadio, spoken)
        .aria_toggled(Toggled::from(selected))
        .w_full()
        .h(px(ROW_HEIGHT))
        .flex()
        .items_center()
        .gap_2()
        .px_2p5()
        .rounded(px(theme::CONTROL_RADIUS))
        .hover(|style| style.bg(theme::button()))
        .child(div().truncate().child(name))
        .children(detail.map(|detail| detail.flex_none().text_size(px(theme::SMALL_SIZE))))
        .child(div().flex_1())
        .children(figure.map(|figure| figure.flex_none().text_size(px(theme::SMALL_SIZE))))
        .child(check_slot(selected))
}
