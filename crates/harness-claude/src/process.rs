use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::Duration;
use std::{env, thread};

use anyhow::{Context, Result, bail};
use async_channel::Sender;
use polar_core::{
    HarnessEvent, Message, Model, PermissionMode, Prompt, Response, RunSettings, Session,
    SessionHandle, SessionOptions, UsageLimit,
};
use serde_json::{Value, json};

use crate::translate::{
    Aside, Translator, USAGE_ARGS, cli_effort, cli_mode, complete_args, completion,
    control_request, listed_model_ids, mcp_config, models, plan_tool, settings_flag, usage_limits,
    usage_question,
};

const STDERR_TAIL_BYTES: usize = 2000;
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);
const MODELS_ARGS: [&str; 8] = [
    "--print",
    "--output-format",
    "stream-json",
    "--input-format",
    "stream-json",
    "--verbose",
    "--permission-prompt-tool",
    "stdio",
];
const COMPLETE_TIMEOUT: Duration = Duration::from_secs(60);
const ASIDE_EVERY: Duration = Duration::from_secs(1);

pub(crate) fn complete(binary: &Path, prompt: &Prompt) -> Result<String> {
    let mut child = Command::new(binary)
        .args(complete_args(prompt))
        .current_dir(env::temp_dir())
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_ENTRYPOINT")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("starting Claude Code at {}", binary.display()))?;
    let answer = answer_once(&mut child, &prompt.text);
    let _ = child.kill();
    let _ = child.wait();
    answer
}

fn answer_once(child: &mut Child, text: &str) -> Result<String> {
    let mut stdin = child.stdin.take().context("Claude Code has no stdin")?;
    let stdout = child.stdout.take().context("Claude Code has no stdout")?;
    writeln!(stdin, "{}", Translator::user_message(&text.into()))
        .and_then(|()| stdin.flush())
        .context("writing to Claude Code")?;

    let (answer_tx, answer) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some(found) = completion(&line) {
                let _ = answer_tx.send(found);
                return;
            }
        }
    });
    match answer.recv_timeout(COMPLETE_TIMEOUT) {
        Ok(found) => found,
        Err(RecvTimeoutError::Timeout) => bail!(
            "Claude Code did not answer within {} seconds.",
            COMPLETE_TIMEOUT.as_secs()
        ),
        Err(RecvTimeoutError::Disconnected) => bail!("Claude Code stopped before answering."),
    }
}

pub(crate) fn list_models(binary: &Path) -> Result<Vec<Model>> {
    ask_cli(binary, &MODELS_ARGS, Questions::list_models)
}

pub(crate) fn read_usage(binary: &Path) -> Result<Vec<UsageLimit>> {
    ask_cli(binary, &USAGE_ARGS, |questions| {
        Ok(usage_limits(&questions.ask(usage_question())?))
    })
}

fn ask_cli<T>(
    binary: &Path,
    args: &[&str],
    ask: impl FnOnce(&mut Questions) -> Result<T>,
) -> Result<T> {
    let mut child = Command::new(binary)
        .args(args)
        .current_dir(env::temp_dir())
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_ENTRYPOINT")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("starting Claude Code at {}", binary.display()))?;
    let stdin = child.stdin.take().context("Claude Code has no stdin")?;
    let stdout = child.stdout.take().context("Claude Code has no stdout")?;

    let (answers_tx, answers) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Ok(message) = serde_json::from_str::<Value>(&line)
                && message["type"] == "control_response"
                && answers_tx.send(message).is_err()
            {
                return;
            }
        }
    });
    let mut questions = Questions {
        stdin,
        answers,
        asked: 0,
    };
    let answer = ask(&mut questions);
    drop(questions);
    let _ = child.kill();
    let _ = child.wait();
    answer
}

struct Questions {
    stdin: ChildStdin,
    answers: mpsc::Receiver<Value>,
    asked: usize,
}

