use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;

use anyhow::{Context, Result, bail};
use async_channel::{Receiver, Sender};
use polar_core::HarnessEvent;
use serde_json::Value;

use crate::Incoming;

const STDERR_TAIL_BYTES: usize = 2000;

#[derive(Debug, Default, PartialEq)]
pub struct Output {
    pub events: Vec<HarnessEvent>,
    pub messages: Vec<Value>,
}

impl Output {
    pub fn events(events: Vec<HarnessEvent>) -> Self {
        Self {
            events,
            ..Self::default()
        }
    }

    pub fn message(message: Value) -> Self {
        Self {
            messages: vec![message],
            ..Self::default()
        }
    }

    pub fn extend(&mut self, other: Output) {
        self.events.extend(other.events);
        self.messages.extend(other.messages);
    }
}

pub trait Protocol: Send + 'static {
    fn open(&mut self) -> Output;

    fn receive(&mut self, message: Incoming) -> Output;

    fn exited(&mut self, detail: &str) -> Vec<HarnessEvent>;
}

struct Shared<P> {
    name: String,
    protocol: Mutex<P>,
    lines: Mutex<Option<mpsc::Sender<Value>>>,
    events: Sender<HarnessEvent>,
    child: Mutex<Child>,
    stderr_tail: Mutex<String>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<P> Shared<P> {
    fn deliver(&self, output: Output) -> Result<()> {
        for message in output.messages {
            let queued = lock(&self.lines)
                .as_ref()
                .is_some_and(|lines| lines.send(message).is_ok());
            if !queued {
                bail!("{} is no longer running.", self.name);
            }
        }
        for event in output.events {
            let _ = self.events.send_blocking(event);
        }
        Ok(())
    }
}

pub struct Connection<P: Protocol> {
    shared: Arc<Shared<P>>,
}

impl<P: Protocol> Connection<P> {
    pub fn start(
        name: &str,
        mut command: Command,
        protocol: P,
    ) -> Result<(Self, Receiver<HarnessEvent>)> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("starting {name}"))?;
        let stdin = child.stdin.take().context("the process has no stdin")?;
        let stdout = child.stdout.take().context("the process has no stdout")?;
        let stderr = child.stderr.take().context("the process has no stderr")?;

        let (events, receiver) = async_channel::unbounded();
        let shared = Arc::new(Shared {
            name: name.to_owned(),
            protocol: Mutex::new(protocol),
            lines: Mutex::new(Some(write_in_background(stdin))),
            events,
            child: Mutex::new(child),
            stderr_tail: Mutex::new(String::new()),
        });
        let opening = lock(&shared.protocol).open();
        shared.deliver(opening)?;

        thread::spawn({
            let shared = shared.clone();
            move || shared.keep_stderr_tail(stderr)
        });
        thread::spawn({
            let shared = shared.clone();
            move || shared.read(stdout)
        });
        Ok((Self { shared }, receiver))
    }

    pub fn act(&self, action: impl FnOnce(&mut P) -> Result<Output>) -> Result<()> {
        let mut protocol = lock(&self.shared.protocol);
        let output = action(&mut protocol)?;
        self.shared.deliver(output)
    }
}

impl<P: Protocol> Drop for Connection<P> {
    fn drop(&mut self) {
        lock(&self.shared.lines).take();
        if let Ok(mut child) = self.shared.child.try_lock() {
            let _ = child.kill();
        }
    }
}

impl<P: Protocol> Shared<P> {
    fn read(&self, stdout: impl Read) {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let Some(message) = Incoming::parse(&line) else {
                continue;
            };
            let mut protocol = lock(&self.protocol);
            let output = protocol.receive(message);
            let _ = self.deliver(output);
        }
        let status = lock(&self.child).wait();
        let detail = exit_detail(&self.name, status.ok(), &lock(&self.stderr_tail));
        let mut protocol = lock(&self.protocol);
        let events = protocol.exited(&detail);
        let _ = self.deliver(Output::events(events));
        lock(&self.lines).take();
        self.events.close();
    }

    fn keep_stderr_tail(&self, stderr: impl Read) {
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            let mut tail = lock(&self.stderr_tail);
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

fn exit_detail(name: &str, status: Option<ExitStatus>, stderr_tail: &str) -> String {
    let how = match status.and_then(|status| status.code()) {
        Some(code) => format!("{name} exited with status {code}"),
        None => format!("{name} stopped unexpectedly"),
    };
    match stderr_tail.trim() {
        "" => format!("{how}."),
        tail => format!("{how}: {tail}"),
    }
}
