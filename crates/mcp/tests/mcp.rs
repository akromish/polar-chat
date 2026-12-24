use std::io::Cursor;
use std::thread;

use polar_mcp::{
    AppTool, BrowserTool, Content, Request, Server, ServerInfo, ToolOutput, app_tools, bridge_args,
    call, command_args, serve,
};
use serde_json::{Value, json};

const INFO: ServerInfo = ServerInfo {
    name: "polar",
    version: "0.0.0",
    instructions: "test",
};

fn exchange(lines: &[Value]) -> Vec<Value> {
    let input: String = lines.iter().map(|line| format!("{line}\n")).collect();
    let mut output = Vec::new();
    let mut calls = Vec::new();
    serve(
        Cursor::new(input),
        &mut output,
        INFO,
        &app_tools(),
        |name, arguments| {
            calls.push((name.to_owned(), arguments));
            ToolOutput::text(format!("ran {name}"))
        },
    )
    .unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0], ("browser_snapshot".to_owned(), json!({})));
    String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn a_client_lists_and_calls_the_browser_tools() {
    let replies = exchange(&[
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "claude", "version": "1"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "browser_snapshot"}}),
        json!({"jsonrpc": "2.0", "id": 4, "method": "resources/list"}),
    ]);
    assert_eq!(replies.len(), 4, "a notification gets no answer");
    assert_eq!(replies[0]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(replies[0]["result"]["serverInfo"]["name"], "polar");
    assert!(replies[0]["result"]["capabilities"]["tools"].is_object());
    let names: Vec<&str> = replies[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"file_open")
            && names.contains(&"browser_navigate")
            && names.contains(&"browser_screenshot")
    );
    assert_eq!(
        replies[2]["result"],
        json!({"content": [{"type": "text", "text": "ran browser_snapshot"}], "isError": false})
    );
    assert_eq!(replies[3]["error"]["code"], -32601);
    let only_reads: Vec<&str> = replies[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|tool| tool["annotations"]["readOnlyHint"] == true)
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        only_reads,
        [
            "terminal_read",
            "plan_update",
            "chat_options",
            "chat_list",
            "chat_read"
        ]
    );
    let always_loaded: Vec<&Value> = replies[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|tool| tool["_meta"]["anthropic/alwaysLoad"] == true)
        .map(|tool| &tool["name"])
        .collect();
    assert_eq!(always_loaded, ["plan_update"]);
}

#[test]
fn every_listed_tool_can_be_parsed_and_bad_arguments_are_refused() {
    let good = json!({"url": "localhost:3000", "ref": "e1", "text": "hi", "key": "Enter", "pixels": 200, "path": "a.md", "steps": ["Look"], "current": 1});
    let good_for_chats = json!({"chat": "Fix it", "task": "Fix it", "worktree": false, "message": "Hi", "title": "New"});
    for tool in app_tools() {
        let mut good = match tool.name.starts_with("chat_") {
            true => good_for_chats.clone(),
            false => good.clone(),
        };
        if tool.name == "chat_read" {
            good["message"] = json!(1);
        }
        good.as_object_mut()
            .unwrap()
            .retain(|name, _| tool.input_schema["properties"].get(name).is_some());
        assert!(
            AppTool::parse(tool.name, &good).is_ok(),
            "{} is listed but not parsed",
            tool.name
        );
        assert_eq!(tool.input_schema["type"], "object");
    }
    assert_eq!(
        AppTool::parse(
            "browser_wait_for",
            &json!({"text": "Done", "timeout_ms": 90_000})
        ),
        Ok(AppTool::Browser(BrowserTool::WaitFor {
            text: "Done".into(),
            timeout_ms: 30_000
        }))
    );
    assert!(AppTool::parse("browser_click", &json!({})).is_err());
    assert!(AppTool::parse("shell", &json!({})).is_err());
    assert_eq!(
        AppTool::parse("file_open", &json!({"path": "docs/report.md", "line": 12})),
        Ok(AppTool::OpenFile {
            path: "docs/report.md".into(),
            line: Some(12)
        })
    );
    assert_eq!(
        AppTool::parse("terminal_read", &json!({})),
        Ok(AppTool::ReadTerminal)
    );
    for bad in [
        json!({}),
        json!({"path": "a", "line": 0}),
        json!({"path": "a", "line": "x"}),
    ] {
        assert!(AppTool::parse("file_open", &bad).is_err(), "{bad}");
    }
}

#[test]
fn a_call_goes_through_the_socket_and_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tools.sock");
    let (server, calls) = Server::listen(&path).unwrap();
    let answering = thread::spawn(move || {
        let call = calls.recv_blocking().unwrap();
        assert_eq!(call.request.chat, "chat-1");
        assert_eq!(call.request.token, "secret");
        assert_eq!(call.request.arguments, json!({"ref": "e3"}));
        call.answer(ToolOutput {
            content: vec![
                Content::Text {
                    text: "Clicked e3.".into(),
                },
                Content::png(b"\x89PNG"),
            ],
            is_error: false,
        });
    });
    let output = call(
        &path,
        &Request {
            chat: "chat-1".into(),
            token: "secret".into(),
            tool: "browser_click".into(),
            arguments: json!({"ref": "e3"}),
        },
    )
    .unwrap();
    answering.join().unwrap();
    assert_eq!(output.content.len(), 2);
    assert_eq!(
        output.content[1],
        Content::Image {
            data: "iVBORw==".into(),
            mime_type: "image/png".into()
        }
    );
    drop(server);
    assert!(!path.exists(), "the socket is removed when the server goes");
}

#[test]
fn the_bridge_is_started_with_the_arguments_it_reads_back() {
    for shows_plan in [false, true] {
        let args = polar_mcp::BridgeArgs {
            socket: "/tmp/polar.sock".into(),
            chat: "chat-1".into(),
            token: "secret".into(),
            shows_plan,
        };
        let mut command = vec!["/Applications/Polar Code".to_owned()];
        command.extend(command_args(&args));
        assert_eq!(bridge_args(&command), Some(args));
    }
    assert_eq!(bridge_args(&["polar-code".to_owned()]), None);
}
