use std::cmp::Reverse;
use std::ops::Deref;

use polar_core::{ThreadId, ThreadMeta};

#[derive(Default)]
pub(super) struct Roster {
    all: Vec<ThreadMeta>,
    here: Vec<ThreadMeta>,
}

impl Deref for Roster {
    type Target = Vec<ThreadMeta>;

    fn deref(&self) -> &Vec<ThreadMeta> {
        &self.all
    }
}

impl Roster {
    pub(super) fn new(here: Vec<ThreadMeta>) -> Self {
        Self {
            all: here.clone(),
            here,
        }
    }

    pub(super) fn here(&self) -> &[ThreadMeta] {
        &self.here
    }

    pub(super) fn get(&self, id: &ThreadId) -> Option<&ThreadMeta> {
        self.all.iter().find(|meta| meta.id == *id)
    }

    fn lists(&mut self, meta: &ThreadMeta) -> impl Iterator<Item = &mut Vec<ThreadMeta>> {
        let here = meta.machine.is_none().then_some(&mut self.here);
        std::iter::once(&mut self.all).chain(here)
    }

    pub(super) fn add(&mut self, meta: ThreadMeta) {
        for list in self.lists(&meta) {
            list.insert(0, meta.clone());
        }
    }

    pub(super) fn replace(&mut self, meta: ThreadMeta) {
        for list in self.lists(&meta) {
            if let Some(known) = list.iter_mut().find(|known| known.id == meta.id) {
                *known = meta.clone();
            }
        }
    }

    pub(super) fn update(&mut self, meta: ThreadMeta) {
        self.replace(meta);
        for list in [&mut self.all, &mut self.here] {
            list.sort_by_key(|meta| Reverse(meta.updated_at));
        }
    }

    pub(super) fn remove(&mut self, id: &ThreadId) {
        for list in [&mut self.all, &mut self.here] {
            list.retain(|meta| meta.id != *id);
        }
    }

    pub(super) fn set_machine(&mut self, machine: &str, chats: Vec<ThreadMeta>) {
        self.all
            .retain(|meta| meta.machine.as_deref() != Some(machine));
        self.all.extend(chats);
        self.all.sort_by_key(|meta| Reverse(meta.updated_at));
    }
}
