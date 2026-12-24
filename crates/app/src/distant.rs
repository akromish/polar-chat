use std::path::PathBuf;

use anyhow::{Context as _, Result};
use polar_core::changes::{self, Look};
use polar_core::files::{self, Contents, Entry, Stamp, Tail, Unreadable};
use polar_core::{ThreadId, store};
use polar_remote::{Ask, Link, Ssh};
use polar_terminal::Command;

#[derive(Clone)]
pub struct Distant {
    pub name: String,
    pub link: Link,
    pub ssh: Ssh,
    pub home: PathBuf,
    pub images: PathBuf,
}

impl Distant {
    pub fn images_of(&self, chat: &ThreadId) -> Option<PathBuf> {
        store::image_in(&self.images, chat.as_str())
    }

    pub fn shell(&self, folder: &str) -> Command {
        let mut words = self.ssh.shell(folder).into_iter();
        Command {
            program: words.next().unwrap_or_default(),
            args: words.collect(),
        }
    }
}

#[derive(Clone)]
pub enum Disk {
    Here,
    There(Box<Distant>),
}

pub type Opened = (Option<Stamp>, Result<Contents, Unreadable>);

impl Disk {
    pub fn is_here(&self) -> bool {
        matches!(self, Self::Here)
    }

    pub async fn open(&self, path: PathBuf) -> Result<Opened> {
        Ok(match self {
            Self::Here => (files::stamp(&path), files::read(&path)),
            Self::There(place) => {
                let stamp = place.link.ask(Ask::Stamp(path.clone())).get().await?;
                (stamp, place.link.ask(Ask::Read(path)).get().await?)
            }
        })
    }

    pub async fn list(&self, folder: PathBuf) -> Result<Result<Vec<Entry>, Unreadable>> {
        match self {
            Self::Here => Ok(files::list(&folder)),
            Self::There(place) => place.link.ask(Ask::List(folder)).get().await,
        }
    }

    pub async fn changes(
        &self,
        folder: PathBuf,
        since: Option<String>,
        seen: Option<u64>,
    ) -> Result<Look> {
        match self {
            Self::Here => changes::look(&folder, since.as_deref(), seen),
            Self::There(place) => {
                let ask = Ask::Changes {
                    folder,
                    since,
                    seen,
                };
                place.link.ask(ask).get().await
            }
        }
    }

    pub async fn stamp(&self, path: PathBuf) -> Result<Option<Stamp>> {
        match self {
            Self::Here => Ok(files::stamp(&path)),
            Self::There(place) => place.link.ask(Ask::Stamp(path)).get().await,
        }
    }

    pub async fn tail(&self, path: PathBuf, most_bytes: u64, most_lines: usize) -> Result<Tail> {
        let tail = match self {
            Self::Here => files::tail(&path, most_bytes, most_lines),
            Self::There(place) => {
                let ask = Ask::Tail {
                    path,
                    most_bytes,
                    most_lines,
                };
                place
                    .link
                    .ask::<Result<Tail, Unreadable>>(ask)
                    .get()
                    .await?
            }
        };
        tail.map_err(|problem| anyhow::anyhow!("{problem}"))
            .context("reading the end of a file")
    }
}
