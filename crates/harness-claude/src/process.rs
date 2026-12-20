//! Runs the Claude Code CLI as a child process and connects it to a
//! [`Translator`].
//!
//! One process serves a whole session: it stays alive between turns and
//! takes each user message on its stdin.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

use anyhow::{Context, Result, bail};
use async_channel::Sender;
use polar_core::{HarnessEvent, PermissionMode, Response, Session, SessionHandle, SessionOptions};
use serde_json::Value;

use crate::translate::{Translator, cli_mode};

/// How much of the CLI's error output is kept to explain a failure.
const STDERR_TAIL_BYTES: usize = 2000;

struct Shared {
    /// Holding this lock while emitting keeps events in the order the
    /// translator produced them, across the reader thread and commands.
    translator: Mutex<Translator>,
    /// `None` once the process has gone or the session was dropped.
    stdin: Mutex<Option<ChildStdin>>,
    events: Sender<HarnessEvent>,
    child: Mutex<Child>,
    stderr_tail: Mutex<String>,
}

/// A panic on another thread must not take the session down with it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn write(&self, line: &Value) -> Result<()> {
        let mut stdin = lock(&self.stdin);
        let Some(pipe) = stdin.as_mut() else {
            bail!("Claude Code is no longer running.");
        };
        writeln!(pipe, "{line}")
            .and_then(|()| pipe.flush())
            .context("writing to Claude Code")
    }

    fn emit(&self, events: Vec<HarnessEvent>) {
        for event in events {
            // A closed channel means nobody is listening any more.
            let _ = self.events.send_blocking(event);
        }
    }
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
            // Routes permission prompts to us over the same pipes.
            "--permission-prompt-tool",
            "stdio",
            "--permission-mode",
            cli_mode(options.permission_mode),
        ])
        .current_dir(&options.working_dir)
        // When this app is itself started from a Claude Code session, the
        // CLI must not think it is nested inside that one.
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_ENTRYPOINT")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(model) = &options.model {
        command.args(["--model", model]);
    }
    if let Some(session) = &options.resume {
        command.args(["--resume", &session.native_id]);
    }

    let mut child = command
        .spawn()
        .with_context(|| format!("starting Claude Code at {}", binary.display()))?;
    let stdin = child.stdin.take().context("Claude Code has no stdin")?;
    let stdout = child.stdout.take().context("Claude Code has no stdout")?;
    let stderr = child.stderr.take().context("Claude Code has no stderr")?;

    let (events_tx, events_rx) = async_channel::unbounded();
    let shared = Arc::new(Shared {
        translator: Mutex::new(Translator::new(
            &options.working_dir,
            options.permission_mode,
        )),
        stdin: Mutex::new(Some(stdin)),
        events: events_tx,
        child: Mutex::new(child),
        stderr_tail: Mutex::new(String::new()),
    });
    shared.write(&Translator::initialize())?;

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
                    let _ = shared.write(&reply);
                }
            }

            // The output ended, so the process is gone or going.
            let status = lock(&shared.child).wait();
            let detail = exit_detail(status.ok(), &lock(&shared.stderr_tail));
            let events = lock(&shared.translator).process_exited(&detail);
            shared.emit(events);
            lock(&shared.stdin).take();
            shared.events.close();
        }
    });

    Ok(SessionHandle {
        session: Box::new(ClaudeSession { shared }),
        events: events_rx,
    })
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
    fn send(&mut self, text: &str) -> Result<()> {
        // The lock is held across the write so that the CLI's reply cannot
        // be translated before the turn has been marked as started.
        let mut translator = lock(&self.shared.translator);
        self.shared.write(&Translator::user_message(text))?;
        let events = translator.begin_turn();
        self.shared.emit(events);
        Ok(())
    }

    fn respond(&mut self, request_id: &str, response: Response) -> Result<()> {
        let mut translator = lock(&self.shared.translator);
        let (line, events) = translator.respond(request_id, &response)?;
        self.shared.write(&line)?;
        self.shared.emit(events);
        Ok(())
    }

    fn interrupt(&mut self) -> Result<()> {
        let mut translator = lock(&self.shared.translator);
        match translator.interrupt() {
            Some(line) => self.shared.write(&line),
            None => Ok(()),
        }
    }

    fn set_permission_mode(&mut self, mode: PermissionMode) -> Result<()> {
        let mut translator = lock(&self.shared.translator);
        let line = translator.set_permission_mode(mode)?;
        self.shared.write(&line)
    }
}

impl Drop for ClaudeSession {
    fn drop(&mut self) {
        lock(&self.shared.stdin).take();
        // If the reader thread already holds the child, it is reaping a
        // process that has exited, and there is nothing left to stop.
        if let Ok(mut child) = self.shared.child.try_lock() {
            let _ = child.kill();
        }
    }
}
