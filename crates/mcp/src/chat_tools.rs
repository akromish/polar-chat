use serde_json::{Map, Value, json};

use crate::protocol::ToolSpec;

const LISTED_UNLESS_ASKED: usize = 20;
const MOST_LISTED: usize = 100;

#[derive(Debug, Clone, PartialEq)]
pub enum ChatTool {
    Options,
    Start(StartChat),
    List {
        query: Option<String>,
        limit: usize,
    },
    Read {
        chat: String,
        before: Option<usize>,
        message: Option<usize>,
        steps: bool,
    },
    Send {
        chat: String,
        message: String,
        report_back: bool,
    },
    Stop {
        chat: String,
    },
    Update {
        chat: String,
        title: Option<String>,
        state: Option<ChatState>,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartChat {
    pub task: String,
    pub title: Option<String>,
    pub worktree: bool,
    pub independent: bool,
    pub harness: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub switches: Vec<String>,
    pub permission_mode: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ChatState {
    Open,
    Completed,
    Snoozed { hours: Option<f64> },
}

fn chat() -> Value {
    json!({ "type": "string", "description": "The chat: its link, its id or its exact title." })
}

fn schema(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false
    })
}

pub fn chat_tools() -> Vec<ToolSpec> {
    vec![
        ToolSpec {
            name: "chat_options",
            description: "List what a chat can run on: the harnesses, their models with the reasoning levels and switches of each, and the permission modes. chat_start understands model names as the user says them, such as \"Opus 5.6\", so you need this only when you do not know what there is, or when a name was refused.",
            input_schema: schema(json!({}), &[]),
            read_only: true,
        },
        ToolSpec {
            name: "chat_start",
            description: "Start a subagent: a chat of its own in Polar Code, which the user can open, follow and write in. Call it once for each subagent. It returns at once. When all the subagents you started are done, their last replies come to you by themselves in one message and start your next turn, so after starting them say what you started and end your turn. Do not wait for them, poll them or do their work yourself.",
            input_schema: schema(
                json!({
                    "task": { "type": "string", "description": "The whole task. The subagent sees nothing of this chat, so say what to do, what it needs to know, where to look, and what its report should tell you. Give subagents that are to be compared the same task, word for word." },
                    "title": { "type": "string", "description": "A name of two to five words that tells it from the others, such as \"Parser with Opus 5.6\"." },
                    "worktree": { "type": "boolean", "description": "true gives it a git worktree and a branch of its own, made from the commit checked out in your folder: use it when several subagents change files, or when its changes should stay apart. Changes you have not committed are not in it. false lets it work in your folder: use it for reading, reviewing, or one subagent at a time." },
                    "harness": { "type": "string", "description": "The agent program, such as Claude Code or Codex. Yours, unless the model is only in another." },
                    "model": { "type": "string", "description": "The model, by its name or id, exactly as the user asked for it. Yours unless given." },
                    "effort": { "type": "string", "description": "The reasoning level: low, medium, high, extra high or max. Yours if the model is yours too, otherwise the model's default." },
                    "switches": { "type": "array", "items": { "type": "string" }, "description": "Switches of the model to turn on, such as a fast mode. Some cost more, so only if the user asked." },
                    "permission_mode": { "type": "string", "description": "ask, accept edits, auto, plan or full access. Yours unless given, and never more than yours." },
                    "independent": { "type": "boolean", "description": "true starts a chat that is not your subagent: it stands on its own in the user's list and does not report back. Only when the user asks for a new chat and not for a subagent." }
                }),
                &["task", "worktree"],
            ),
            read_only: false,
        },
        ToolSpec {
            name: "chat_list",
            description: "List the user's chats in Polar Code, the latest first: title, link, what each is doing, what it runs on and its folder. With a query, only those whose title or messages hold all its words.",
            input_schema: schema(
                json!({
                    "query": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": MOST_LISTED, "description": "How many, 20 unless given." }
                }),
                &[],
            ),
            read_only: true,
        },
        ToolSpec {
            name: "chat_read",
            description: "Read another chat in Polar Code: what it is doing, where it works, and what was said, the latest part first. Use it when the user refers to a chat, or when a report leaves something open. Not to see how a subagent is getting on: it reports by itself.",
            input_schema: schema(
                json!({
                    "chat": chat(),
                    "before": { "type": "integer", "minimum": 1, "description": "Read what came before this number." },
                    "message": { "type": "integer", "minimum": 1, "description": "Read only this number, but whole, when it was cut." },
                    "steps": { "type": "boolean", "description": "true shows tool calls with their input and output instead of one line each." }
                }),
                &["chat"],
            ),
            read_only: true,
        },
        ToolSpec {
            name: "chat_send",
            description: "Send a message to another chat, such as more work for a subagent that has reported. If it is working, it gets the message during its turn or right after it. Its answer comes back to you by itself, like a subagent's report, so end your turn instead of waiting.",
            input_schema: schema(
                json!({
                    "chat": chat(),
                    "message": { "type": "string" },
                    "report_back": { "type": "boolean", "description": "false if you need no answer. true unless given." }
                }),
                &["chat", "message"],
            ),
            read_only: false,
        },
        ToolSpec {
            name: "chat_stop",
            description: "Stop what another chat is doing, with all its subagents. It no longer reports back to you.",
            input_schema: schema(json!({ "chat": chat() }), &["chat"]),
            read_only: false,
        },
        ToolSpec {
            name: "chat_update",
            description: "Rename a chat, or put it away or bring it back in the user's list. Only when the user asks for it.",
            input_schema: schema(
                json!({
                    "chat": chat(),
                    "title": { "type": "string" },
                    "state": { "type": "string", "enum": ["open", "completed", "snoozed"] },
                    "snooze_hours": { "type": "number", "exclusiveMinimum": 0, "description": "How long to snooze it. Until the user wakes it, unless given." }
                }),
                &["chat"],
            ),
            read_only: false,
        },
    ]
}

struct Arguments<'a>(&'a Map<String, Value>);

