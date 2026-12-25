use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::search::Query;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effort {
    Low,
    Medium,
    High,
    ExtraHigh,
    Max,
}

impl Effort {
    pub const ALL: [Effort; 5] = [
        Effort::Low,
        Effort::Medium,
        Effort::High,
        Effort::ExtraHigh,
        Effort::Max,
    ];

    pub fn word(self) -> &'static str {
        match self {
            Effort::Low => "low",
            Effort::Medium => "medium",
            Effort::High => "high",
            Effort::ExtraHigh => "extra high",
            Effort::Max => "max",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let letters: String = text
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|letter| letter.to_ascii_lowercase())
            .collect();
        match letters.as_str() {
            "xhigh" => Some(Effort::ExtraHigh),
            letters => Self::ALL
                .into_iter()
                .find(|effort| effort.word().replace(' ', "") == letters),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelChoice {
    pub model: String,
    pub effort: Option<Effort>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    pub model: ModelChoice,
    pub instructions: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Toggle {
    pub id: String,
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub description: String,
    pub is_default: bool,
    pub efforts: Vec<Effort>,
    pub default_effort: Option<Effort>,
    pub toggles: Vec<Toggle>,
}

impl Model {
    pub fn has_options(&self) -> bool {
        !self.efforts.is_empty() || !self.toggles.is_empty()
    }

    pub fn matches(&self, query: &Query) -> bool {
        query.matches(&format!("{} {}", self.name, self.id))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunSettings {
    pub model: Option<String>,
    pub effort: Option<Effort>,
    pub toggles: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelPick {
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    effort: Option<Effort>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    toggles: BTreeSet<String>,
}

impl From<RunSettings> for ModelPick {
    fn from(settings: RunSettings) -> Self {
        Self::new(settings.model, settings.effort, settings.toggles)
    }
}

impl ModelPick {
    pub fn new(
        model: Option<String>,
        effort: Option<Effort>,
        toggles: impl IntoIterator<Item = String>,
    ) -> Self {
        Self {
            model,
            effort,
            toggles: toggles.into_iter().collect(),
        }
    }

    pub fn for_another_harness(&self, models: &[Model]) -> Self {
        Self {
            effort: self.effort.filter(|_| !models.is_empty()),
            ..Self::default()
        }
    }

    pub fn wanted_model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    pub fn model<'a>(&self, models: &'a [Model]) -> Option<&'a Model> {
        models
            .iter()
            .find(|model| Some(&model.id) == self.model.as_ref())
            .or_else(|| models.iter().find(|model| model.is_default))
            .or_else(|| models.first())
    }

    pub fn select_model(&mut self, model: Option<&str>) {
        self.model = model.map(str::to_owned);
    }

    pub fn effort_choices<'a>(&self, models: &'a [Model]) -> &'a [Effort] {
        self.model(models)
            .map_or(&[], |model| model.efforts.as_slice())
    }

    pub fn effort(&self, models: &[Model]) -> Option<Effort> {
        let Some(model) = self.model(models) else {
            return self.effort;
        };
        self.effort
            .filter(|effort| model.efforts.contains(effort))
            .or(model.default_effort)
    }

    pub fn effort_stops(&self, models: &[Model]) -> Vec<Option<Effort>> {
        let Some(model) = self.model(models).filter(|model| !model.efforts.is_empty()) else {
            return Vec::new();
        };
        let own = model.default_effort.is_none().then_some(None);
        let named = model.efforts.iter().copied().map(Some);
        own.into_iter().chain(named).collect()
    }

    pub fn select_effort(&mut self, models: &[Model], effort: Effort) {
        if self.effort_choices(models).contains(&effort) {
            self.effort = Some(effort);
        }
    }

    pub fn leave_effort_to_model(&mut self) {
        self.effort = None;
    }

    pub fn toggles<'a>(&self, models: &'a [Model]) -> &'a [Toggle] {
        self.model(models)
            .map_or(&[], |model| model.toggles.as_slice())
    }

    pub fn is_on(&self, models: &[Model], toggle: &str) -> bool {
        self.toggles.contains(toggle) && self.toggles(models).iter().any(|t| t.id == toggle)
    }

    pub fn set_toggle(&mut self, toggle: &str, on: bool) {
        match on {
            true => self.toggles.insert(toggle.to_owned()),
            false => self.toggles.remove(toggle),
        };
    }

    pub fn switch_all_off(&mut self) {
        self.toggles.clear();
    }

