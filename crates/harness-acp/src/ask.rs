use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use std::{env, fs};

use anyhow::{Context, Result};
use polar_core::{HarnessId, Model};
use polar_json_rpc::Caller;
use serde_json::{Value, json};

use crate::translate::{initialize_params, models as listed};

const ANSWER_TIMEOUT: Duration = Duration::from_secs(30);

pub(crate) fn scratch_folder(id: &HarnessId) -> Result<PathBuf> {
    let folder = env::temp_dir().join("polar-chat-models").join(id.as_str());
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
            params["sessionId"] = earlier;
            "session/resume"
        }
        false => "session/new",
    };
    let session = agent.call(method, params, ANSWER_TIMEOUT)?;
    Ok(listed(&session["configOptions"]))
}