impl Arguments<'_> {
    fn given(&self, name: &str) -> Option<&Value> {
        self.0.get(name).filter(|value| !value.is_null())
    }

    fn optional_text(&self, name: &str) -> Result<Option<String>, String> {
        let Some(value) = self.given(name) else {
            return Ok(None);
        };
        let text = value.as_str().ok_or(format!("{name} must be text"))?.trim();
        Ok((!text.is_empty()).then(|| text.to_owned()))
    }

    fn text(&self, name: &str) -> Result<String, String> {
        self.optional_text(name)?
            .ok_or(format!("{name} must be given and must not be empty"))
    }

    fn flag(&self, name: &str) -> Result<Option<bool>, String> {
        let Some(value) = self.given(name) else {
            return Ok(None);
        };
        let flag = value
            .as_bool()
            .ok_or(format!("{name} must be true or false"));
        flag.map(Some)
    }

    fn number(&self, name: &str) -> Result<Option<usize>, String> {
        let Some(value) = self.given(name) else {
            return Ok(None);
        };
        let number = value
            .as_u64()
            .and_then(|number| usize::try_from(number).ok())
            .filter(|number| *number > 0)
            .ok_or(format!("{name} must be a whole number from 1"));
        number.map(Some)
    }

    fn texts(&self, name: &str) -> Result<Vec<String>, String> {
        let Some(value) = self.given(name) else {
            return Ok(Vec::new());
        };
        let list = value.as_array().ok_or(format!("{name} must be a list"))?;
        list.iter()
            .map(|entry| entry.as_str().map(str::to_owned))
            .collect::<Option<_>>()
            .ok_or(format!("{name} must be a list of texts"))
    }

    fn state(&self) -> Result<Option<ChatState>, String> {
        let hours = match self.given("snooze_hours") {
            None => None,
            Some(hours) => Some(
                hours
                    .as_f64()
                    .filter(|hours| hours.is_finite() && *hours > 0.)
                    .ok_or("snooze_hours must be a number above 0")?,
            ),
        };
        match (self.optional_text("state")?.as_deref(), hours) {
            (None, None) => Ok(None),
            (None | Some("snoozed"), hours) => Ok(Some(ChatState::Snoozed { hours })),
            (Some(_), Some(_)) => Err("snooze_hours needs the state snoozed".into()),
            (Some("open"), None) => Ok(Some(ChatState::Open)),
            (Some("completed"), None) => Ok(Some(ChatState::Completed)),
            (Some(_), None) => Err("state must be open, completed or snoozed".into()),
        }
    }
}

impl ChatTool {
    pub(crate) fn parse(name: &str, arguments: &Value) -> Option<Result<Self, String>> {
        let spec = chat_tools().into_iter().find(|spec| spec.name == name)?;
        Some(Self::parse_as(&spec, arguments))
    }

