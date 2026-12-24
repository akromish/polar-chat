use std::time::Duration;

use anyhow::Result;
use polar_core::CodingScores;

const MODEL_LIST: &str = "https://openrouter.ai/api/v1/models";
const PATIENCE: Duration = Duration::from_secs(20);
const MOST_BYTES: u64 = 16 << 20;

pub fn ask() -> Result<CodingScores> {
    let config = ureq::Agent::config_builder()
        .https_only(true)
        .timeout_global(Some(PATIENCE))
        .build();
    let mut answer = ureq::Agent::from(config).get(MODEL_LIST).call()?;
    let list = answer
        .body_mut()
        .with_config()
        .limit(MOST_BYTES)
        .read_to_string()?;
    CodingScores::read(&list)
}

#[cfg(test)]
mod tests {
    use polar_core::Model;

    use super::*;

    #[test]
    #[ignore = "asks the real list"]
    fn live_the_list_scores_models_as_harnesses_name_them() {
        let scores = ask().unwrap();
        for (id, name) in [
            ("opus", "Opus 5.6"),
            ("sonnet", "Sonnet 5.6"),
            ("haiku", "Haiku 5.5"),
            ("fable", "Fable 5.2"),
            ("gpt-6.3-astra", "GPT-6.3-Astra"),
            ("openrouter/openai/gpt-6.2-sol", "OpenRouter/GPT-6.2 Sol"),
        ] {
            let score = scores.of(&Model {
                id: id.into(),
                name: name.into(),
                description: String::new(),
                is_default: false,
                efforts: Vec::new(),
                default_effort: None,
                toggles: Vec::new(),
            });
            println!("{name}: {score:?}");
            assert!(score.is_some(), "{name}");
        }
    }
}
