use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::thread;

use polar_mcp::{Server, ToolOutput};
use serde_json::{Value, json};

#[test]
fn the_app_started_as_a_bridge_speaks_mcp_and_forwards_calls() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("tools.sock");
    let (_server, calls) = Server::listen(&socket).unwrap();
    let answering = thread::spawn(move || {
        let call = calls.recv_blocking().unwrap();
        let request = call.request.clone();
        call.answer(ToolOutput::text("Page: Example"));
        request
    });

    let mut bridge = Command::new(env!("CARGO_BIN_EXE_polar-chat"))
        .args(["mcp", "--socket"])
        .arg(&socket)
        .args(["--chat", "chat-1", "--token", "secret"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = bridge.stdin.take().unwrap();
    let mut output = BufReader::new(bridge.stdout.take().unwrap());
    let mut exchange = |message: Value| -> Value {
        writeln!(input, "{message}").unwrap();
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };

    let hello = exchange(
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}}),
    );
    assert_eq!(hello["result"]["serverInfo"]["name"], "polar");
    let listed = exchange(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}));
    assert!(listed["result"]["tools"].as_array().unwrap().len() >= 10);
    let answered = exchange(
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "browser_snapshot", "arguments": {}}}),
    );
    assert_eq!(answered["result"]["content"][0]["text"], "Page: Example");

    let request = answering.join().unwrap();
    assert_eq!(
        (request.chat.as_str(), request.token.as_str()),
        ("chat-1", "secret")
    );
    assert_eq!(request.tool, "browser_snapshot");
    drop(input);
    assert!(bridge.wait().unwrap().success());
}
