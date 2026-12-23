use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::PathBuf;

use anyhow::{Context as _, Result};
use async_channel::Receiver;
use polar_core::{APP_TOOL_SERVER, ThreadId, ToolServer};
use polar_mcp::{BridgeArgs, Call, Server, command_args};

pub struct AppTools {
    server: Server,
    command: PathBuf,
    tokens: HashMap<ThreadId, String>,
}

fn new_token() -> Result<String> {
    let mut bytes = [0u8; 16];
    File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(&mut bytes))
        .context("reading random bytes for a tool token")?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

impl AppTools {
    pub fn start() -> Result<(Self, Receiver<Call>)> {
        let path = std::env::temp_dir().join(format!("polar-code-{}.sock", std::process::id()));
        let command = std::env::current_exe().context("finding this app's own program")?;
        Self::start_at(path, command)
    }

    pub fn start_at(path: PathBuf, command: PathBuf) -> Result<(Self, Receiver<Call>)> {
        let (server, calls) = Server::listen(&path)?;
        Ok((
            Self {
                server,
                command,
                tokens: HashMap::new(),
            },
            calls,
        ))
    }

    pub fn for_chat(&mut self, chat: &ThreadId) -> Result<ToolServer> {
        let token = match self.tokens.get(chat) {
            Some(token) => token.clone(),
            None => {
                let token = new_token()?;
                self.tokens.insert(chat.clone(), token.clone());
                token
            }
        };
        Ok(ToolServer {
            name: APP_TOOL_SERVER.into(),
            command: self.command.clone(),
            args: command_args(&BridgeArgs {
                socket: self.server.path().to_owned(),
                chat: chat.to_string(),
                token,
                shows_plan: false,
            }),
        })
    }

    pub fn admits(&self, chat: &ThreadId, token: &str) -> bool {
        self.tokens
            .get(chat)
            .is_some_and(|expected| !token.is_empty() && expected == token)
    }

    pub fn forget(&mut self, chat: &ThreadId) {
        self.tokens.remove(chat);
    }
}
