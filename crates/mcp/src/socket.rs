use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::thread;

use anyhow::{Context as _, Result, anyhow};
use async_channel::{Receiver, Sender};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::protocol::ToolOutput;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub chat: String,
    pub token: String,
    pub tool: String,
    pub arguments: Value,
}

pub struct Call {
    pub request: Request,
    reply: Sender<ToolOutput>,
}

impl Call {
    pub fn new(request: Request) -> (Self, Receiver<ToolOutput>) {
        let (reply, answer) = async_channel::bounded(1);
        (Self { request, reply }, answer)
    }

    pub fn answer(self, output: ToolOutput) {
        self.reply.try_send(output).ok();
    }
}

pub struct Server {
    path: PathBuf,
}

impl Server {
    pub fn listen(path: &Path) -> Result<(Self, Receiver<Call>)> {
        if path.exists() {
            fs::remove_file(path).with_context(|| format!("removing {}", path.display()))?;
        }
        let listener =
            UnixListener::bind(path).with_context(|| format!("listening on {}", path.display()))?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        let (sender, calls) = async_channel::unbounded();
        thread::Builder::new()
            .name("tool-server".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    let Ok(stream) = stream else { continue };
                    let sender = sender.clone();
                    thread::spawn(move || serve_connection(stream, sender));
                }
            })?;
        Ok((
            Self {
                path: path.to_owned(),
            },
            calls,
        ))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        fs::remove_file(&self.path).ok();
    }
}

fn serve_connection(stream: UnixStream, calls: Sender<Call>) {
    let Ok(mut writer) = stream.try_clone() else {
        return;
    };
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { return };
        let output = match serde_json::from_str::<Request>(&line) {
            Ok(request) => {
                let (call, answer) = Call::new(request);
                if calls.send_blocking(call).is_err() {
                    return;
                }
                answer
                    .recv_blocking()
                    .unwrap_or_else(|_| ToolOutput::error("Polar Code dropped the request."))
            }
            Err(error) => ToolOutput::error(format!("The request was not understood: {error}")),
        };
        let Ok(text) = serde_json::to_string(&output) else {
            return;
        };
        if writeln!(writer, "{text}")
            .and_then(|()| writer.flush())
            .is_err()
        {
            return;
        }
    }
}

pub fn call(path: &Path, request: &Request) -> Result<ToolOutput> {
    let mut stream = UnixStream::connect(path)
        .with_context(|| format!("connecting to Polar Code at {}", path.display()))?;
    writeln!(stream, "{}", serde_json::to_string(request)?)?;
    stream.flush()?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line)?;
    if line.is_empty() {
        return Err(anyhow!("Polar Code closed the connection"));
    }
    Ok(serde_json::from_str(&line)?)
}
