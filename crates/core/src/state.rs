use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::background::BackgroundWork;
use crate::chats::Activity;
use crate::delegation::{Ended, Outline};
use crate::event::{Attachment, Item, ItemKind, PermissionMode, SessionRef, ToolKind, TurnOutcome};
use crate::follow_up::Queued;
use crate::handoff::Handoff;
use crate::harness::{Capabilities, Harness, HarnessId, HarnessRegistry};
use crate::model::RunSettings;
use crate::store::image_in;
use crate::thread::ThreadMeta;
use crate::transcript::Transcript;

pub struct ChatState {
    pub(crate) meta: ThreadMeta,
    pub(crate) harness: Option<Arc<dyn Harness>>,
    pub(crate) harnesses: HarnessRegistry,
    pub(crate) transcript: Transcript,
    pub(crate) background: BackgroundWork,
    pub(crate) next: Option<Next>,
    pub(crate) queue_paused: bool,
    pub(crate) stopping: bool,
    pub(crate) preparing: Option<Preparing>,
    pub(crate) turn_started: Option<Instant>,
    pub(crate) last_outcome: Option<TurnOutcome>,
    pub(crate) images: PathBuf,
}

pub(crate) struct Next {
    pub(crate) harness: Arc<dyn Harness>,
    pub(crate) settings: RunSettings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preparing {
    Making,
    MakingAgain,
    Removing,
}

pub(crate) struct RewindTarget {
    pub(crate) text: String,
    pub(crate) attachments: Vec<Attachment>,
    pub(crate) cut_at: String,
    pub(crate) session: Option<SessionRef>,
    pub(crate) handoff: Option<Handoff>,
}

impl ChatState {
    pub(crate) fn new(
        meta: ThreadMeta,
        transcript: Transcript,
        harness: Option<Arc<dyn Harness>>,
        images: PathBuf,
    ) -> Self {
        Self {
            queue_paused: !meta.queue.is_empty(),
            meta,
            harness,
            harnesses: HarnessRegistry::default(),
            transcript,
            background: BackgroundWork::default(),
            next: None,
            stopping: false,
            preparing: None,
            turn_started: None,
            last_outcome: None,
            images,
        }
    }

    pub fn unread(meta: ThreadMeta, harnesses: HarnessRegistry, images: PathBuf) -> Self {
        let harness = harnesses.get(&meta.harness);
        Self {
            harnesses,
            ..Self::new(meta, Transcript::default(), harness, images)
        }
    }

    pub fn harness_choices(&self) -> impl Iterator<Item = &Arc<dyn Harness>> {
        let stays = self.capabilities().switch_model;
        self.harnesses
            .iter()
            .filter(move |harness| stays || harness.id() != self.meta.harness)
    }

    pub fn meta(&self) -> &ThreadMeta {
        &self.meta
    }

    pub fn transcript(&self) -> &Transcript {
        &self.transcript
    }

    pub fn is_working(&self) -> bool {
        self.transcript.is_turn_active() && self.transcript.requests().is_empty()
    }

    pub fn activity(&self) -> Activity {
        match (self.transcript.requests(), self.transcript.is_turn_active()) {
            ([], false) if !self.background.is_idle() => Activity::Background,
            ([], false) => Activity::Idle,
            ([], true) => Activity::Working,
            _ => Activity::Asking,
        }
    }

    pub fn is_busy(&self) -> bool {
        self.transcript.is_turn_active() || (!self.queue_paused && !self.meta.queue.is_empty())
    }

    pub fn turn_for(&self) -> Duration {
        self.turn_started
            .map_or(Duration::ZERO, |started| started.elapsed())
    }

    pub fn preparing(&self) -> Option<Preparing> {
        self.preparing
    }

    pub fn can_interrupt(&self) -> bool {
        match self.preparing {
            Some(preparing) => preparing != Preparing::Removing,
            None => self.capabilities().interrupt,
        }
    }

    pub fn background(&self) -> &BackgroundWork {
        &self.background
    }

    pub fn image_path(&self, file: &str) -> Option<PathBuf> {
        let path = image_in(&self.images, file)?;
        let is_here = self.meta.machine.is_none() || path.is_file();
        is_here.then_some(path)
    }

    pub fn harness_name(&self) -> String {
        match &self.harness {
            Some(harness) => harness.name().to_owned(),
            None => format!("{} (not available)", self.meta.harness),
        }
    }

    pub fn name_of(&self, id: &HarnessId) -> String {
        match self.harnesses.get(id) {
            Some(harness) => harness.name().to_owned(),
            None if *id == self.meta.harness => self.harness_name(),
            None => id.to_string(),
        }
    }

