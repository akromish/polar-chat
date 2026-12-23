use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, Write};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;
use std::{env, fs, process, thread};

use serde_json::{Value, json};

struct Entry {
    direction: String,
    line: Value,
}

struct Fake {
    recorded_answers: HashMap<String, VecDeque<Value>>,
    stdin: Receiver<Value>,
    delay: Duration,
    exit_after_lines: Option<usize>,
    lines_printed: usize,
    steers: VecDeque<Value>,
}

enum TurnEnd {
    Finished,
    InputClosed,
}

fn main() {
    let path = env::var("FAKE_CLAUDE_TRANSCRIPT").expect("FAKE_CLAUDE_TRANSCRIPT is not set");
    let transcript = fs::read_to_string(&path).expect("the transcript can be read");
    if let Ok(args_file) = env::var("FAKE_CLAUDE_ARGS_FILE") {
        let args: Vec<String> = env::args().skip(1).collect();
        let unfinished = format!("{args_file}.unfinished");
        fs::write(&unfinished, args.join("\n"))
            .and_then(|()| fs::rename(unfinished, args_file))
            .expect("the arguments can be saved");
    }

    let turns = split_into_turns(&transcript);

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
        recorded_answers: recorded_answers(&transcript),
        stdin: stdin_rx,
        delay: env_number("FAKE_CLAUDE_DELAY_MS").map_or(Duration::ZERO, Duration::from_millis),
        exit_after_lines: env_number("FAKE_CLAUDE_EXIT_AFTER_LINES").map(|lines| lines as usize),
        lines_printed: 0,
        steers: VecDeque::new(),
    };
    let mut played = 0;
    while let Some(message) = fake.next_message() {
        match message["type"].as_str() {
            Some("control_request") => fake.acknowledge(&message),
            Some("user") => {
                assert!(!turns.is_empty(), "{path} contains no turns");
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

fn recorded_answers(transcript: &str) -> HashMap<String, VecDeque<Value>> {
    let mut asked: HashMap<String, String> = HashMap::new();
    let mut answers: HashMap<String, VecDeque<Value>> = HashMap::new();
    for mut entry in transcript
        .lines()
        .filter_map(|raw| serde_json::from_str::<Value>(raw).ok())
    {
        let line = &mut entry["line"];
        if line["type"] == "control_request" {
            if let (Some(id), Some(subtype)) = (
                line["request_id"].as_str(),
                line["request"]["subtype"].as_str(),
            ) {
                asked.insert(id.to_owned(), subtype.to_owned());
            }
        } else if line["type"] == "control_response"
            && let Some(subtype) = line["response"]["request_id"]
                .as_str()
                .and_then(|id| asked.get(id))
        {
            answers
                .entry(subtype.clone())
                .or_default()
                .push_back(line["response"]["response"].take());
        }
    }
    answers
}

fn is_interrupt(message: &Value) -> bool {
    message["type"] == "control_request" && message["request"]["subtype"] == "interrupt"
}

impl Fake {
    fn next_message(&mut self) -> Option<Value> {
        match self.steers.pop_front() {
            Some(steer) => {
                self.report(&steer["uuid"], "started");
                Some(steer)
            }
            None => self.stdin.recv().ok(),
        }
    }

    fn report(&mut self, uuid: &Value, state: &str) {
        self.print(&json!({ "type": "command_lifecycle", "command_uuid": uuid, "state": state }));
    }

    fn received_mid_turn(&mut self, message: &Value) {
        if message["type"] == "user" {
            self.report(&message["uuid"], "queued");
            self.steers.push_back(message.clone());
        } else if message["request"]["subtype"] == "cancel_async_message" {
            let uuid = &message["request"]["message_uuid"];
            self.steers.retain(|steer| steer["uuid"] != *uuid);
            self.report(uuid, "cancelled");
            self.acknowledge(message);
        } else if message["request"]["subtype"] == "get_settings" {
            self.acknowledge(message);
        }
    }

    fn print(&mut self, line: &Value) {
        let mut stdout = std::io::stdout().lock();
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

    fn acknowledge(&mut self, request: &Value) {
        let response = if is_interrupt(request) {
            json!({ "still_queued": [] })
        } else {
            let subtype = request["request"]["subtype"].as_str().unwrap_or_default();
            match self.recorded_answers.get_mut(subtype) {
                Some(answers) if answers.len() > 1 => answers.pop_front().unwrap_or_default(),
                Some(answers) => answers.front().cloned().unwrap_or_default(),
                None => json!({}),
            }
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
        let mut recorded_interrupt: Option<Value> = None;

        for entry in turn {
            let line = unique_for_cycle(&entry.line, cycle);
            if entry.direction == "out" {
                while let Ok(message) = self.stdin.try_recv() {
                    if is_interrupt(&message) {
                        self.end_interrupted(&message);
                        return TurnEnd::Finished;
                    }
                    self.received_mid_turn(&message);
                }
                if line["type"] == "control_response"
                    && let Some(request) = recorded_interrupt.take()
                {
                    self.acknowledge(&request);
                    continue;
                }
                self.print(&line);
                continue;
            }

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
                self.received_mid_turn(&message);
            }
        }
        TurnEnd::Finished
    }
}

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
            let is_id = text.starts_with("msg_")
                || text.starts_with("toolu_")
                || matches!(key, Some("request_id" | "uuid"));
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
