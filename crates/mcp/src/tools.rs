use polar_core::{MOST_PLAN_STEPS, PLAN_TOOL, PlanStep, plan_from_call};
use serde_json::{Value, json};

use crate::chat_tools::{ChatTool, chat_tools};
use crate::protocol::ToolSpec;

const OPEN_FILE: &str = "file_open";
const READ_TERMINAL: &str = "terminal_read";
const WAIT_DEFAULT_MS: u64 = 5_000;
const WAIT_LONGEST_MS: u64 = 30_000;

#[derive(Debug, Clone, PartialEq)]
pub enum AppTool {
    Browser(BrowserTool),
    OpenFile { path: String, line: Option<u32> },
    ReadTerminal,
    Chat(ChatTool),
    UpdatePlan(Vec<PlanStep>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum BrowserTool {
    Navigate {
        address: String,
    },
    Back,
    Snapshot,
    Click {
        reference: String,
    },
    Type {
        reference: String,
        text: String,
        submit: bool,
    },
    PressKey {
        key: String,
    },
    Scroll {
        pixels: i64,
    },
    WaitFor {
        text: String,
        timeout_ms: u64,
    },
    Screenshot,
    Console,
}

fn empty() -> Value {
    json!({ "type": "object", "properties": {}, "additionalProperties": false })
}

fn reference() -> Value {
    json!({ "type": "string", "description": "An element's reference from the latest snapshot, such as e12." })
}

pub fn app_tools() -> Vec<ToolSpec> {
    let mut tools = vec![ToolSpec {
        name: OPEN_FILE,
        description: "Show a file to the user in the panel beside this chat. Markdown is shown formatted, an image as a picture and anything else as text, and it follows the file as it changes, so open a file once. Use it when you have written something for the user to read, such as a report or a plan, and when they ask to see a file. You do not get the file's contents back.",
        input_schema: json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "The file: an absolute path, or one relative to the folder this chat works in." },
                "line": { "type": "integer", "minimum": 1, "description": "A line to show, counted from 1." }
            },
            "required": ["path"],
            "additionalProperties": false
        }),
        read_only: false,
    }];
    tools.push(ToolSpec {
        name: READ_TERMINAL,
        description: "Read the end of the terminal in which the user ran commands from your replies. A shell command in a code block marked sh has a Run button, and the user may press it instead of asking you to run it. Use this when they say they ran something, or when you need to know how it went. It says whether something still runs there. Terminals the user opened for themselves cannot be read.",
        input_schema: empty(),
        read_only: true,
    });
    tools.push(plan_tool());
    tools.extend(browser_tools());
    tools.extend(chat_tools());
    tools
}

fn plan_tool() -> ToolSpec {
    ToolSpec {
        name: PLAN_TOOL,
        description: "Show the user a checklist of the steps you will take and which one you are on, under your latest message while you work. Use it for every request that takes more than one step, such as changing files, or finding something out and then acting on it. Do not use it for what one command or a reply alone settles, or as a subagent.\n\nNever send it alone. Send it in the same message as another tool call, so that it costs no extra round trip: first with the very first tool call of your turn, then with the call that begins each next step. If you have to look around before you can plan, make that the first step and send a better list once you know more. Send it again when the plan changes, also when the user changes it.\n\nEach call replaces the list, so always send all of it, with the steps that are done. The list goes away when your turn ends, so your reply has to stand without it. Do not write the plan in your reply as well.",
        input_schema: json!({
            "type": "object",
            "properties": {
                "steps": {
                    "type": "array",
                    "items": { "type": "string" },
                    "minItems": 1,
                    "maxItems": MOST_PLAN_STEPS,
                    "description": "Every step in order, each a short phrase that starts with a verb, seven words at most, without a number."
                },
                "current": { "type": "integer", "minimum": 1, "description": "The number of the step you are on, counted from 1. The steps before it are shown as done." }
            },
            "required": ["steps", "current"],
            "additionalProperties": false
        }),
        read_only: true,
    }
}

