use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;
use std::{env, fs, process, thread};

use serde_json::{Value, json};

pub struct Dialect {
    pub turn_method: &'static str,
    pub interrupt_method: &'static str,
    pub end_interrupted: fn(turn: &Value, answer_id: &Value) -> Vec<Value>,
}

struct Entry {
    from_agent: bool,
    line: Value,
}

struct Fake {
    dialect: Dialect,
    stdin: Receiver<Value>,
    delay: Duration,
    exit_after_lines: Option<usize>,
    lines_printed: usize,
    joined: Vec<Value>,
}

const SCOPED_IDS: [&str; 6] = [
    "id",
    "itemId",
    "turnId",
    "toolCallId",
    "messageId",
    "requestId",
];

pub fn run(dialect: Dialect) {
    let path = env::var("FAKE_AGENT_TRANSCRIPT").expect("FAKE_AGENT_TRANSCRIPT is not set");
    let transcript = fs::read_to_string(&path).expect("the transcript can be read");
    if let Ok(args_file) = env::var("FAKE_AGENT_ARGS_FILE") {
        let args: Vec<String> = env::args().skip(1).collect();
        fs::write(args_file, args.join("\n")).expect("the arguments can be saved");
    }
    let received_file = env::var("FAKE_AGENT_RECEIVED_FILE").ok();

    let (sender, stdin) = mpsc::channel();
    thread::spawn(move || {
        let mut received = received_file.map(|path| fs::File::create(path).unwrap());
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if let Some(file) = &mut received {
                let _ = writeln!(file, "{line}");
            }
            if let Ok(message) = serde_json::from_str::<Value>(&line)
                && sender.send(message).is_err()
            {
                return;
            }
        }
    });

    let entries: Vec<Entry> = transcript
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|raw| {
            let mut entry: Value = serde_json::from_str(raw).expect("a transcript line is JSON");
            Entry {
                from_agent: entry["dir"] == "out",
                line: entry["line"].take(),
            }
        })
        .collect();
    let answers = recorded_answers(&entries, dialect.turn_method);
    let turns = split_into_turns(entries, dialect.turn_method);
    Fake {
        dialect,
        stdin,
        delay: env_number("FAKE_AGENT_DELAY_MS").map_or(Duration::ZERO, Duration::from_millis),
        exit_after_lines: env_number("FAKE_AGENT_EXIT_AFTER_LINES").map(|lines| lines as usize),
        lines_printed: 0,
        joined: Vec::new(),
    }
    .serve(&turns, &answers);
}

fn env_number(name: &str) -> Option<u64> {
    env::var(name).ok()?.parse().ok()
}

type Answers = HashMap<String, Vec<Value>>;

fn recorded_answers(entries: &[Entry], turn_method: &str) -> Answers {
    let mut asked = HashMap::new();
    let mut answers = Answers::new();
    for Entry { from_agent, line } in entries {
        let method = line["method"].as_str();
        match (from_agent, method) {
            (false, Some(method)) if method != turn_method && !line["id"].is_null() => {
                asked.insert(line["id"].to_string(), method.to_owned());
            }
            (true, None) => {
                if let Some(method) = asked.remove(&line["id"].to_string()) {
                    answers.entry(method).or_default().push(line.clone());
                }
            }
            _ => {}
        }
    }
    answers
}

fn answer_in_turn(answers: &Answers, given: &mut HashMap<String, usize>, method: &str) -> Value {
    let recorded = answers.get(method).map_or(&[][..], Vec::as_slice);
    let nth = given.entry(method.to_owned()).or_default();
    let answer = recorded.get(*nth).or(recorded.last());
    *nth += 1;
    answer.cloned().unwrap_or_else(
        || json!({ "error": { "code": -32601, "message": format!("{method} was not recorded") } }),
    )
}

