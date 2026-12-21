use std::rc::Rc;

use gpui::{App, Div, ElementId, SharedString, Stateful, Window, div, prelude::*, px};
use polar_core::{Effort, HarnessId, Model, ModelPick};

use crate::composer;
use crate::theme;
use crate::ui::{Icon, SliderEvent, harness_logo, icon, nearest_stop, slider, stop_position};

const MENU_WIDTH: f32 = 400.;

const EFFORT_LABEL_WIDTH: f32 = 40.;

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
}

type OnEvent = Rc<dyn Fn(&ModelMenuEvent, &mut Window, &mut App)>;

pub fn trigger(
    id: impl Into<ElementId>,
    harness: &HarnessId,
    harness_name: &str,
    models: &[Model],
    pick: &ModelPick,
) -> Stateful<Div> {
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
    composer::picker(id, logo, label, detail, color)
}

pub fn released_effort(models: &[Model], pick: &ModelPick, position: f32) -> Option<Effort> {
    let levels = pick.effort_choices(models);
    levels.get(nearest_stop(position, levels.len())).copied()
}

impl ModelMenu<'_> {
    pub fn render(
        self,
        on_event: impl Fn(&ModelMenuEvent, &mut Window, &mut App) + 'static,
    ) -> Div {
        let on_event: OnEvent = Rc::new(on_event);
        let on_current = self.browsing == self.current;

        let rail = (self.rail.len() > 1).then(|| {
            div()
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
                                .text_xs()
                                .text_color(theme::muted())
                                .child(initial)
                                .into_any_element()
                        }
                    };
                    let id = item.id.clone();
                    let on_event = on_event.clone();
                    div()
                        .id(("rail", index))
                        .size_7()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_md()
                        .cursor_pointer()
                        .when(item.id == self.browsing, |item| item.bg(theme::button()))
                        .hover(|style| style.bg(theme::button()))
                        .on_click(move |_, window, cx| {
                            on_event(&ModelMenuEvent::Browse(id.clone()), window, cx)
                        })
                        .child(mark)
                }))
        });

        let selected_model = self.pick.model(self.current_models).map(|model| &model.id);
        let model_rows: Vec<_> = match self.browsing_models.is_empty() {
            true => {
                let harness = self.browsing.clone();
                let on_event = on_event.clone();
                vec![
                    row(
                        "harness-only",
                        self.browsing_name.clone().into(),
                        false,
                        on_current,
                    )
                    .on_click(move |_, window, cx| {
                        on_event(&ModelMenuEvent::Model(harness.clone(), None), window, cx)
                    }),
                ]
            }
            false => self
                .browsing_models
                .iter()
                .enumerate()
                .map(|(index, model)| {
                    let harness = self.browsing.clone();
                    let id = model.id.clone();
                    let selected = on_current && selected_model == Some(&model.id);
                    let on_event = on_event.clone();
                    row(
                        ("model", index),
                        model.name.clone().into(),
                        model.is_default,
                        selected,
                    )
                    .on_click(move |_, window, cx| {
                        let event = ModelMenuEvent::Model(harness.clone(), Some(id.clone()));
                        on_event(&event, window, cx)
                    })
                })
                .collect(),
        };

        div()
            .w(px(MENU_WIDTH))
            .flex()
            .flex_col()
            .rounded_lg()
            .border_1()
            .border_color(theme::border())
            .bg(theme::surface())
            .shadow_lg()
            .text_sm()
            .text_color(theme::text())
            .child(
                div().flex().children(rail).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .p_1()
                        .children(model_rows),
                ),
            )
            .children(self.run_options(&on_event))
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
            div()
                .id(("toggle", index))
                .flex_none()
                .px_2()
                .py_0p5()
                .rounded_md()
                .border_1()
                .cursor_pointer()
                .text_xs()
                .when(on, |chip| {
                    chip.border_color(theme::accent())
                        .text_color(theme::accent())
                })
                .when(!on, |chip| {
                    chip.border_color(theme::border())
                        .text_color(theme::muted())
                        .hover(|style| style.text_color(theme::text()))
                })
                .on_click(move |_, window, cx| {
                    on_event(&ModelMenuEvent::Toggle(id.clone()), window, cx)
                })
                .child(SharedString::from(toggle.name.clone()))
        });

        Some(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_2p5()
                .py_2()
                .border_t_1()
                .border_color(theme::border())
                .children(effort_control)
                .child(div().flex_1())
                .children(toggles),
        )
    }
}

fn default_badge() -> Div {
    div()
        .flex_none()
        .text_xs()
        .text_color(theme::aurora())
        .child("Default")
}

fn row(
    id: impl Into<ElementId>,
    name: SharedString,
    is_default: bool,
    selected: bool,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_2()
        .px_2p5()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .hover(|style| style.bg(theme::button()))
        .child(div().truncate().child(name))
        .when(is_default, |row| row.child(default_badge()))
        .child(div().flex_1())
        .child(div().flex_none().size_4().when(selected, |mark| {
            mark.child(icon(Icon::Check).text_color(theme::accent()))
        }))
}