impl Questions {
    fn ask(&mut self, request: Value) -> Result<Value> {
        self.asked += 1;
        let id = format!("polar-ask-{}", self.asked);
        writeln!(self.stdin, "{}", control_request(&id, request))
            .and_then(|()| self.stdin.flush())
            .context("writing to Claude Code")?;
        loop {
            let mut answer = self
                .answers
                .recv_timeout(ANSWER_TIMEOUT)
                .context("Claude Code did not answer")?;
            if answer["response"]["request_id"] == id.as_str() {
                if answer["response"]["subtype"] != "success" {
                    bail!(
                        "Claude Code refused a question: {}",
                        answer["response"]["error"]
                    );
                }
                return Ok(answer["response"]["response"].take());
            }
        }
    }

    fn list_models(&mut self) -> Result<Vec<Model>> {
        let initialize = self.ask(json!({ "subtype": "initialize", "hooks": null }))?;
        let settings = self.ask(json!({ "subtype": "get_settings" }))?;
        let mut settings_per_model = Vec::new();
        for model in listed_model_ids(&initialize) {
            self.ask(json!({ "subtype": "set_model", "model": model }))?;
            settings_per_model.push(self.ask(json!({ "subtype": "get_settings" }))?);
        }
        Ok(models(&initialize, &settings, &settings_per_model))
    }
}

struct Shared {
    translator: Mutex<Translator>,
    lines: Mutex<Option<mpsc::Sender<Value>>>,
    events: Sender<HarnessEvent>,
    child: Mutex<Child>,
    stderr_tail: Mutex<String>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn write(&self, line: Value) -> Result<()> {
        let queued = lock(&self.lines)
            .as_ref()
            .is_some_and(|lines| lines.send(line).is_ok());
        if !queued {
            bail!("Claude Code is no longer running.");
        }
        Ok(())
    }

    fn emit(&self, events: Vec<HarnessEvent>) {
        for event in events {
            let _ = self.events.send_blocking(event);
        }
    }
}

fn write_in_background(mut stdin: ChildStdin) -> mpsc::Sender<Value> {
    let (sender, lines) = mpsc::channel::<Value>();
    thread::spawn(move || {
        for line in lines {
            let text = format!("{line}\n");
            let written = stdin
                .write_all(text.as_bytes())
                .and_then(|()| stdin.flush());
            if written.is_err() {
                return;
            }
        }
    });
    sender
}

pub(crate) fn spawn(binary: &Path, options: SessionOptions) -> Result<SessionHandle> {
    let mut command = Command::new(binary);
    command
        .args([
            "--print",
            "--output-format",
            "stream-json",
            "--input-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages",
            "--permission-prompt-tool",
            "stdio",
            "--thinking-display",
            "summarized",
            "--allow-dangerously-skip-permissions",
            "--permission-mode",
            cli_mode(options.permission_mode),
        ])
        .current_dir(&options.working_dir)
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_ENTRYPOINT")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(model) = &options.model {
        command.args(["--model", model]);
    }
    if let Some(effort) = options.effort {
        command.args(["--effort", cli_effort(effort)]);
    }
    if let Some(settings) = settings_flag(&options.toggles) {
        command.args(["--settings", &settings]);
    }
    if let Some(session) = &options.resume {
        command.args(["--resume", &session.native_id]);
        if let Some(cursor) = session.resume_cursor.as_ref().filter(|_| options.rewind) {
            command.args(["--resume-session-at", cursor, "--fork-session"]);
        }
    }
    if let Some(tools) = &options.tools {
        command.args(["--mcp-config", &mcp_config(tools)]);
        command.args(["--allowedTools", &plan_tool()]);
    }

    let mut child = command
        .spawn()
        .with_context(|| format!("starting Claude Code at {}", binary.display()))?;
    let stdin = child.stdin.take().context("Claude Code has no stdin")?;
    let stdout = child.stdout.take().context("Claude Code has no stdout")?;
    let stderr = child.stderr.take().context("Claude Code has no stderr")?;

    let (events_tx, events_rx) = async_channel::unbounded();
    let shared = Arc::new(Shared {
        translator: Mutex::new(
            Translator::new(&options.working_dir, options.permission_mode).resuming(options.resume),
        ),
        lines: Mutex::new(Some(write_in_background(stdin))),
        events: events_tx,
        child: Mutex::new(child),
        stderr_tail: Mutex::new(String::new()),
    });
    shared.write(Translator::initialize())?;

    thread::spawn({
        let shared = shared.clone();
        move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let mut tail = lock(&shared.stderr_tail);
                tail.push_str(&line);
                tail.push('\n');
                if tail.len() > STDERR_TAIL_BYTES {
                    let mut cut = tail.len() - STDERR_TAIL_BYTES;
                    while !tail.is_char_boundary(cut) {
                        cut += 1;
                    }
                    tail.drain(..cut);
                }
            }
        }
    });

    thread::spawn({
        let shared = shared.clone();
        move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let replies = {
                    let mut translator = lock(&shared.translator);
                    let output = translator.handle_line(&line);
                    shared.emit(output.events);
                    output.replies
                };
                for reply in replies {
                    let _ = shared.write(reply);
                }
            }

            let status = lock(&shared.child).wait();
            let detail = exit_detail(status.ok(), &lock(&shared.stderr_tail));
            let events = lock(&shared.translator).process_exited(&detail);
            shared.emit(events);
            lock(&shared.lines).take();
            shared.events.close();
        }
    });

    Ok(SessionHandle {
        session: Box::new(ClaudeSession { shared }),
        events: events_rx,
    })
}

