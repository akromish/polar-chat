use serde_json::{Value, json};

const METHOD_NOT_FOUND: i64 = -32601;

#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Notification {
        method: String,
        params: Value,
    },
    Answer {
        id: Value,
        result: Result<Value, Value>,
    },
}

impl Incoming {
    pub fn parse(line: &str) -> Option<Self> {
        let mut message: Value = serde_json::from_str(line).ok()?;
        let id = message.get_mut("id").map(Value::take);
        let method = message["method"].as_str().map(str::to_owned);
        Some(match (id, method) {
            (Some(id), Some(method)) => Incoming::Request {
                id,
                method,
                params: message["params"].take(),
            },
            (None, Some(method)) => Incoming::Notification {
                method,
                params: message["params"].take(),
            },
            (Some(id), None) => Incoming::Answer {
                id,
                result: match message.get_mut("error").map(Value::take) {
                    Some(error) if !error.is_null() => Err(error),
                    _ => Ok(message["result"].take()),
                },
            },
            (None, None) => return None,
        })
    }
}

pub fn request(id: impl Into<Value>, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id.into(), "method": method, "params": params })
}

pub fn notification(method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "method": method, "params": params })
}

pub fn response(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

pub fn failure(id: Value, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": METHOD_NOT_FOUND, "message": message },
    })
}

pub fn error_text(error: &Value) -> String {
    let message = error["message"].as_str().unwrap_or_default();
    let detail = match &error["data"] {
        Value::String(text) => Some(text.as_str()),
        data => data["message"].as_str().or(data["details"].as_str()),
    };
    match (message, detail) {
        ("", None) => error.to_string(),
        ("", Some(detail)) => detail.to_owned(),
        (message, Some(detail)) if !message.contains(detail) => format!("{message}: {detail}"),
        (message, _) => message.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_a_request_a_notification_or_an_answer() {
        assert_eq!(
            Incoming::parse(r#"{"id":0,"method":"ask","params":{"a":1}}"#),
            Some(Incoming::Request {
                id: json!(0),
                method: "ask".into(),
                params: json!({ "a": 1 }),
            })
        );
        assert_eq!(
            Incoming::parse(r#"{"method":"tell","params":{}}"#),
            Some(Incoming::Notification {
                method: "tell".into(),
                params: json!({}),
            })
        );
        assert_eq!(
            Incoming::parse(r#"{"id":"x","result":{"ok":true}}"#),
            Some(Incoming::Answer {
                id: json!("x"),
                result: Ok(json!({ "ok": true })),
            })
        );
        assert_eq!(
            Incoming::parse(r#"{"id":1,"error":{"message":"no"}}"#),
            Some(Incoming::Answer {
                id: json!(1),
                result: Err(json!({ "message": "no" })),
            })
        );
        assert_eq!(Incoming::parse("Starting up..."), None);
        assert_eq!(Incoming::parse("{}"), None);
    }

    #[test]
    fn an_error_reads_as_its_message_with_any_detail() {
        assert_eq!(error_text(&json!({ "message": "No model" })), "No model");
        assert_eq!(
            error_text(&json!({ "message": "Internal error", "data": { "details": "Bad key" } })),
            "Internal error: Bad key"
        );
        assert_eq!(error_text(&json!({ "code": 3 })), r#"{"code":3}"#);
    }
}
