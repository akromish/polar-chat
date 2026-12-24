use std::path::{Path, PathBuf};

use anyhow::Result;
use polar_core::carry::{self, Brought, Delivery, Room};
use polar_core::{Cancel, Carried, GitRoute, Luggage, Outgoing, ThreadId, ThreadMeta};

use crate::link::Link;
use crate::wire::Ask;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bring {
    pub luggage: Luggage,
    pub with_changes: bool,
    pub with_files: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Arrived {
    pub repo: String,
    pub carried: Option<Carried>,
}

impl Arrived {
    pub fn settle(&self, meta: &mut ThreadMeta, base: &Path) {
        meta.repo = Some(self.repo.clone());
        meta.working_dir = base.join(&self.repo);
        meta.wants_folder = false;
        meta.wants_worktree = self.carried.is_some();
        meta.carried = self.carried.clone();
    }
}

pub async fn take_along(
    link: &Link,
    route: &GitRoute,
    base: &Path,
    chat: &ThreadId,
    bring: &Bring,
    cancel: &Cancel,
) -> Result<Arrived> {
    let luggage = &bring.luggage;
    let carried = luggage.carry(chat.clone(), bring.with_changes, cancel)?;
    let ask = Ask::MakeRoom {
        base: base.to_owned(),
        name: luggage.name.clone(),
        identity: luggage.identity.clone(),
        chat: chat.clone(),
    };
    let room: Room = link.ask(ask).get().await?;
    let is_new = room.repo.is_none();
    let files = match bring.with_files && is_new {
        true => luggage.pack_files()?,
        false => Vec::new(),
    };
    luggage.send(&carried, &room, route, cancel)?;
    if let Some(repo) = room.repo {
        return Ok(Arrived {
            repo,
            carried: Some(carried),
        });
    }
    let delivery = Delivery {
        carried,
        name: luggage.name.clone(),
        branch: luggage.branch.clone(),
        origin: luggage.origin.clone(),
        files,
    };
    let ask = Ask::Unpack {
        base: base.to_owned(),
        delivery,
    };
    Ok(Arrived {
        repo: link.ask(ask).get().await?,
        carried: None,
    })
}

pub async fn bring_back(
    link: &Link,
    route: &GitRoute,
    machine: &str,
    chat: &ThreadId,
    base: PathBuf,
) -> Result<(Brought, Outgoing)> {
    let outgoing: Outgoing = link.ask(Ask::Outgoing(chat.clone())).get().await?;
    let brought = carry::bring_back(&base, &outgoing, machine, chat, route, &Cancel::default())?;
    Ok((brought, outgoing))
}
