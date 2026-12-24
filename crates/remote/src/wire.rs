use std::io::{self, BufRead, Write};
use std::path::PathBuf;

use anyhow::{Context as _, Result, bail};
use polar_core::delegation::Outline;
use polar_core::{
    Excerpt, HarnessId, Message, Model, ThreadId, ThreadMeta, TitleChoice, Version, message,
};
use polar_engine::{Acted, Action, Glance, News, Watched};
use polar_mcp::ToolOutput;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::harnesses::HarnessInfo;

pub const PROTOCOL: u32 = 4;

pub const BUILD: &str = env!("POLAR_HOST_BUILD");

pub const MARKER: &str = "polar-code-host ready";

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Naming {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness: Option<HarnessId>,
    #[serde(default)]
    pub model: TitleChoice,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Greeting {
    pub protocol: u32,
    pub client: String,
    pub folder: PathBuf,
    pub naming: Naming,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToHost {
    Hello(Greeting),
    Status,
    Retire { only_if_idle: bool },
    Ask { id: u64, settled: u64, ask: Ask },
    Watch(ThreadId),
    Unwatch(ThreadId),
    PanelAnswer { call: u64, output: ToolOutput },
    Ping,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ask {
    Start {
        meta: Box<ThreadMeta>,
        message: Message,
    },
    Act {
        chat: ThreadId,
        action: Action,
    },
    Stop(ThreadId),
    Delete {
        chat: ThreadId,
        with_worktree: bool,
    },
    TakeReturned(ThreadId),
    Keep {
        chat: ThreadId,
        files: Vec<KeptFile>,
    },
    NameWith(Naming),
    Fate(ThreadId),
    Folders(PathBuf),
    Source(PathBuf),
    Outline(ThreadId),
    Usage(HarnessId),
    Installed(HarnessId),
    Update {
        harness: HarnessId,
        wanted: Version,
    },
    Models(HarnessId),
    Search(String),
    Image {
        chat: ThreadId,
        file: String,
    },
    Read(PathBuf),
    List(PathBuf),
    Changes {
        folder: PathBuf,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        since: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seen: Option<u64>,
    },
    Stamp(PathBuf),
    Tail {
        path: PathBuf,
        most_bytes: u64,
        most_lines: usize,
    },
    Locate {
        links: Vec<String>,
        folders: Vec<PathBuf>,
    },
    Load,
}

impl Ask {
    pub fn changes_something(&self) -> bool {
        matches!(
            self,
            Self::Start { .. }
                | Self::Act { .. }
                | Self::Stop(_)
                | Self::Delete { .. }
                | Self::TakeReturned(_)
                | Self::Keep { .. }
                | Self::Update { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeptFile {
    pub path: PathBuf,
    #[serde(with = "as_base64")]
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bytes(#[serde(with = "as_base64")] pub Vec<u8>);

mod as_base64 {
    use serde::de::Error as _;
    use serde::{Deserialize, Deserializer, Serializer};

    use super::message;

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&message::encoded(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let data = String::deserialize(deserializer)?;
        message::decoded(&data).map_err(D::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Listed {
    pub meta: Box<ThreadMeta>,
    pub glance: Glance,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Welcome {
    pub protocol: u32,
    pub build: String,
    pub run: String,
    pub home: PathBuf,
    pub folder: PathBuf,
    pub harnesses: Vec<HarnessInfo>,
    pub models: Vec<(HarnessId, Vec<Model>)>,
    pub chats: Vec<Listed>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostStatus {
    pub protocol: u32,
    pub build: String,
    pub is_idle: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToApp {
    Welcome(Box<Welcome>),
    Refused(String),
    Status(HostStatus),
    Retiring(bool),
    Reply {
        id: u64,
        result: Result<Value, String>,
    },
    Watched {
        chat: ThreadId,
        watched: Box<Watched>,
    },
    NotWatched {
        chat: ThreadId,
        problem: String,
    },
    Chat {
        chat: ThreadId,
        revision: u64,
        news: Box<News>,
    },
    Listed(Listed),
    Gone(ThreadId),
    Models {
        harness: HarnessId,
        models: Vec<Model>,
    },
    Problem(String),
    Panel {
        call: u64,
        chat: ThreadId,
        tool: String,
        arguments: Value,
    },
    Pong,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActReply {
    pub acted: Acted,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

pub type FoundMessages = Vec<(ThreadId, Excerpt)>;

pub type FoundOutline = Option<Outline>;

pub fn write_frame(writer: &mut impl Write, frame: &impl Serialize) -> io::Result<()> {
    let mut line = serde_json::to_vec(frame)?;
    line.push(b'\n');
    writer.write_all(&line)?;
    writer.flush()
}

pub fn read_frame<T: DeserializeOwned>(reader: &mut impl BufRead) -> Result<Option<T>> {
    let mut line = Vec::new();
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            return Ok(None);
        }
        if line.last() != Some(&b'\n') {
            bail!("the connection ended in the middle of a message");
        }
        if !line.trim_ascii().is_empty() {
            return serde_json::from_slice(&line)
                .map(Some)
                .context("a message was not understood");
        }
    }
}
