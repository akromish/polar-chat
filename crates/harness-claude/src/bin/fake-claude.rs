//! A stand-in for the `claude` CLI that replays a recorded session.
//!
//! It exists for the adapter's tests, which need a real child process to
//! talk to but must not call a model. It reads the transcript named by
//! `FAKE_CLAUDE_TRANSCRIPT` (see `tools/record.py` for the format) and, for
//! each user message it receives, prints the next recorded turn.
//!
//! - Where the recording shows a permission answer being sent, it waits for
//!   one before continuing.
//! - Where the recording shows an interrupt being sent, it waits for one and
//!   then plays what the real CLI printed afterwards.
//! - An interrupt at any other time ends the turn the way the real CLI does.
//! - When the recorded turns run out it starts over, changing ids so they
//!   stay unique.
//!
//! Other settings: `FAKE_CLAUDE_DELAY_MS` pauses between lines,
//! `FAKE_CLAUDE_EXIT_AFTER_LINES` simulates a crash mid-turn, and
//! `FAKE_CLAUDE_ARGS_FILE` saves the arguments it was started with.

use std::io::{BufRead, Write};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;
use std::{env, fs, process, thread};

use serde_json::{Value, json};

struct Entry {
    /// "in" for what was sent to the CLI, "out" for what it printed.
    direction: String,
    line: Value,
}

struct Fake {
    stdin: Receiver<Value>,
    delay: Duration,
    exit_after_lines: Option<usize>,
    lines_printed: usize,
}

enum TurnEnd {
    Finished,
    /// Standard input closed: the session is over.
    InputClosed,
}

fn main() {
    let path = env::var("FAKE_CLAUDE_TRANSCRIPT").expect("FAKE_CLAUDE_TRANSCRIPT is not set");
    let transcript = fs::read_to_string(&path).expect("the transcript can be read");
    if let Ok(args_file) = env::var("FAKE_CLAUDE_ARGS_FILE") {
        let args: Vec<String> = env::args().skip(1).collect();
        fs::write(args_file, args.join("\n")).expect("the arguments can be saved");
    }

    let turns = split_into_turns(&transcript);
    assert!(!turns.is_empty(), "{path} contains no turns");

    let (stdin_tx, stdin_rx) = mpsc::channel();
    thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if let Ok(message) = serde_json::from_str::<Value>(&line)
                && stdin_tx.send(message).is_err()
            {
                return;
            }
        }
    });

    let mut fake = Fake {
        stdin: stdin_rx,
        delay: env_number("FAKE_CLAUDE_DELAY_MS").map_or(Duration::ZERO, Duration::from_millis),
        exit_after_lines: env_number("FAKE_CLAUDE_EXIT_AFTER_LINES").map(|lines| lines as usize),
        lines_printed: 0,
    };
    let mut played = 0;
    while let Ok(message) = fake.stdin.recv() {
        match message["type"].as_str() {
            Some("control_request") => fake.acknowledge(&message),
            Some("user") => {
                let turn = &turns[played % turns.len()];
                let cycle = played / turns.len();
                played += 1;
                if let TurnEnd::InputClosed = fake.play(turn, cycle) {
                    return;
                }
            }
            _ => {}
        }
    }
}

fn env_number(name: &str) -> Option<u64> {
    env::var(name).ok()?.parse().ok()
}

/// A turn is everything recorded after one user message, up to the next.
fn split_into_turns(transcript: &str) -> Vec<Vec<Entry>> {
    let mut turns: Vec<Vec<Entry>> = Vec::new();
    for raw in transcript.lines().filter(|line| !line.trim().is_empty()) {
        let mut entry: Value = serde_json::from_str(raw).expect("a transcript line is JSON");
        let direction = entry["dir"].as_str().unwrap_or_default().to_owned();
        let line = entry["line"].take();
        let is_initialize = line["request"]["subtype"] == "initialize"
            || line["response"]["request_id"] == "init-1";
        if direction == "exit" || is_initialize {
            continue;
        }
        if direction == "in" && line["type"] == "user" {
            turns.push(Vec::new());
        } else if let Some(turn) = turns.last_mut() {
            turn.push(Entry { direction, line });
        }
    }
    turns
}

