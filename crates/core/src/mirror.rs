use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

use crate::background::BackgroundWork;
use crate::event::{Item, Request, TurnOutcome};
use crate::harness::{HarnessId, HarnessRegistry};
use crate::model::RunSettings;
use crate::state::{ChatState, Next, Preparing};
use crate::thread::ThreadMeta;
use crate::transcript::Transcript;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Standing {
    pub meta: ThreadMeta,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    steering: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    open: Vec<String>,
    turn_active: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    requests: Vec<Request>,
    background: BackgroundWork,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    next: Option<(HarnessId, RunSettings)>,
    queue_paused: bool,
    stopping: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preparing: Option<Preparing>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_outcome: Option<TurnOutcome>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Clocks {
    turn_millis: Option<u64>,
    now_millis: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub standing: Standing,
    pub clocks: Clocks,
    pub items: Vec<Item>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemPatch {
    Cut {
        len: usize,
    },
    Put {
        index: usize,
        item: Item,
    },
    Append {
        index: usize,
        from: usize,
        text: String,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Patch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub standing: Option<Standing>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clocks: Option<Clocks>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<ItemPatch>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Applied {
    pub updated: Vec<usize>,
    pub standing_changed: bool,
}

pub struct Publisher {
    standing: Standing,
    started: (Option<Instant>, Option<Instant>),
    len: usize,
    streamed: HashMap<String, usize>,
}

impl Standing {
    fn of(state: &ChatState) -> Self {
        let steering = state.meta.queue.iter().filter(|entry| entry.steering);
        Self {
            steering: steering.map(|entry| entry.id.clone()).collect(),
            meta: state.meta.clone(),
            open: state.transcript.open_ids().to_vec(),
            turn_active: state.transcript.is_turn_active(),
            requests: state.transcript.requests().to_vec(),
            background: state.background.clone(),
            next: state
                .next
                .as_ref()
                .map(|next| (next.harness.id(), next.settings.clone())),
            queue_paused: state.queue_paused,
            stopping: state.stopping,
            preparing: state.preparing,
            last_outcome: state.last_outcome.clone(),
        }
    }
}

impl Clocks {
    fn of(state: &ChatState) -> Self {
        let millis = |started: Option<Instant>| Some(started?.elapsed().as_millis() as u64);
        Self {
            turn_millis: millis(state.turn_started),
            now_millis: millis(state.now_started),
        }
    }
}

impl Snapshot {
    pub fn of(state: &ChatState) -> Self {
        Self {
            standing: Standing::of(state),
            clocks: Clocks::of(state),
            items: state.transcript.items().to_vec(),
        }
    }
}

impl Publisher {
    pub fn new(state: &ChatState) -> Self {
        Self {
            standing: Standing::of(state),
            started: (state.turn_started, state.now_started),
            len: state.transcript.items().len(),
            streamed: HashMap::new(),
        }
    }

    pub fn patch(&mut self, state: &ChatState, updated: &[usize]) -> Option<Patch> {
        let items = state.transcript.items();
        let mut patch = Patch::default();
        if items.len() < self.len {
            patch.items.push(ItemPatch::Cut { len: items.len() });
        }
        let known = self.len.min(items.len());
        let mut touched: Vec<usize> = updated
            .iter()
            .copied()
            .filter(|index| *index < known)
            .collect();
        touched.sort_unstable();
        touched.dedup();
        for index in touched.into_iter().chain(known..items.len()) {
            patch.items.extend(self.item_patch(state, index));
        }
        self.len = items.len();

        let standing = Standing::of(state);
        self.streamed.retain(|id, _| standing.open.contains(id));
        if standing != self.standing {
            patch.standing = Some(standing.clone());
        }
        self.standing = standing;
        let started = (state.turn_started, state.now_started);
        if self.started != started {
            self.started = started;
            patch.clocks = Some(Clocks::of(state));
        }
        (patch != Patch::default()).then_some(patch)
    }

    fn item_patch(&mut self, state: &ChatState, index: usize) -> Option<ItemPatch> {
        let item = &state.transcript.items()[index];
        let is_open = state.transcript.is_open(&item.id);
        let text = item.kind.streaming_text().filter(|_| is_open);
        let Some(text) = text else {
            self.streamed.remove(&item.id);
            return Some(ItemPatch::Put {
                index,
                item: item.clone(),
            });
        };
        let sent = self.streamed.insert(item.id.clone(), text.len());
        match sent.and_then(|from| Some((from, text.get(from..)?))) {
            Some((_, "")) => None,
            Some((from, more)) => Some(ItemPatch::Append {
                index,
                from,
                text: more.to_owned(),
            }),
            None => Some(ItemPatch::Put {
                index,
                item: item.clone(),
            }),
        }
    }
}

impl ChatState {
    pub fn from_snapshot(snapshot: Snapshot, harnesses: HarnessRegistry, images: PathBuf) -> Self {
        let Snapshot {
            standing,
            clocks,
            items,
        } = snapshot;
        let transcript = Transcript::from_items(items);
        let mut state = Self::new(standing.meta.clone(), transcript, None, images);
        state.harnesses = harnesses;
        state.stand(standing);
        state.set_clocks(clocks);
        state
    }

    pub fn patch(&mut self, patch: Patch) -> Result<Applied> {
        let mut applied = Applied::default();
        for change in patch.items {
            let touched = self.transcript.patch(change)?;
            if let Some(index) = touched
                && !applied.updated.contains(&index)
            {
                applied.updated.push(index);
            }
        }
        if let Some(standing) = patch.standing {
            applied.standing_changed = true;
            self.stand(standing);
        }
        if let Some(clocks) = patch.clocks {
            self.set_clocks(clocks);
        }
        Ok(applied)
    }

    fn stand(&mut self, standing: Standing) {
        self.meta = ThreadMeta {
            machine: self.meta.machine.take(),
            ..standing.meta
        };
        for entry in &mut self.meta.queue {
            entry.steering = standing.steering.contains(&entry.id);
        }
        self.harness = self.harnesses.get(&self.meta.harness);
        self.transcript
            .stand(standing.open, standing.turn_active, standing.requests);
        self.background = standing.background;
        self.next = standing.next.and_then(|(harness, settings)| {
            Some(Next {
                harness: self.harnesses.get(&harness)?,
                settings,
            })
        });
        self.queue_paused = standing.queue_paused;
        self.stopping = standing.stopping;
        self.preparing = standing.preparing;
        self.last_outcome = standing.last_outcome;
    }

    fn set_clocks(&mut self, clocks: Clocks) {
        let started =
            |millis: Option<u64>| Instant::now().checked_sub(Duration::from_millis(millis?));
        self.turn_started = started(clocks.turn_millis);
        self.now_started = started(clocks.now_millis);
    }
}

impl Transcript {
    fn patch(&mut self, patch: ItemPatch) -> Result<Option<usize>> {
        let len = self.items().len();
        match patch {
            ItemPatch::Cut { len: cut } if cut <= len => {
                self.items_mut().truncate(cut);
                Ok(None)
            }
            ItemPatch::Put { index, item } if index < len => {
                self.items_mut()[index] = item;
                Ok(Some(index))
            }
            ItemPatch::Put { index, item } if index == len => {
                self.items_mut().push(item);
                Ok(None)
            }
            ItemPatch::Append { index, from, text } if index < len => {
                let streamed = self.items_mut()[index].kind.streaming_text_mut();
                match streamed.filter(|streamed| streamed.len() == from) {
                    Some(streamed) => streamed.push_str(&text),
                    None => bail!("a change to message {index} does not follow the last one"),
                }
                Ok(Some(index))
            }
            _ => bail!("a change does not fit a transcript of {len} items"),
        }
    }
}
