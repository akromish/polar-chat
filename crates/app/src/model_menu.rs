use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, ElementId, Entity, MouseDownEvent, Role,
    SharedString, Stateful, Toggled, Window, div, prelude::*, px, size,
};
use polar_core::{
    CodingScores, Effort, Harness, HarnessId, Model, ModelPick, SCORES_BY, SCORES_BY_URL,
};

use crate::composer;
use crate::search_menu::{self, ListSearch, Searched};
use crate::theme;
use crate::ui::{
    Control, LineInput, LineInputEvent, Placement, SliderEvent, control, harness_logo,
    icon_control, nearest_stop, popup, slider, stop_position, switch,
};

const MENU_WIDTH: f32 = 380.;

const MOST_ROWS: usize = 6;

const OPTIONS_HEIGHT: f32 = 36.;

const SOURCE_HEIGHT: f32 = 24.;

const SOURCE_LINE: f32 = 18.;

const EFFORT_LABEL_WIDTH: f32 = 40.;

const DEFAULT: &str = "Default";

const NO_MODELS: &str = "None of your harnesses can do this";

pub enum ModelMenuEvent {
    Browse(HarnessId),
    Model(HarnessId, Option<String>),
    Effort(SliderEvent),
    Toggle(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Model(HarnessId, Option<String>),
    Effort(Effort),
    Toggle(String, bool),
}

pub struct RailItem {
    pub id: HarnessId,
    pub name: String,
}

impl RailItem {
    pub fn of(harness: &Arc<dyn Harness>) -> Self {
        Self {
            id: harness.id(),
            name: harness.name().to_owned(),
        }
    }
}

pub struct Offer<'a> {
    pub harnesses: Vec<RailItem>,
    pub models: &'a BTreeMap<HarnessId, Vec<Model>>,
    pub current: HarnessId,
    pub current_name: String,
    pub is_off: bool,
    pub pick: ModelPick,
    pub scores: Rc<CodingScores>,
}

impl Offer<'_> {
    fn models_of(&self, harness: &HarnessId) -> &[Model] {
        self.models.get(harness).map_or(&[], Vec::as_slice)
    }

    fn current_models(&self) -> &[Model] {
        self.models_of(&self.current)
    }

    fn offers_current(&self) -> bool {
        self.harnesses.iter().any(|item| item.id == self.current)
    }

    fn is_scored(&self) -> bool {
        self.harnesses
            .iter()
            .flat_map(|item| self.models_of(&item.id))
            .any(|model| self.scores.of(model).is_some())
    }

    pub fn menu_height(&self) -> f32 {
        let models = || self.harnesses.iter().map(|item| self.models_of(&item.id));
        let longest = models().map(<[Model]>::len).max().unwrap_or(0);
        let beside_the_rail = self.harnesses.len().saturating_sub(1);
        let rows = longest.min(MOST_ROWS).max(beside_the_rail).max(1);
        let options = match models().flatten().any(Model::has_options) {
            true => OPTIONS_HEIGHT,
            false => 0.,
        };
        let source = match self.is_scored() {
            true => SOURCE_HEIGHT,
            false => 0.,
        };
        search_menu::height_for(rows) + source + options
    }

    pub fn has_choices(&self) -> bool {
        match self.harnesses.as_slice() {
            [] => false,
            [only] => only.id != self.current || !self.current_models().is_empty(),
            _ => true,
        }
    }
}

pub struct ModelPicker {
    browsing: Option<HarnessId>,
    effort_drag: Option<f32>,
    search: ListSearch,
}

impl ModelPicker {
    pub fn new<V>(window: &mut Window, cx: &mut Context<V>) -> Self {
        Self {
            browsing: None,
            effort_drag: None,
            search: ListSearch::new("Search models", window, cx),
        }
    }

    pub fn input(&self) -> &Entity<LineInput> {
        self.search.input()
    }

    #[cfg(test)]
    pub(crate) fn effort_drag(&self) -> Option<f32> {
        self.effort_drag
    }

    pub fn open(&mut self, offer: &Offer, window: &mut Window, cx: &mut App) {
        self.close();
        self.search.clear(window, cx);
        self.show(offer, window, cx);
    }

    pub fn close(&mut self) {
        self.browsing = None;
        self.effort_drag = None;
    }

    fn browsed(&self, offer: &Offer) -> HarnessId {
        let first = || offer.harnesses.first().map(|item| item.id.clone());
        self.browsing
            .clone()
            .or_else(|| first().filter(|_| !offer.offers_current()))
            .unwrap_or_else(|| offer.current.clone())
    }

