use polar_remote::PROTOCOL;
use polar_remote::wire::{ToApp, ToHost};
use serde_json::Value;

const EXAMPLES: &str = include_str!("wire.jsonl");

fn example<T: serde::Serialize + serde::de::DeserializeOwned>(value: &Value) -> Value {
    let parsed: T =
        serde_json::from_value(value.clone()).unwrap_or_else(|error| panic!("{error} in {value}"));
    serde_json::to_value(parsed).unwrap()
}

#[test]
fn the_other_side_of_this_protocol_is_still_understood() {
    let mut lines = EXAMPLES.lines().map(|line| {
        serde_json::from_str::<Value>(line).unwrap_or_else(|error| panic!("{error}: {line}"))
    });
    assert_eq!(
        lines.next().unwrap(),
        serde_json::json!({ "protocol": PROTOCOL }),
        "a new protocol needs new examples"
    );
    for line in lines {
        let again = match (line.get("to_host"), line.get("to_app")) {
            (Some(frame), None) => serde_json::json!({ "to_host": example::<ToHost>(frame) }),
            (None, Some(frame)) => serde_json::json!({ "to_app": example::<ToApp>(frame) }),
            _ => panic!("a line goes one way: {line}"),
        };
        assert_eq!(
            again, line,
            "this changes what goes over the wire: raise PROTOCOL and write the examples anew"
        );
    }
}
