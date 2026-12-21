use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use polar_core::{Model, Prompt};
use polar_json_rpc::{Caller, Incoming};
use serde_json::{Map, Value, json};

use crate::NAME;
use crate::translate::{
    cli_effort, completed_text, failure_message, initialize_params, models as listed, text_input,
};

const ANSWER_TIMEOUT: Duration = Duration::from_secs(20);
const COMPLETE_TIMEOUT: Duration = Duration::from_secs(60);

pub(crate) const COMPLETE_ARGS: [&str; 8] = [
    "--disable",
    "hooks",
    "--disable",
    "plugins",
    "--disable",
    "apps",
    "--disable",
    "connectors",
];

struct Setup {
    codex: Caller,
    models: Vec<Model>,
    config: Value,
}

fn open(command: Command) -> Result<Setup> {
    let mut codex = Caller::start(NAME, command)?;
    codex.call("initialize", initialize_params(), ANSWER_TIMEOUT)?;
    codex.notify("initialized", json!({}))?;

    let mut entries = Vec::new();
    let mut cursor = Value::Null;
    loop {
        let mut page = codex.call("model/list", json!({ "cursor": cursor }), ANSWER_TIMEOUT)?;
        if let Value::Array(data) = page["data"].take() {
            entries.extend(data);
        }
        cursor = page["nextCursor"].take();
        if cursor.is_null() {
            break;
        }
    }
    let config = codex.call("config/read", json!({}), ANSWER_TIMEOUT)?["config"].take();
    Ok(Setup {
        codex,
        models: listed(&entries, &config),
        config,
    })
}

pub(crate) fn models(command: Command) -> Result<Vec<Model>> {
    Ok(open(command)?.models)
}

pub(crate) fn complete(command: Command, prompt: &Prompt) -> Result<String> {
    let Setup {
        mut codex,
        models,
        config,
    } = open(command)?;
    let model = models
        .iter()
        .find(|model| model.id == prompt.model.model)
        .or_else(|| models.iter().find(|model| model.is_default))
        .context("Codex lists no models")?;
    let effort = prompt
        .model
        .effort
        .filter(|effort| model.efforts.contains(effort))
        .or(model.default_effort);

    let servers_off: Map<String, Value> = config["mcp_servers"]
        .as_object()
        .into_iter()
        .flat_map(Map::keys)
        .map(|name| (name.clone(), json!({ "enabled": false })))
        .collect();
    let thread = codex.call(
        "thread/start",
        json!({
            "model": model.id,
            "ephemeral": true,
            "approvalPolicy": "never",
            "sandbox": "read-only",
            "baseInstructions": prompt.instructions,
            "config": { "mcp_servers": servers_off },
        }),
        ANSWER_TIMEOUT,
    )?;
    codex.call(
        "turn/start",
        json!({
            "threadId": thread["thread"]["id"],
            "input": [text_input(&prompt.text)],
            "effort": effort.map(cli_effort),
        }),
        ANSWER_TIMEOUT,
    )?;

    let deadline = Instant::now() + COMPLETE_TIMEOUT;
    let mut answer = None;
    loop {
        let Incoming::Notification { method, params } = codex.next(deadline)? else {
            continue;
        };
        match method.as_str() {
            "item/completed" => answer = completed_text(&params["item"]).or(answer),
            "turn/completed" if params["turn"]["status"] == "completed" => {
                return answer.context("Codex's answer had no text");
            }
            "turn/completed" => bail!("{}", failure_message(&params["turn"]["error"])),
            _ => {}
        }
    }
}
