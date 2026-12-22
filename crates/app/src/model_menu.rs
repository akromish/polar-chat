use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, Div, ElementId, Entity, Role, ScrollStrategy, SharedString, Stateful,
    Toggled, UniformListScrollHandle, Window, div, prelude::*, px, uniform_list,
};
use polar_core::{Effort, HarnessId, Model, ModelPick, Query};

use crate::composer;
use crate::theme;
use crate::ui::{
    self, Control, Icon, LineInput, LineInputEvent, SliderEvent, control, harness_logo, icon,
    icon_control, nearest_stop, slider, stop_position, switch,
};

const MENU_WIDTH: f32 = 320.;

const LIST_MAX_HEIGHT: f32 = 320.;

const ROW_HEIGHT: f32 = 28.;

const SEARCH_HEIGHT: f32 = 36.;

const EFFORT_LABEL_WIDTH: f32 = 40.;

const DEFAULT: &str = "Default";

pub enum ModelMenuEvent {
    Browse(HarnessId),
    Model(HarnessId, Option<String>),
    Effort(SliderEvent),
    Toggle(String),
}

pub struct ModelSearch {
    input: Entity<LineInput>,
    query: Option<Query>,
    cursor: usize,
    scroll: UniformListScrollHandle,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Searched {
    Chose(String),
    Cancelled,
}

impl ModelSearch {
    pub fn new<T>(window: &mut Window, cx: &mut Context<T>) -> Self {
        Self {
            input: cx.new(|cx| LineInput::new("Search models", window, cx)),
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

    pub fn rest_on(&mut self, models: &[Model], selected: Option<&str>) {
        let at = self
            .found(models)
            .iter()
            .position(|model| Some(model.id.as_str()) == selected);
        self.move_to(at.unwrap_or(0));
    }

    pub fn handle(&mut self, event: &LineInputEvent, models: &[Model]) -> Option<Searched> {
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
                let last = self.found(models).len().saturating_sub(1);
                self.move_to(self.cursor.saturating_add_signed(*step).min(last));
                None
            }
            LineInputEvent::Submitted(_) => self
                .found(models)
                .get(self.cursor)
                .map(|model| Searched::Chose(model.id.clone())),
            LineInputEvent::Cancelled => Some(Searched::Cancelled),
        }
    }

    fn found<'a>(&self, models: &'a [Model]) -> Vec<&'a Model> {
        models
            .iter()
            .filter(|model| self.query.as_ref().is_none_or(|query| model.matches(query)))
            .collect()
    }

    fn move_to(&mut self, index: usize) {
        self.cursor = index;
        self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
    }
}

pub struct RailItem {
    pub id: HarnessId,
    pub name: String,
}

pub struct ModelMenu<'a> {
    pub rail: Vec<RailItem>,
    pub current: HarnessId,
    pub browsing: HarnessId,
    pub browsing_name: String,
    pub browsing_models: &'a [Model],
    pub current_models: &'a [Model],
    pub pick: &'a ModelPick,
    pub effort_drag: Option<f32>,
    pub search: &'a ModelSearch,
}

type OnEvent = Rc<dyn Fn(&ModelMenuEvent, &mut Window, &mut App)>;

pub fn trigger(
    id: impl Into<ElementId>,
    harness: &HarnessId,
    harness_name: &str,
    models: &[Model],
    pick: &ModelPick,
) -> Control {
    let logo = harness_logo(harness.as_str());
    let (label, detail, color) = match pick.model(models) {
        Some(model) => {
            let mut detail: Vec<&str> = Vec::new();
            detail.extend(pick.effort(models).map(composer::effort_label));
            detail.extend(
                model
                    .toggles
                    .iter()
                    .filter(|toggle| pick.is_on(models, &toggle.id))
                    .map(|toggle| toggle.name.as_str()),
            );
            let detail = (!detail.is_empty()).then(|| detail.join(" \u{b7} ").into());
            (model.name.clone(), detail, theme::text())
        }
        None => (harness_name.to_owned(), None, theme::muted()),
    };
    composer::picker(id, "Model", logo, label, detail, color)
}

pub fn released_effort(models: &[Model], pick: &ModelPick, position: f32) -> Option<Effort> {
    let levels = pick.effort_choices(models);
    levels.get(nearest_stop(position, levels.len())).copied()
}