fn move_aside_until_read(shared: Arc<Shared>) {
    thread::spawn(move || {
        loop {
            let Aside { lines, goes_on } = lock(&shared.translator).move_aside();
            let written = lines.into_iter().try_for_each(|line| shared.write(line));
            if !goes_on || written.is_err() {
                return;
            }
            thread::sleep(ASIDE_EVERY);
        }
    });
}

fn exit_detail(status: Option<ExitStatus>, stderr_tail: &str) -> String {
    let how = match status.and_then(|status| status.code()) {
        Some(code) => format!("Claude Code exited with status {code}"),
        None => "Claude Code stopped unexpectedly".to_owned(),
    };
    match stderr_tail.trim() {
        "" => format!("{how}."),
        tail => format!("{how}: {tail}"),
    }
}

struct ClaudeSession {
    shared: Arc<Shared>,
}

impl Session for ClaudeSession {
    fn send(&mut self, message: &Message) -> Result<()> {
        let line = Translator::user_message(message);
        let mut translator = lock(&self.shared.translator);
        self.shared.write(line)?;
        let events = translator.begin_turn();
        self.shared.emit(events);
        Ok(())
    }

    fn steer(&mut self, id: &str, message: &Message) -> Result<()> {
        let (line, is_first) = {
            let mut translator = lock(&self.shared.translator);
            let line = translator.steer(id, message)?;
            (line, translator.begin_moving_aside())
        };
        self.shared.write(line)?;
        if is_first {
            move_aside_until_read(self.shared.clone());
        }
        Ok(())
    }

    fn stop_background(&mut self, id: &str) -> Result<()> {
        self.shared.write(Translator::stop_background(id))
    }

    fn respond(&mut self, request_id: &str, response: Response) -> Result<()> {
        let mut translator = lock(&self.shared.translator);
        let (line, events) = translator.respond(request_id, &response)?;
        if let Some(line) = line {
            self.shared.write(line)?;
        }
        self.shared.emit(events);
        Ok(())
    }

    fn interrupt(&mut self) -> Result<()> {
        let mut translator = lock(&self.shared.translator);
        for line in translator.interrupt() {
            self.shared.write(line)?;
        }
        Ok(())
    }

    fn set_permission_mode(&mut self, mode: PermissionMode) -> Result<()> {
        let mut translator = lock(&self.shared.translator);
        let line = translator.set_permission_mode(mode)?;
        self.shared.write(line)
    }

    fn switch_model(&mut self, settings: &RunSettings) -> Result<()> {
        let mut translator = lock(&self.shared.translator);
        for line in translator.switch_model(settings) {
            self.shared.write(line)?;
        }
        Ok(())
    }
}

impl Drop for ClaudeSession {
    fn drop(&mut self) {
        lock(&self.shared.lines).take();
        if let Ok(mut child) = self.shared.child.try_lock() {
            let _ = child.kill();
        }
    }
}