    fn show(&mut self, offer: &Offer, window: &mut Window, cx: &mut App) {
        let browsed = self.browsed(offer);
        let models = offer.models_of(&browsed);
        let selected = offer
            .pick
            .model(models)
            .filter(|_| browsed == offer.current && !offer.is_off);
        self.search.rest_on(models, |model| {
            Some(&model.id) == selected.map(|model| &model.id)
        });
        if !models.is_empty() {
            self.search.focus(window, cx);
        }
    }

    pub fn handle(
        &mut self,
        event: &ModelMenuEvent,
        offer: &Offer,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Change> {
        match event {
            ModelMenuEvent::Browse(harness) => {
                self.browsing = Some(harness.clone());
                self.show(offer, window, cx);
                None
            }
            ModelMenuEvent::Model(harness, model) => {
                let models = offer.models_of(harness);
                self.browsing = Some(harness.clone());
                self.search
                    .rest_on(models, |listed| Some(&listed.id) == model.as_ref());
                if !models.is_empty() {
                    self.search.focus(window, cx);
                }
                Some(Change::Model(harness.clone(), model.clone()))
            }
            ModelMenuEvent::Effort(SliderEvent::Moved(position)) => {
                self.effort_drag = Some(*position);
                None
            }
            ModelMenuEvent::Effort(SliderEvent::Released(position)) => {
                self.effort_drag = None;
                let levels = offer.pick.effort_choices(offer.current_models());
                let level = levels.get(nearest_stop(*position, levels.len()))?;
                Some(Change::Effort(*level))
            }
            ModelMenuEvent::Toggle(toggle) => {
                let on = offer.pick.is_on(offer.current_models(), toggle);
                Some(Change::Toggle(toggle.clone(), !on))
            }
        }
    }

    pub fn typed(&mut self, event: &LineInputEvent, offer: &Offer) -> Option<Searched<Change>> {
        let browsed = self.browsed(offer);
        let searched = self.search.handle(event, offer.models_of(&browsed))?;
        Some(match searched {
            Searched::Chose(model) => Searched::Chose(Change::Model(browsed, Some(model.id))),
            Searched::Cancelled => Searched::Cancelled,
        })
    }

    pub fn render(
        &self,
        offer: &Offer,
        open: bool,
        window: &Window,
        on_open: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        on_event: impl Fn(&ModelMenuEvent, &mut Window, &mut App) + 'static,
        on_dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Div {
        let trigger = trigger(offer)
            .when(!open, |trigger| trigger.hint("Model"))
            .on_click(on_open);
        div().relative().child(trigger).when(open, |wrapper| {
            let menu = self.menu(offer, None, on_event);
            wrapper.child(popup(Placement::AboveRight, menu, window, on_dismiss))
        })
    }

    pub fn menu(
        &self,
        offer: &Offer,
        foot: Option<Stateful<Div>>,
        on_event: impl Fn(&ModelMenuEvent, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        Menu {
            offer,
            browsing: self.browsed(offer),
            effort_drag: self.effort_drag,
            search: &self.search,
        }
        .render(foot, on_event)
    }
}

struct Menu<'a> {
    offer: &'a Offer<'a>,
    browsing: HarnessId,
    effort_drag: Option<f32>,
    search: &'a ListSearch,
}

type OnEvent = Rc<dyn Fn(&ModelMenuEvent, &mut Window, &mut App)>;

fn trigger(offer: &Offer) -> Control {
    let logo = harness_logo(offer.current.as_str());
    let models = offer.current_models();
    let pick = &offer.pick;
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
        None => (offer.current_name.clone(), None, theme::muted()),
    };
    composer::picker("model", "Model", logo, label, detail, color)
}

impl Menu<'_> {
    fn render(
        self,
        foot: Option<Stateful<Div>>,
        on_event: impl Fn(&ModelMenuEvent, &mut Window, &mut App) + 'static,
    ) -> Stateful<Div> {
        let on_event: OnEvent = Rc::new(on_event);
        let offer = self.offer;
        let on_current = self.browsing == offer.current && !offer.is_off;
        let browsing_models = offer.models_of(&self.browsing);

        let rail = (offer.harnesses.len() > 1).then(|| {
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
                .children(offer.harnesses.iter().enumerate().map(|(index, item)| {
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

        let models = match browsing_models.is_empty() {
            true if offer.harnesses.is_empty() => div()
                .px_2p5()
                .py_1()
                .text_color(theme::muted())
                .child(NO_MODELS)
                .into_any_element(),
            true => {
                let harness = self.browsing.clone();
                let on_event = on_event.clone();
                let listed = offer.harnesses.iter().find(|item| item.id == harness);
                let name = listed.map_or(&offer.current_name, |item| &item.name);
                row("harness-only", name.clone().into(), false, None, on_current)
                    .on_click(move |_, window, cx| {
                        on_event(&ModelMenuEvent::Model(harness.clone(), None), window, cx)
                    })
                    .into_any_element()
            }
            false => self.model_list(on_current, &on_event),
        };
        let search = (!browsing_models.is_empty()).then(|| self.search.field());

        let foot = foot.map(|foot| {
            div()
                .flex_none()
                .h(px(OPTIONS_HEIGHT))
                .p(px(4.))
                .border_t_1()
                .border_color(theme::border())
                .child(foot)
        });
        let foot_height = foot.as_ref().map_or(0., |_| OPTIONS_HEIGHT);
        let size = size(px(MENU_WIDTH), px(offer.menu_height() + foot_height));
        search_menu::frame("model-menu", "Model", size)
            .child(
                div().flex_1().min_h_0().flex().children(rail).child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .children(search)
                        .child(search_menu::list("model-list", "Models", models))
                        .children(offer.is_scored().then(source)),
                ),
            )
            .children(self.run_options(&on_event))
            .children(foot)
    }

    fn model_list(&self, on_current: bool, on_event: &OnEvent) -> AnyElement {
        let selected = self
            .offer
            .pick
            .model(self.offer.current_models())
            .filter(|_| on_current)
            .map(|model| model.id.clone());
        let harness = self.browsing.clone();
        let on_event = on_event.clone();
        let scores = self.offer.scores.clone();
        let models = self.offer.models_of(&self.browsing);
        self.search
            .rows("models", models, "No models found", move |index, model| {
                let event = ModelMenuEvent::Model(harness.clone(), Some(model.id.clone()));
                let on_event = on_event.clone();
                row(
                    ("model", index),
                    model.name.clone().into(),
                    model.is_default,
                    scores.of(model),
                    selected.as_ref() == Some(&model.id),
                )
                .on_click(move |_, window, cx| on_event(&event, window, cx))
            })
    }

    fn run_options(&self, on_event: &OnEvent) -> Option<Div> {
        if !self.offer.offers_current() {
            return None;
        }
        let models = self.offer.current_models();
        let pick = &self.offer.pick;
        let model = pick.model(models)?;
        if !model.has_options() {
            return None;
        }
        let levels = model.efforts.as_slice();
        let effort_control = pick.effort(models).map(|effort| {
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
            let on = pick.is_on(models, &toggle.id);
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
                .min_h(px(OPTIONS_HEIGHT))
                .px_2p5()
                .py_1()
                .border_t_1()
                .border_color(theme::border())
                .children(effort_control)
                .child(div().flex().items_center().gap_2().children(toggles)),
        )
    }
}

fn source() -> Div {
    let credit = format!("Coding scores by {SCORES_BY}");
    div()
        .flex_none()
        .h(px(SOURCE_HEIGHT))
        .flex()
        .justify_end()
        .px_2p5()
        .text_size(px(theme::SMALL_SIZE))
        .text_color(theme::muted())
        .child(
            control("scores-source", Role::Link, credit.clone())
                .with_room_for_focus()
                .h(px(SOURCE_LINE))
                .rounded(px(theme::SMALL_RADIUS))
                .hover(|style| style.text_color(theme::text()).underline())
                .on_click(|_, _, cx| cx.open_url(SCORES_BY_URL))
                .child(credit),
        )
}

fn row(
    id: impl Into<ElementId>,
    name: SharedString,
    is_default: bool,
    score: Option<u8>,
    selected: bool,
) -> Control {
    let mut spoken = name.to_string();
    if is_default {
        spoken.push_str(&format!(", {DEFAULT}"));
    }
    if let Some(score) = score {
        spoken.push_str(&format!(", coding score {score}"));
    }
    let badge = is_default.then(|| div().text_color(theme::aurora()).child(DEFAULT));
    let figure = score.map(|score| div().text_color(theme::muted()).child(score.to_string()));
    let row = search_menu::row(id, name, spoken.into(), badge, figure, selected);
    match score {
        Some(score) => row.hint(format!(
            "{score} of 100 as a coding agent, at its best reasoning level"
        )),
        None => row,
    }
}