    pub fn full_access_still_asks(&self) -> Option<&str> {
        self.harness.as_ref()?.full_access_still_asks()
    }

    pub fn tool_kind(&self, tool_name: &str) -> ToolKind {
        self.harness
            .iter()
            .chain(self.harnesses.iter())
            .map(|harness| harness.tool_kind(tool_name))
            .find(|kind| *kind != ToolKind::Other)
            .unwrap_or(ToolKind::Other)
    }

    pub fn capabilities(&self) -> Capabilities {
        self.harness
            .as_ref()
            .map(|harness| harness.capabilities())
            .unwrap_or_default()
    }

    pub fn permission_mode(&self) -> PermissionMode {
        self.meta
            .permission_mode
            .resolve_in(self.capabilities().permission_modes)
    }

    pub fn run_settings(&self) -> RunSettings {
        RunSettings {
            model: self.meta.model.clone(),
            effort: self.meta.effort,
            toggles: self.meta.toggles.clone(),
        }
    }

    pub fn chosen(&self) -> (HarnessId, RunSettings) {
        match &self.next {
            Some(next) => (next.harness.id(), next.settings.clone()),
            None => (self.meta.harness.clone(), self.run_settings()),
        }
    }

    pub fn is_switch_waiting(&self) -> bool {
        self.next.is_some()
    }

    pub fn hands_over(&self) -> bool {
        let is_new = |handoff: &Handoff| !handoff.announced && handoff.from != self.meta.harness;
        self.next.is_some() || self.meta.handoff.as_ref().is_some_and(is_new)
    }

    pub fn queue(&self) -> &[Queued] {
        &self.meta.queue
    }

    pub fn is_queue_paused(&self) -> bool {
        self.queue_paused && !self.meta.queue.is_empty()
    }

    pub fn can_steer(&self) -> bool {
        self.transcript.is_turn_active()
            && self.preparing.is_none()
            && !self.stopping
            && self.next.is_none()
            && self.capabilities().steer
    }

    pub fn ended(&self) -> Ended {
        match &self.last_outcome {
            Some(outcome) => Ended::with(outcome),
            None => Ended::of(self.transcript.last_turn()),
        }
    }

    pub fn outline(&self) -> Outline {
        let outline = Outline::of(self.transcript.last_turn());
        let running_for = self.turn_started.map(|started| started.elapsed());
        Outline {
            ended: self.ended(),
            worked_for: running_for.or(outline.worked_for),
            ..outline
        }
    }

    pub fn can_rewind_to(&self, item_id: &str) -> bool {
        self.rewind_target(item_id).is_some()
    }

    pub(crate) fn rewind_target(&self, item_id: &str) -> Option<RewindTarget> {
        self.harness.as_ref()?;
        let items = self.transcript.items();
        let index = items.iter().position(|item| item.id == item_id)?;
        let ItemKind::UserMessage {
            text,
            attachments,
            sent_from,
            steered,
            origin: None,
        } = &items[index].kind
        else {
            return None;
        };
        let is_switch = |item: &Item| matches!(item.kind, ItemKind::HarnessSwitched { .. });
        let cut = match items[..index].last() {
            Some(before) if is_switch(before) => index - 1,
            _ => index,
        };
        let sent_here = self.ran_before(index) == self.meta.harness;
        let session = sent_from.clone().filter(|session| {
            sent_here && self.capabilities().rewind && session.resume_cursor.is_some()
        });
        let was_switched = !sent_here || items[..index].iter().any(is_switch);
        let (session, handoff) = match session {
            _ if cut == 0 => (None, None),
            Some(session) => (Some(session), None),
            None if was_switched && !steered => {
                let handoff = Handoff {
                    from: self.ran_before(cut),
                    seen: None,
                    announced: false,
                };
                (None, Some(handoff))
            }
            None => return None,
        };
        Some(RewindTarget {
            text: text.clone(),
            attachments: attachments.clone(),
            cut_at: items[cut].id.clone(),
            session,
            handoff,
        })
    }

    fn ran_before(&self, index: usize) -> HarnessId {
        let (before, after) = self.transcript.items().split_at(index);
        let arrived = before.iter().rev().find_map(|item| match &item.kind {
            ItemKind::HarnessSwitched { to, .. } => Some(to),
            _ => None,
        });
        let left = || {
            after.iter().find_map(|item| match &item.kind {
                ItemKind::HarnessSwitched { from, .. } => Some(from),
                _ => None,
            })
        };
        let leaving = || {
            let handoff = self.meta.handoff.as_ref();
            handoff
                .filter(|handoff| !handoff.announced)
                .map(|h| &h.from)
        };
        arrived
            .or_else(left)
            .or_else(leaving)
            .unwrap_or(&self.meta.harness)
            .clone()
    }
}