fn browser_tools() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            name: "browser_navigate",
            description: "Open an address in the browser beside this chat, wait for it to load, and return a snapshot of the page. Takes a full address, a local server such as localhost:3000, or words to search for. The user sees the same browser.",
            input_schema: json!({
                "type": "object",
                "properties": { "url": { "type": "string", "description": "The address to open." } },
                "required": ["url"],
                "additionalProperties": false
            }),
            read_only: false,
        },
        ToolSpec {
            name: "browser_back",
            description: "Go back to the previous page and return a snapshot of it.",
            input_schema: empty(),
            read_only: false,
        },
        ToolSpec {
            name: "browser_snapshot",
            description: "Read the current page as text: its headings, text, links, buttons and fields, each control with a reference such as e12 for browser_click and browser_type. Take a new snapshot after the page changes.",
            input_schema: empty(),
            read_only: false,
        },
        ToolSpec {
            name: "browser_click",
            description: "Click an element by its reference from the latest snapshot.",
            input_schema: json!({
                "type": "object",
                "properties": { "ref": reference() },
                "required": ["ref"],
                "additionalProperties": false
            }),
            read_only: false,
        },
        ToolSpec {
            name: "browser_type",
            description: "Replace the text in a field by its reference from the latest snapshot, and press Enter after it if submit is true.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "ref": reference(),
                    "text": { "type": "string" },
                    "submit": { "type": "boolean", "default": false }
                },
                "required": ["ref", "text"],
                "additionalProperties": false
            }),
            read_only: false,
        },
        ToolSpec {
            name: "browser_press_key",
            description: "Press a key in the element that has focus, named as in KeyboardEvent.key: Enter, Escape, Tab, ArrowDown, a letter.",
            input_schema: json!({
                "type": "object",
                "properties": { "key": { "type": "string" } },
                "required": ["key"],
                "additionalProperties": false
            }),
            read_only: false,
        },
        ToolSpec {
            name: "browser_scroll",
            description: "Scroll the page by a number of pixels: positive scrolls down, negative up.",
            input_schema: json!({
                "type": "object",
                "properties": { "pixels": { "type": "integer" } },
                "required": ["pixels"],
                "additionalProperties": false
            }),
            read_only: false,
        },
        ToolSpec {
            name: "browser_wait_for",
            description: "Wait until the page shows some text, for at most timeout_ms milliseconds (5000 unless given, 30000 at most).",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "text": { "type": "string" },
                    "timeout_ms": { "type": "integer", "minimum": 0, "maximum": WAIT_LONGEST_MS }
                },
                "required": ["text"],
                "additionalProperties": false
            }),
            read_only: false,
        },
        ToolSpec {
            name: "browser_screenshot",
            description: "Take a picture of the visible part of the page.",
            input_schema: empty(),
            read_only: false,
        },
        ToolSpec {
            name: "browser_console",
            description: "Read what the page has written to its console since it loaded, errors included.",
            input_schema: empty(),
            read_only: false,
        },
    ]
}

fn text(arguments: &Value, name: &str) -> Result<String, String> {
    arguments[name]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("{name} must be text"))
}

impl AppTool {
    pub fn parse(name: &str, arguments: &Value) -> Result<Self, String> {
        if let Some(tool) = ChatTool::parse(name, arguments) {
            return tool.map(AppTool::Chat);
        }
        if name == PLAN_TOOL {
            return plan_from_call(arguments).map(AppTool::UpdatePlan);
        }
        if name == READ_TERMINAL {
            return Ok(AppTool::ReadTerminal);
        }
        if name != OPEN_FILE {
            return BrowserTool::parse(name, arguments).map(AppTool::Browser);
        }
        let line = match &arguments["line"] {
            Value::Null => None,
            line => Some(
                line.as_u64()
                    .and_then(|line| u32::try_from(line).ok())
                    .filter(|line| *line > 0)
                    .ok_or("line must be a whole number from 1")?,
            ),
        };
        Ok(AppTool::OpenFile {
            path: text(arguments, "path")?,
            line,
        })
    }
}

impl BrowserTool {
    fn parse(name: &str, arguments: &Value) -> Result<Self, String> {
        Ok(match name {
            "browser_navigate" => BrowserTool::Navigate {
                address: text(arguments, "url")?,
            },
            "browser_back" => BrowserTool::Back,
            "browser_snapshot" => BrowserTool::Snapshot,
            "browser_click" => BrowserTool::Click {
                reference: text(arguments, "ref")?,
            },
            "browser_type" => BrowserTool::Type {
                reference: text(arguments, "ref")?,
                text: text(arguments, "text")?,
                submit: arguments["submit"].as_bool().unwrap_or(false),
            },
            "browser_press_key" => BrowserTool::PressKey {
                key: text(arguments, "key")?,
            },
            "browser_scroll" => BrowserTool::Scroll {
                pixels: arguments["pixels"]
                    .as_i64()
                    .ok_or("pixels must be a whole number")?,
            },
            "browser_wait_for" => BrowserTool::WaitFor {
                text: text(arguments, "text")?,
                timeout_ms: arguments["timeout_ms"]
                    .as_u64()
                    .unwrap_or(WAIT_DEFAULT_MS)
                    .min(WAIT_LONGEST_MS),
            },
            "browser_screenshot" => BrowserTool::Screenshot,
            "browser_console" => BrowserTool::Console,
            _ => return Err(format!("there is no tool called {name}")),
        })
    }
}