fn split_into_turns(entries: Vec<Entry>, turn_method: &str) -> Vec<(Value, Vec<Entry>)> {
    let mut turns: Vec<(Value, Vec<Entry>)> = Vec::new();
    for entry in entries {
        if !entry.from_agent && entry.line["method"] == turn_method {
            turns.push((entry.line["id"].clone(), Vec::new()));
        } else if let Some((_, turn)) = turns.last_mut() {
            turn.push(entry);
        }
    }
    turns
}

impl Fake {
    fn serve(&mut self, turns: &[(Value, Vec<Entry>)], answers: &Answers) {
        let mut played = 0;
        let mut given = HashMap::new();
        while let Ok(message) = self.stdin.recv() {
            let Some(method) = message["method"].as_str() else {
                continue;
            };
            if method == self.dialect.turn_method {
                assert!(!turns.is_empty(), "the transcript contains no turns");
                let (recorded_id, turn) = &turns[played % turns.len()];
                let cycle = played / turns.len();
                played += 1;
                if !self.play(&message, recorded_id, turn, cycle) {
                    return;
                }
            } else if !message["id"].is_null() {
                let mut answer = answer_in_turn(answers, &mut given, method);
                answer["id"] = message["id"].clone();
                self.print(&answer);
            }
        }
    }

    fn play(&mut self, request: &Value, recorded_id: &Value, turn: &[Entry], cycle: usize) -> bool {
        for entry in turn {
            if entry.from_agent {
                while let Ok(message) = self.stdin.try_recv() {
                    if self.is_interrupt(&message) {
                        self.end_interrupted(request, turn, cycle, &message);
                        return true;
                    }
                    self.join(&message);
                }
                let mut line = entry.line.clone();
                let answers_the_turn = line["method"].is_null() && line["id"] == *recorded_id;
                if cycle > 0 {
                    suffix_ids(&mut line, None, &format!("-replay{cycle}"));
                }
                if answers_the_turn {
                    line["id"] = request["id"].clone();
                }
                self.print(&line);
                if answers_the_turn {
                    for id in std::mem::take(&mut self.joined) {
                        line["id"] = id;
                        self.print(&line);
                    }
                }
                continue;
            }
            let expects_interrupt = self.is_interrupt(&entry.line);
            loop {
                let Ok(message) = self.stdin.recv() else {
                    return false;
                };
                if self.is_interrupt(&message) {
                    if expects_interrupt {
                        break;
                    }
                    self.end_interrupted(request, turn, cycle, &message);
                    return true;
                }
                if message["method"] == entry.line["method"] {
                    break;
                }
                self.join(&message);
            }
        }
        true
    }

    fn join(&mut self, message: &Value) {
        if message["method"] == self.dialect.turn_method {
            self.joined.push(message["id"].clone());
        }
    }

    fn is_interrupt(&self, message: &Value) -> bool {
        message["method"] == self.dialect.interrupt_method
    }

    fn end_interrupted(
        &mut self,
        request: &Value,
        turn: &[Entry],
        cycle: usize,
        interrupt: &Value,
    ) {
        if !interrupt["id"].is_null() {
            self.print(&json!({ "id": interrupt["id"], "result": {} }));
        }
        let mut started = turn
            .iter()
            .find(|entry| entry.from_agent && entry.line["params"]["turn"].is_object())
            .map(|entry| entry.line.clone())
            .unwrap_or_default();
        if cycle > 0 {
            suffix_ids(&mut started, None, &format!("-replay{cycle}"));
        }
        let joined = std::mem::take(&mut self.joined);
        for id in [request["id"].clone()].into_iter().chain(joined) {
            for line in (self.dialect.end_interrupted)(&started, &id) {
                self.print(&line);
            }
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
            eprintln!("fake agent: simulated crash");
            process::exit(3);
        }
        if !self.delay.is_zero() {
            thread::sleep(self.delay);
        }
    }
}

fn suffix_ids(value: &mut Value, key: Option<&str>, suffix: &str) {
    let scoped = key.is_some_and(|key| SCOPED_IDS.contains(&key));
    match value {
        Value::String(text) if scoped => text.push_str(suffix),
        Value::Number(number) if scoped => *value = Value::String(format!("{number}{suffix}")),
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
