use std::io::{BufRead, Write};

use anyhow::Result;
use base64::Engine as _;
use polar_core::PLAN_TOOL;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const PROTOCOL_VERSION: &str = "2025-06-18";

#[derive(Debug, Clone, PartialEq)]
pub struct ToolSpec {
    pub name: &'static str,
    pub description: &'static str,
    pub input_schema: Value,
    pub read_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Content {
    Text {
        text: String,
    },
    Image {
        data: String,
        #[serde(rename = "mimeType")]
        mime_type: String,
    },
}

impl Content {
    pub fn png(bytes: &[u8]) -> Self {
        Content::Image {
            data: base64::engine::general_purpose::STANDARD.encode(bytes),
            mime_type: "image/png".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolOutput {
    pub content: Vec<Content>,
    #[serde(rename = "isError", default)]
    pub is_error: bool,
}

impl ToolOutput {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: vec![Content::Text { text: text.into() }],
            is_error: false,
        }
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self {
            content: vec![Content::Text { text: text.into() }],
            is_error: true,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ServerInfo {
    pub name: &'static str,
    pub version: &'static str,
    pub instructions: &'static str,
}

fn reply(id: &Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn failure(id: &Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn listed(tool: &ToolSpec) -> Value {
    let mut listed = json!({
        "name": tool.name,
        "description": tool.description,
        "inputSchema": tool.input_schema,
    });
    if tool.read_only {
        listed["annotations"] = json!({ "readOnlyHint": true });
    }
    if tool.name == PLAN_TOOL {
        listed["_meta"] = json!({ "anthropic/alwaysLoad": true });
    }
    listed
}

fn answer(
    message: &Value,
    info: &ServerInfo,
    tools: &[ToolSpec],
    call: &mut impl FnMut(&str, Value) -> ToolOutput,
) -> Option<Value> {
    let id = message.get("id")?;
    let method = message["method"].as_str().unwrap_or_default();
    Some(match method {
        "initialize" => {
            let version = message["params"]["protocolVersion"]
                .as_str()
                .unwrap_or(PROTOCOL_VERSION);
            reply(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": info.name, "version": info.version },
                    "instructions": info.instructions,
                }),
            )
        }
        "ping" => reply(id, json!({})),
        "tools/list" => reply(
            id,
            json!({
                "tools": tools
                    .iter()
                    .map(listed)
                    .collect::<Vec<_>>()
            }),
        ),
        "tools/call" => {
            let params = &message["params"];
            let Some(name) = params["name"].as_str() else {
                return Some(failure(id, -32602, "tools/call needs a tool name"));
            };
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let output = call(name, arguments);
            reply(
                id,
                serde_json::to_value(output).unwrap_or_else(|_| json!({})),
            )
        }
        _ => failure(id, -32601, &format!("{method} is not supported")),
    })
}

pub fn serve(
    reader: impl BufRead,
    mut writer: impl Write,
    info: ServerInfo,
    tools: &[ToolSpec],
    mut call: impl FnMut(&str, Value) -> ToolOutput,
) -> Result<()> {
    for line in reader.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<Value>(&line) {
            Ok(message) => answer(&message, &info, tools, &mut call),
            Err(error) => Some(failure(&Value::Null, -32700, &error.to_string())),
        };
        if let Some(response) = response {
            writeln!(writer, "{response}")?;
            writer.flush()?;
        }
    }
    Ok(())
}
