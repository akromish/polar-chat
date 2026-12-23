use std::rc::Rc;

use gpui::{
    AnyElement, App, Div, ElementId, Role, SharedString, Stateful, Toggled, Window, div,
    prelude::*, px,
};
use polar_core::{Effort, HarnessId, Model, ModelPick};

use crate::composer;
use crate::search_menu::{self, ListSearch};
use crate::theme;
use crate::ui::{
    Control, SliderEvent, harness_logo, icon_control, nearest_stop, slider, stop_position, switch,
};

const EFFORT_LABEL_WIDTH: f32 = 40.;

const DEFAULT: &str = "Default";

pub enum ModelMenuEvent {
    Browse(HarnessId),
    Model(HarnessId, Option<String>),
    Effort(SliderEvent),
    Toggle(String),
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
    pub search: &'a ListSearch,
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
        let search = (!self.browsing_models.is_empty()).then(|| self.search.field());

        search_menu::frame("model-menu", "Model")
            .child(
                div().flex_1().min_h_0().flex().children(rail).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .children(search)
                        .child(search_menu::list("model-list", "Models", models)),
                ),
            )
            .children(self.run_options(&on_event))
    }

    fn model_list(&self, on_current: bool, on_event: &OnEvent) -> AnyElement {
        let selected = self
            .pick
            .model(self.current_models)
            .filter(|_| on_current)
            .map(|model| model.id.clone());
        let harness = self.browsing.clone();
        let on_event = on_event.clone();
        let models = self.browsing_models;
        self.search
            .rows("models", models, "No models found", move |index, model| {
                let event = ModelMenuEvent::Model(harness.clone(), Some(model.id.clone()));
                let on_event = on_event.clone();
                row(
                    ("model", index),
                    model.name.clone().into(),
                    model.is_default,
                    selected.as_ref() == Some(&model.id),
                )
                .on_click(move |_, window, cx| on_event(&event, window, cx))
            })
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
                .flex_none()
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

fn row(id: impl Into<ElementId>, name: SharedString, is_default: bool, selected: bool) -> Control {
    let (spoken, badge) = match is_default {
        true => (
            format!("{name}, {DEFAULT}").into(),
            Some(div().text_color(theme::aurora()).child(DEFAULT)),
        ),
        false => (name.clone(), None),
    };
    search_menu::row(id, name, spoken, badge, selected)
}
