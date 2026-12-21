use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::message::{Incoming, error_text, failure, notification, request};

pub struct Caller {
    name: String,
    child: Child,
    stdin: ChildStdin,
    messages: mpsc::Receiver<Incoming>,
    calls: u64,
}

impl Caller {
    pub fn start(name: &str, mut command: Command) -> Result<Self> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("starting {name}"))?;
        let stdin = child.stdin.take().context("the process has no stdin")?;
        let stdout = child.stdout.take().context("the process has no stdout")?;
        let (sender, messages) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some(message) = Incoming::parse(&line)
                    && sender.send(message).is_err()
                {
                    return;
                }
            }
        });
        Ok(Self {
            name: name.to_owned(),
            child,
            stdin,
            messages,
            calls: 0,
        })
    }

    pub fn call(&mut self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        self.calls += 1;
        let call = Value::from(self.calls);
        self.write(request(call.clone(), method, params))?;
        let deadline = Instant::now() + timeout;
        loop {
            if let Incoming::Answer { id, result } = self.next(deadline)?
                && id == call
            {
                return match result {
                    Ok(result) => Ok(result),
                    Err(error) => bail!("{} refused {method}: {}", self.name, error_text(&error)),
                };
            }
        }
    }

    pub fn notify(&mut self, method: &str, params: Value) -> Result<()> {
        self.write(notification(method, params))
    }

    pub fn next(&mut self, deadline: Instant) -> Result<Incoming> {
        let left = deadline.saturating_duration_since(Instant::now());
        match self.messages.recv_timeout(left) {
            Ok(Incoming::Request { id, method, params }) => {
                self.write(failure(id.clone(), "This client only asks questions."))?;
                Ok(Incoming::Request { id, method, params })
            }
            Ok(message) => Ok(message),
            Err(RecvTimeoutError::Timeout) => bail!("{} did not answer in time.", self.name),
            Err(RecvTimeoutError::Disconnected) => {
                bail!("{} stopped before answering.", self.name)
            }
        }
    }

    fn write(&mut self, message: Value) -> Result<()> {
        writeln!(self.stdin, "{message}")
            .and_then(|()| self.stdin.flush())
            .with_context(|| format!("writing to {}", self.name))
    }
}

impl Drop for Caller {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
