use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui::SharedString;
use polar_core::{
    Harness, HarnessId, HarnessRegistry, Model, ModelChoice, ModelPick, TitleChoice, title,
};
use polar_engine::ModelLists;

use crate::composer;
use crate::model_menu::{Offer, RailItem};

pub const TITLES_OFF: &str = "Off";

pub struct TitleSource {
    pub choice: TitleChoice,
    pub default_harness: Option<HarnessId>,
    registry: HarnessRegistry,
    chat_harness: Option<HarnessId>,
    models: Rc<ModelLists>,
    offered: BTreeMap<HarnessId, Vec<Model>>,
}

impl TitleSource {
    pub fn new(
        choice: TitleChoice,
        default_harness: Option<HarnessId>,
        registry: HarnessRegistry,
    ) -> Self {
        let mut source = Self {
            choice,
            default_harness,
            registry,
            chat_harness: None,
            models: Rc::default(),
            offered: BTreeMap::new(),
        };
        source.offered = source.list();
        source
    }

    pub fn learn(&mut self, chat_harness: Option<HarnessId>, models: Rc<ModelLists>) {
        self.chat_harness = chat_harness;
        self.models = models;
        self.offered = self.list();
    }

    fn list(&self) -> BTreeMap<HarnessId, Vec<Model>> {
        let offered = self.registry.iter().filter_map(|harness| {
            let own = harness.title_model()?;
            Some((
                harness.id(),
                title_models(own, self.models_of(&harness.id())),
            ))
        });
        offered.collect()
    }

    fn models_of(&self, harness: &HarnessId) -> &[Model] {
        self.models.get(harness).map_or(&[], Vec::as_slice)
    }

    fn harness_for(&self, choice: &TitleChoice) -> Option<Arc<dyn Harness>> {
        let default = self.default_harness.as_ref();
        title::harness_for(&self.registry, choice, default, self.chat_harness.as_ref()?)
    }

    fn model(&self) -> Option<(HarnessId, ModelChoice)> {
        let harness = self.harness_for(&self.choice)?;
        let models = self.models_of(&harness.id());
        let model = title::model_for(&self.choice, harness.as_ref(), models)?;
        Some((harness.id(), model))
    }

    pub fn is_off(&self) -> bool {
        self.model().is_none()
    }

    pub fn shown(&self) -> (Option<HarnessId>, SharedString, Option<SharedString>) {
        let Some((harness, choice)) = self.model() else {
            return (None, TITLES_OFF.into(), None);
        };
        let mut models = self.models_of(&harness).iter();
        let listed = models.find(|model| model.id == choice.model);
        let name = listed.map_or(choice.model, |model| model.name.clone());
        let level = choice
            .effort
            .map(|effort| composer::effort_label(effort).into());
        (Some(harness), name.into(), level)
    }

    pub fn offer(&self) -> Offer<'_> {
        let chosen = self.model();
        let is_off = chosen.is_none();
        let (current, model) = match chosen {
            Some((harness, choice)) => (Some(harness), Some(choice.model)),
            None => (
                self.harness_for(&TitleChoice::HarnessDefault)
                    .map(|harness| harness.id()),
                None,
            ),
        };
        let current = current.unwrap_or_else(|| HarnessId::new(""));
        let offered = |harness: &&Arc<dyn Harness>| self.offered.contains_key(&harness.id());
        Offer {
            harnesses: self
                .registry
                .iter()
                .filter(offered)
                .map(RailItem::of)
                .collect(),
            models: &self.offered,
            current_name: current.to_string(),
            current,
            is_off,
            pick: ModelPick::new(model, None, []),
            scores: Rc::default(),
        }
    }

    pub fn choice_of(&self, harness: HarnessId, model: String) -> TitleChoice {
        let own = self
            .registry
            .get(&harness)
            .and_then(|harness| harness.title_model());
        let is_own = own.is_some_and(|own| own.model == model);
        match self.default_harness.as_ref() == Some(&harness) && is_own {
            true => TitleChoice::HarnessDefault,
            false => TitleChoice::ModelOf(harness, model),
        }
    }
}

fn title_models(own: ModelChoice, listed: &[Model]) -> Vec<Model> {
    let mut models: Vec<Model> = listed
        .iter()
        .map(|model| Model {
            is_default: model.id == own.model,
            efforts: Vec::new(),
            toggles: Vec::new(),
            ..model.clone()
        })
        .collect();
    if !models.iter().any(|model| model.is_default) {
        let own = Model {
            id: own.model.clone(),
            name: own.model,
            description: String::new(),
            is_default: true,
            efforts: Vec::new(),
            default_effort: own.effort,
            toggles: Vec::new(),
        };
        models.insert(0, own);
    }
    models
}