    fn parse_as(spec: &ToolSpec, arguments: &Value) -> Result<Self, String> {
        let none = Map::new();
        let given = match arguments {
            Value::Null => &none,
            Value::Object(given) => given,
            _ => return Err("the arguments must be an object".into()),
        };
        let known = &spec.input_schema["properties"];
        if let Some(unknown) = given.keys().find(|key| known.get(key.as_str()).is_none()) {
            let names: Vec<&str> = known
                .as_object()
                .into_iter()
                .flat_map(|known| known.keys().map(String::as_str))
                .collect();
            return Err(format!(
                "{} has no argument called {unknown}. It has: {}.",
                spec.name,
                names.join(", ")
            ));
        }
        let given = Arguments(given);
        Ok(match spec.name {
            "chat_options" => Self::Options,
            "chat_start" => Self::Start(StartChat {
                task: given.text("task")?,
                title: given.optional_text("title")?,
                worktree: given
                    .flag("worktree")?
                    .ok_or("worktree must be given: true or false")?,
                independent: given.flag("independent")?.unwrap_or(false),
                harness: given.optional_text("harness")?,
                model: given.optional_text("model")?,
                effort: given.optional_text("effort")?,
                switches: given.texts("switches")?,
                permission_mode: given.optional_text("permission_mode")?,
            }),
            "chat_list" => Self::List {
                query: given.optional_text("query")?,
                limit: given
                    .number("limit")?
                    .unwrap_or(LISTED_UNLESS_ASKED)
                    .min(MOST_LISTED),
            },
            "chat_read" => Self::Read {
                chat: given.text("chat")?,
                before: given.number("before")?,
                message: given.number("message")?,
                steps: given.flag("steps")?.unwrap_or(false),
            },
            "chat_send" => Self::Send {
                chat: given.text("chat")?,
                message: given.text("message")?,
                report_back: given.flag("report_back")?.unwrap_or(true),
            },
            "chat_stop" => Self::Stop {
                chat: given.text("chat")?,
            },
            _ => {
                let title = given.optional_text("title")?;
                let state = given.state()?;
                if title.is_none() && state.is_none() {
                    return Err("give a title, a state or both".into());
                }
                Self::Update {
                    chat: given.text("chat")?,
                    title,
                    state,
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(name: &str, arguments: Value) -> Result<ChatTool, String> {
        ChatTool::parse(name, &arguments).expect("it is a chat tool")
    }

    #[test]
    fn a_subagent_is_described_by_what_was_asked() {
        let task = json!({ "task": " Fix it ", "worktree": true, "model": "opus 5.6", "effort": "medium", "title": null });
        assert_eq!(
            parse("chat_start", task).unwrap(),
            ChatTool::Start(StartChat {
                task: "Fix it".into(),
                worktree: true,
                model: Some("opus 5.6".into()),
                effort: Some("medium".into()),
                ..StartChat::default()
            })
        );
        for wrong in [
            json!({ "task": "Fix it" }),
            json!({ "worktree": false }),
            json!({ "task": "  ", "worktree": false }),
            json!({ "task": "Fix it", "worktree": "yes" }),
            json!({ "task": "Fix it", "worktree": true, "switches": "fast" }),
        ] {
            assert!(parse("chat_start", wrong.clone()).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_misspelled_argument_is_refused_and_not_ignored() {
        let task = json!({ "task": "Fix it", "worktree": true, "reasoning": "high" });
        let error = parse("chat_start", task).unwrap_err();
        assert!(
            error.contains("reasoning") && error.contains("effort"),
            "{error}"
        );
        assert!(parse("chat_options", Value::Null).is_ok());
        assert!(ChatTool::parse("browser_back", &json!({})).is_none());
    }

    #[test]
    fn a_chat_is_put_away_in_one_way_at_a_time() {
        let state = |arguments: Value| {
            let mut all = json!({ "chat": "Fix it" });
            all.as_object_mut()
                .unwrap()
                .extend(arguments.as_object().unwrap().clone());
            match parse("chat_update", all) {
                Ok(ChatTool::Update { state, .. }) => Ok(state),
                Ok(other) => panic!("{other:?}"),
                Err(error) => Err(error),
            }
        };
        let snoozed = |hours| Ok(Some(ChatState::Snoozed { hours }));
        assert_eq!(state(json!({ "snooze_hours": 1.5 })), snoozed(Some(1.5)));
        assert_eq!(state(json!({ "state": "snoozed" })), snoozed(None));
        assert_eq!(state(json!({ "title": "New" })), Ok(None));
        assert!(state(json!({})).is_err());
        assert!(state(json!({ "state": "gone" })).is_err());
        assert!(state(json!({ "state": "open", "snooze_hours": 1 })).is_err());
        assert!(state(json!({ "snooze_hours": -1 })).is_err());
    }

    #[test]
    fn a_list_is_never_longer_than_it_may_be() {
        let limit = |arguments| match parse("chat_list", arguments).unwrap() {
            ChatTool::List { limit, .. } => limit,
            other => panic!("{other:?}"),
        };
        assert_eq!(limit(json!({})), LISTED_UNLESS_ASKED);
        assert_eq!(limit(json!({ "limit": 5_000 })), MOST_LISTED);
        assert!(parse("chat_list", json!({ "limit": 0 })).is_err());
    }
}