impl ModelMenu<'_> {
    pub fn render(
        self,
        on_event: impl Fn(&ModelMenuEvent, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        let on_event: OnEvent = Rc::new(on_event);
        let on_current = self.browsing == self.current;

        let rail = (self.rail.len() > 1).then(|| {
            div()
                .id("harnesses")
                .role(Role::RadioGroup)
                .aria_label("Harness")
                .flex_none()
                .flex()
                .flex_col()
                .gap_1()
                .p_1()
                .border_r_1()
                .border_color(theme::border())
                .children(self.rail.iter().enumerate().map(|(index, item)| {
                    let mark = match harness_logo(item.id.as_str()) {
                        Some(logo) => logo.into_any_element(),
                        None => {
                            let initial: String = item.name.chars().take(1).collect();
                            div()
                                .text_size(px(theme::SMALL_SIZE))
                                .text_color(theme::muted())
                                .child(initial)
                                .into_any_element()
                        }
                    };
                    let id = item.id.clone();
                    let on_event = on_event.clone();
                    icon_control(("rail", index), Role::RadioButton, item.name.clone())
                        .aria_toggled(Toggled::from(item.id == self.browsing))
                        .size_7()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(theme::CONTROL_RADIUS))
                        .when(item.id == self.browsing, |item| item.bg(theme::button()))
                        .hover(|style| style.bg(theme::button()))
                        .on_click(move |_, window, cx| {
                            on_event(&ModelMenuEvent::Browse(id.clone()), window, cx)
                        })
                        .child(mark)
                }))
        });

        let models = match self.browsing_models.is_empty() {
            true => {
                let harness = self.browsing.clone();
                let on_event = on_event.clone();
                row(
                    "harness-only",
                    self.browsing_name.clone().into(),
                    false,
                    on_current,
                )
                .on_click(move |_, window, cx| {
                    on_event(&ModelMenuEvent::Model(harness.clone(), None), window, cx)
                })
                .into_any_element()
            }
            false => self.model_list(on_current, &on_event),
        };
        let search = (!self.browsing_models.is_empty()).then(|| self.search_field());

        div()
            .id("model-menu")
            .role(Role::Group)
            .aria_label("Model")
            .w(px(MENU_WIDTH))
            .flex()
            .flex_col()
            .rounded(px(theme::PANEL_RADIUS))
            .border_1()
            .border_color(theme::border())
            .bg(theme::surface())
            .shadow_lg()
            .text_size(px(theme::LABEL_SIZE))
            .text_color(theme::text())
            .child(
                div().flex().children(rail).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .children(search)
                        .child(
                            div()
                                .id("model-list")
                                .role(Role::Menu)
                                .aria_label("Models")
                                .p_1()
                                .child(models),
                        ),
                ),
            )
            .children(self.run_options(&on_event))
    }

    fn search_field(&self) -> Div {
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
                    .child(self.search.input.clone()),
            )
    }

    fn model_list(&self, on_current: bool, on_event: &OnEvent) -> AnyElement {
        let height = px((self.browsing_models.len() as f32 * ROW_HEIGHT).min(LIST_MAX_HEIGHT));
        let found: Vec<Model> = self
            .search
            .found(self.browsing_models)
            .into_iter()
            .cloned()
            .collect();
        if found.is_empty() {
            return div()
                .h(height)
                .px_2p5()
                .py_1()
                .text_color(theme::muted())
                .child("No models found")
                .into_any_element();
        }
        let selected = self
            .pick
            .model(self.current_models)
            .filter(|_| on_current)
            .map(|model| model.id.clone());
        let cursor = self.search.cursor;
        let harness = self.browsing.clone();
        let on_event = on_event.clone();
        uniform_list("models", found.len(), move |range, _, _| {
            range
                .filter_map(|index| Some((index, found.get(index)?)))
                .map(|(index, model)| {
                    let event = ModelMenuEvent::Model(harness.clone(), Some(model.id.clone()));
                    let on_event = on_event.clone();
                    row(
                        ("model", index),
                        model.name.clone().into(),
                        model.is_default,
                        selected.as_ref() == Some(&model.id),
                    )
                    .reached_by_arrows()
                    .when(index == cursor, |row| row.bg(theme::button()))
                    .on_click(move |_, window, cx| on_event(&event, window, cx))
                })
                .collect()
        })
        .h(height)
        .track_scroll(&self.search.scroll)
        .into_any_element()
    }

    fn run_options(&self, on_event: &OnEvent) -> Option<Div> {
        let models = self.current_models;
        let model = self.pick.model(models)?;
        if model.efforts.is_empty() && model.toggles.is_empty() {
            return None;
        }
        let levels = model.efforts.as_slice();
        let effort_control = self.pick.effort(models).map(|effort| {
            let selected = levels.iter().position(|level| *level == effort);
            let position = self
                .effort_drag
                .unwrap_or_else(|| stop_position(selected.unwrap_or(0), levels.len()));
            let shown = levels
                .get(nearest_stop(position, levels.len()))
                .copied()
                .unwrap_or(effort);
            let marked = model
                .default_effort
                .and_then(|default| levels.iter().position(|level| *level == default));
            let on_event = on_event.clone();
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_none()
                        .w(px(EFFORT_LABEL_WIDTH))
                        .child(composer::effort_label(shown)),
                )
                .child(slider(
                    "Reasoning",
                    composer::effort_name(shown),
                    levels.len(),
                    position,
                    marked,
                    self.effort_drag.is_some(),
                    move |event: &SliderEvent, window: &mut Window, cx: &mut App| {
                        on_event(&ModelMenuEvent::Effort(*event), window, cx)
                    },
                ))
        });

        let toggles = model.toggles.iter().enumerate().map(|(index, toggle)| {
            let id = toggle.id.clone();
            let on = self.pick.is_on(models, &toggle.id);
            let on_event = on_event.clone();
            switch(("toggle", index), toggle.name.clone(), on).on_click(move |_, window, cx| {
                on_event(&ModelMenuEvent::Toggle(id.clone()), window, cx)
            })
        });

        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .px_2p5()
                .py_2()
                .border_t_1()
                .border_color(theme::border())
                .children(effort_control)
                .child(div().flex().items_center().gap_2().children(toggles)),
        )
    }
}

fn default_badge() -> Div {
    div()
        .flex_none()
        .text_size(px(theme::SMALL_SIZE))
        .text_color(theme::aurora())
        .child(DEFAULT)
}

fn row(id: impl Into<ElementId>, name: SharedString, is_default: bool, selected: bool) -> Control {
    let spoken = match is_default {
        true => format!("{name}, {DEFAULT}").into(),
        false => name.clone(),
    };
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
        .when(is_default, |row| row.child(default_badge()))
        .child(div().flex_1())
        .child(div().flex_none().size_4().when(selected, |mark| {
            mark.child(icon(Icon::Check).text_color(theme::accent()))
        }))
}