fn is_interrupt(message: &Value) -> bool {
    message["type"] == "control_request" && message["request"]["subtype"] == "interrupt"
}

impl Fake {
    fn print(&mut self, line: &Value) {
        let mut stdout = std::io::stdout().lock();
        // If nobody is reading any more there is nothing useful left to do.
        if writeln!(stdout, "{line}")
            .and_then(|()| stdout.flush())
            .is_err()
        {
            process::exit(0);
        }
        drop(stdout);
        self.lines_printed += 1;
        if self.exit_after_lines == Some(self.lines_printed) {
            eprintln!("fake-claude: simulated crash");
            process::exit(3);
        }
        if !self.delay.is_zero() {
            thread::sleep(self.delay);
        }
    }

    /// Answers a control request that needs nothing more than a yes.
    fn acknowledge(&mut self, request: &Value) {
        let response = match is_interrupt(request) {
            true => json!({ "still_queued": [] }),
            false => json!({}),
        };
        self.print(&json!({
            "type": "control_response",
            "response": {
                "subtype": "success",
                "request_id": request["request_id"],
                "response": response,
            },
        }));
    }

    /// Ends the turn the way the real CLI does when interrupted.
    fn end_interrupted(&mut self, request: &Value) {
        self.acknowledge(request);
        self.print(&json!({
            "type": "user",
            "message": {
                "role": "user",
                "content": [{ "type": "text", "text": "[Request interrupted by user]" }],
            },
            "parent_tool_use_id": null,
        }));
        self.print(&json!({
            "type": "result",
            "subtype": "error_during_execution",
            "is_error": true,
            "errors": ["interrupted"],
        }));
    }

    fn play(&mut self, turn: &[Entry], cycle: usize) -> TurnEnd {
        // Set once the recorded interrupt has been matched by a real one.
        let mut recorded_interrupt: Option<Value> = None;

        for entry in turn {
            let line = unique_for_cycle(&entry.line, cycle);
            if entry.direction == "out" {
                // An interrupt the recording did not have ends the turn here.
                while let Ok(message) = self.stdin.try_recv() {
                    if is_interrupt(&message) {
                        self.end_interrupted(&message);
                        return TurnEnd::Finished;
                    }
                }
                // The recorded reply to the recorded interrupt goes out
                // under the id of the interrupt that actually arrived.
                if line["type"] == "control_response"
                    && let Some(request) = recorded_interrupt.take()
                {
                    self.acknowledge(&request);
                    continue;
                }
                self.print(&line);
                continue;
            }

            // The recording sent something here; wait for its counterpart.
            let awaiting_interrupt = is_interrupt(&line);
            loop {
                let Ok(message) = self.stdin.recv() else {
                    return TurnEnd::InputClosed;
                };
                if is_interrupt(&message) {
                    if awaiting_interrupt {
                        recorded_interrupt = Some(message);
                        break;
                    }
                    self.end_interrupted(&message);
                    return TurnEnd::Finished;
                }
                if !awaiting_interrupt && message["type"] == line["type"] {
                    break;
                }
            }
        }
        TurnEnd::Finished
    }
}

/// When the transcript is replayed a second time, its ids must not repeat.
fn unique_for_cycle(line: &Value, cycle: usize) -> Value {
    let mut line = line.clone();
    if cycle > 0 {
        suffix_ids(&mut line, None, &format!("-replay{cycle}"));
    }
    line
}

fn suffix_ids(value: &mut Value, key: Option<&str>, suffix: &str) {
    match value {
        Value::String(text) => {
            let is_id =
                text.starts_with("msg_") || text.starts_with("toolu_") || key == Some("request_id");
            if is_id {
                text.push_str(suffix);
            }
        }
        Value::Array(items) => {
            for item in items {
                suffix_ids(item, None, suffix);
            }
        }
        Value::Object(fields) => {
            for (key, field) in fields {
                suffix_ids(field, Some(key), suffix);
            }
        }
        _ => {}
    }
}
