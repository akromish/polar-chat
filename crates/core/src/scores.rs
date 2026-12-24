use std::collections::HashMap;

use anyhow::{Context, Result, ensure};
use serde_json::Value;

use crate::model::Model;

pub const SCORES_BY: &str = "Artificial Analysis";
pub const SCORES_BY_URL: &str = "https://artificialanalysis.ai";

const BRAND_LEFT_OUT_OF_NAMES: &str = "claude-";
const DATE_DIGITS: usize = 8;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodingScores(HashMap<String, u8>);

impl CodingScores {
    pub fn read(list: &str) -> Result<Self> {
        let list: Value = serde_json::from_str(list)?;
        let models = list["data"].as_array().context("there is no model list")?;
        let mut scores = HashMap::new();
        for model in models {
            let score = &model["benchmarks"]["artificial_analysis"]["coding_agent_index"];
            let (Some(id), Some(score)) = (model["id"].as_str(), score.as_f64()) else {
                continue;
            };
            if (0. ..=100.).contains(&score) {
                scores.insert(plain(id), score.round() as u8);
            }
        }
        ensure!(!scores.is_empty(), "no model in the list has a score");
        Ok(Self(scores))
    }

    pub fn of(&self, model: &Model) -> Option<u8> {
        let name = plain(&model.name);
        [
            plain(&model.id),
            format!("{BRAND_LEFT_OUT_OF_NAMES}{name}"),
            name,
        ]
        .iter()
        .find_map(|known_as| self.0.get(known_as).copied())
    }
}

fn plain(name: &str) -> String {
    let own = name.rsplit('/').next().unwrap_or(name);
    let own = own.split([':', '[', '(']).next().unwrap_or(own);
    let plain = own.trim().to_lowercase().replace(['.', ' ', '_'], "-");
    match plain.rsplit_once('-') {
        Some((undated, date))
            if date.len() == DATE_DIGITS && date.bytes().all(|byte| byte.is_ascii_digit()) =>
        {
            undated.to_owned()
        }
        _ => plain,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = r#"{"data": [
        {"id": "maker/claude-opus-5.6", "benchmarks": {"artificial_analysis": {"coding_agent_index": 60}}},
        {"id": "maker/claude-opus-5.6:batch", "benchmarks": {"artificial_analysis": {"coding_agent_index": 60}}},
        {"id": "maker/claude-opus-5", "benchmarks": {"artificial_analysis": {"coding_agent_index": null}}},
        {"id": "maker/gpt-6.3-astra", "benchmarks": {"artificial_analysis": {"coding_agent_index": 54.6}}},
        {"id": "maker/broken", "benchmarks": {"artificial_analysis": {"coding_agent_index": 700}}},
        {"id": "maker/unscored"}
    ]}"#;

    fn score(id: &str, name: &str) -> Option<u8> {
        CodingScores::read(LIST).unwrap().of(&Model {
            id: id.into(),
            name: name.into(),
            description: String::new(),
            is_default: false,
            efforts: Vec::new(),
            default_effort: None,
            toggles: Vec::new(),
        })
    }

    #[test]
    fn a_model_is_known_by_the_ways_harnesses_write_it() {
        assert_eq!(score("opus", "Opus 5.6"), Some(60));
        assert_eq!(score("opus[1m]", "Opus 5.6 (1M context)"), Some(60));
        assert_eq!(score("claude-opus-5-6-20261221", "Custom"), Some(60));
        assert_eq!(
            score(
                "router/maker/claude-opus-5.6:free",
                "Router/Claude Opus 5.6"
            ),
            Some(60)
        );
        assert_eq!(score("gpt-6.3-astra", "GPT-6.3-Astra"), Some(55));
    }

    #[test]
    fn a_model_never_gets_the_score_of_another() {
        assert_eq!(score("opus", "Opus"), None);
        assert_eq!(score("opus", "Opus 5"), None);
        assert_eq!(score("claude-opus-5-60", "Opus 5.60"), None);
        assert_eq!(score("gpt-6.3-astra-pro", "GPT-6.3-Astra-Pro"), None);
        assert_eq!(score("broken", "Broken"), None);
        assert_eq!(score("unscored", "Unscored"), None);
    }

    #[test]
    fn a_list_without_scores_is_an_error() {
        for list in ["", "{}", r#"{"data": []}"#, r#"{"data": [{"id": "a"}]}"#] {
            assert!(CodingScores::read(list).is_err(), "{list}");
        }
    }
}
