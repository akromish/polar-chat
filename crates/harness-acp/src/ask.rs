use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use std::{env, fs};

use anyhow::{Context, Result};
use polar_core::{HarnessId, Model};
use polar_json_rpc::Caller;
use serde_json::{Value, json};

use crate::translate::{initialize_params, levels, model_change, model_in_use, models as listed};

const ANSWER_TIMEOUT: Duration = Duration::from_secs(30);

const LEVELS_WITHIN: Duration = Duration::from_secs(20);

const LEVEL_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) const FOR_MODELS: &str = "polar-code-models";

pub(crate) const FOR_TITLES: &str = "polar-code-titles";

pub(crate) fn scratch_folder(purpose: &str, id: &HarnessId) -> Result<PathBuf> {
    let folder = env::temp_dir().join(purpose).join(id.as_str());
    fs::create_dir_all(&folder).with_context(|| format!("creating {}", folder.display()))?;
    folder
        .canonicalize()
        .with_context(|| format!("finding {}", folder.display()))
}

pub(crate) fn models(name: &str, command: Command, folder: &Path) -> Result<Vec<Model>> {
    let mut agent = Caller::start(name, command)?;
    let agent_can = agent.call("initialize", initialize_params(), ANSWER_TIMEOUT)?;
    let sessions = &agent_can["agentCapabilities"]["sessionCapabilities"];
    let can_reuse = sessions["list"].is_object() && sessions["resume"].is_object();

    let mut earlier = Value::Null;
    if can_reuse {
        let found = agent.call("session/list", json!({ "cwd": folder }), ANSWER_TIMEOUT)?;
        earlier = found["sessions"][0]["sessionId"].clone();
    }
    let mut params = json!({ "cwd": folder, "mcpServers": [] });
    let method = match earlier.is_string() {
        true => {
            params["sessionId"] = earlier.clone();
            "session/resume"
        }
        false => "session/new",
    };
    let session = agent.call(method, params, ANSWER_TIMEOUT)?;
    let session_id = match earlier.is_string() {
        true => &earlier,
        false => &session["sessionId"],
    };
    let options = &session["configOptions"];
    let mut models = listed(options);
    ask_levels(&mut agent, session_id, options, &mut models);
    Ok(models)
}

fn ask_levels(agent: &mut Caller, session: &Value, options: &Value, models: &mut [Model]) {
    let Some(in_use) = model_in_use(options) else {
        return;
    };
    let deadline = Instant::now() + LEVELS_WITHIN;
    let mut moved = false;
    for model in models.iter_mut().filter(|model| !model.is_default) {
        let left = deadline.saturating_duration_since(Instant::now());
        let Some(change) = model_change(options, session, &json!(model.id)) else {
            break;
        };
        if left.is_zero() {
            break;
        }
        moved = true;
        let timeout = left.min(LEVEL_TIMEOUT);
        if let Ok(answer) = agent.call("session/set_config_option", change, timeout) {
            (model.efforts, model.default_effort) = levels(&answer["configOptions"]);
        }
    }
    if let Some(back) = model_change(options, session, in_use).filter(|_| moved) {
        let _ = agent.call("session/set_config_option", back, LEVEL_TIMEOUT);
    }
}