    pub fn settle(&self, models: &[Model]) -> RunSettings {
        RunSettings {
            model: match self.model(models) {
                Some(model) => Some(model.id.clone()),
                None => self.model.clone(),
            },
            effort: self.effort(models),
            toggles: self
                .toggles(models)
                .iter()
                .filter(|toggle| self.is_on(models, &toggle.id))
                .map(|toggle| toggle.id.clone())
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str, is_default: bool, efforts: &[Effort], toggles: &[&str]) -> Model {
        Model {
            id: id.into(),
            name: id.into(),
            description: String::new(),
            is_default,
            efforts: efforts.to_vec(),
            default_effort: efforts.first().copied(),
            toggles: toggles
                .iter()
                .map(|id| Toggle {
                    id: (*id).into(),
                    name: (*id).into(),
                    description: String::new(),
                })
                .collect(),
        }
    }

    fn models() -> Vec<Model> {
        vec![
            model("big", true, &[Effort::High, Effort::Low], &["fast"]),
            model("small", false, &[Effort::Medium], &[]),
        ]
    }

    #[test]
    fn a_pick_from_a_saved_chat_settles_to_what_it_saved() {
        let models = models();
        let pick = ModelPick::new(Some("big".into()), Some(Effort::Low), ["fast".into()]);
        assert_eq!(
            pick.settle(&models),
            RunSettings {
                model: Some("big".into()),
                effort: Some(Effort::Low),
                toggles: vec!["fast".into()],
            }
        );
    }

    #[test]
    fn switching_model_keeps_what_still_applies_and_drops_the_rest() {
        let models = models();
        let mut pick = ModelPick::new(Some("big".into()), Some(Effort::Low), ["fast".into()]);
        pick.select_model(Some("small"));
        assert_eq!(
            pick.settle(&models),
            RunSettings {
                model: Some("small".into()),
                effort: Some(Effort::Medium),
                toggles: Vec::new(),
            }
        );
        pick.select_model(Some("big"));
        assert_eq!(
            pick.settle(&models).toggles,
            ["fast"],
            "a switch the other model lacked comes back with this one"
        );
    }

    #[test]
    fn another_harness_keeps_the_level_if_it_has_it_and_never_a_switch() {
        let pick = ModelPick::new(Some("theirs".into()), Some(Effort::Low), ["fast".into()]);
        assert_eq!(
            pick.for_another_harness(&models()).settle(&models()),
            RunSettings {
                model: Some("big".into()),
                effort: Some(Effort::Low),
                toggles: Vec::new(),
            }
        );
        assert_eq!(
            pick.for_another_harness(&[]).settle(&[]),
            RunSettings::default(),
            "a harness that lists no models has not said that it knows the level"
        );
    }

    #[test]
    fn before_the_models_are_known_a_pick_passes_through() {
        let pick = ModelPick::new(Some("big".into()), Some(Effort::Low), ["fast".into()]);
        assert_eq!(
            pick.settle(&[]),
            RunSettings {
                model: Some("big".into()),
                effort: Some(Effort::Low),
                toggles: Vec::new(),
            }
        );
    }

    #[test]
    fn an_effort_the_model_lacks_is_not_selected() {
        let models = models();
        let mut pick = ModelPick::default();
        pick.select_effort(&models, Effort::Max);
        assert_eq!(pick.effort(&models), Some(Effort::High));
        pick.select_effort(&models, Effort::Low);
        assert_eq!(pick.effort(&models), Some(Effort::Low));
    }

    #[test]
    fn a_model_whose_own_level_has_no_name_can_be_left_to_itself() {
        let unnamed = Model {
            default_effort: None,
            ..model("theirs", true, &[Effort::Low, Effort::High], &[])
        };
        let models = [unnamed, model("plain", false, &[], &[])];
        let mut pick = ModelPick::default();
        assert_eq!(
            pick.effort_stops(&models),
            [None, Some(Effort::Low), Some(Effort::High)]
        );
        assert_eq!(pick.effort(&models), None);

        pick.select_effort(&models, Effort::High);
        assert_eq!(pick.settle(&models).effort, Some(Effort::High));
        pick.leave_effort_to_model();
        assert_eq!(pick.settle(&models).effort, None);

        pick.select_model(Some("plain"));
        assert_eq!(pick.effort_stops(&models), []);
        assert_eq!(
            ModelPick::default().effort_stops(&super::tests::models()),
            [Some(Effort::High), Some(Effort::Low)],
            "a model that names its own level has no stop beside its levels"
        );
    }

    #[test]
    fn a_model_is_found_by_words_from_its_name_and_its_id() {
        let model = Model {
            name: "OpenRouter/Claude Opus 5.6".into(),
            ..model("openrouter/anthropic/claude-opus-5.6", false, &[], &[])
        };
        let finds = |text: &str| model.matches(&Query::parse(text).unwrap());
        assert!(finds("opus claude"));
        assert!(finds("anthropic 5.6"));
        assert!(!finds("opus 4"));
    }
}
