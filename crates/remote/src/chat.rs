use std::path::PathBuf;

use anyhow::{Result, bail};
use polar_core::{Applied, ChatState, HarnessRegistry};
use polar_engine::{News, Watched};

pub struct RemoteChat {
    state: ChatState,
    revision: u64,
    problem: Option<String>,
    has_returned: bool,
}

impl RemoteChat {
    pub fn new(
        machine: &str,
        watched: Watched,
        harnesses: HarnessRegistry,
        images: PathBuf,
    ) -> Self {
        let Watched {
            revision,
            mut snapshot,
            news,
        } = watched;
        snapshot.standing.meta.machine = Some(machine.to_owned());
        Self {
            state: ChatState::from_snapshot(snapshot, harnesses, images),
            revision,
            problem: news.problem,
            has_returned: news.has_returned,
        }
    }

    pub fn state(&self) -> &ChatState {
        &self.state
    }

    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    pub fn has_returned(&self) -> bool {
        self.has_returned
    }

    pub fn hear(&mut self, revision: u64, news: News) -> Result<Option<Applied>> {
        if revision <= self.revision {
            return Ok(None);
        }
        if revision != self.revision + 1 {
            bail!("a change to this chat is missing");
        }
        let applied = match news.patch {
            Some(patch) => self.state.patch(patch)?,
            None => Applied::default(),
        };
        self.revision = revision;
        self.problem = news.problem;
        self.has_returned = news.has_returned;
        Ok(Some(applied))
    }
}
