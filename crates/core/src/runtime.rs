use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use async_channel::Receiver;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;

use crate::background::BackgroundWork;
use crate::chats::Activity;
use crate::delegation::{Ended, Mentioned, Outline, note};
use crate::event::{
    Attachment, HarnessEvent, Image, Item, ItemKind, PermissionMode, Response, SessionRef,
    ToolKind, TurnOutcome,
};
use crate::follow_up::{FollowUp, Queued};
use crate::git::Cancel;
use crate::handoff::{Handoff, History, Parked, is_command, was_read};
use crate::harness::{
    Capabilities, Harness, HarnessId, HarnessRegistry, Session, SessionHandle, SessionOptions,
    ToolServer,
};
use crate::message::{Message, Upload};
use crate::model::RunSettings;
use crate::paths;
use crate::plan::PLAN_FLAG;
use crate::snooze::Snooze;
use crate::store::ThreadStore;
use crate::thread::{DEFAULT_TITLE, ThreadId, ThreadMeta, Unseen, now_millis, title_from};
use crate::transcript::{Change, Transcript};
use crate::worktree::{self, Created, LeftAt, Order, Work, Worktree};

pub struct ThreadRuntime {
    meta: ThreadMeta,
    store: ThreadStore,
    harness: Option<Arc<dyn Harness>>,
    transcript: Transcript,
    session: Option<Box<dyn Session>>,
    generation: u64,
    turn_started: Option<Instant>,
    now_started: Option<Instant>,
    background: BackgroundWork,
    deleted: bool,
    tools: Option<ToolServer>,
    stopping: bool,
    queue_paused: bool,
    awaiting_worktree: Option<AwaitingWorktree>,
    harnesses: HarnessRegistry,
    next: Option<Next>,
    carries_history: bool,
    last_outcome: Option<TurnOutcome>,
}

struct Next {
    harness: Arc<dyn Harness>,
    settings: RunSettings,
}

struct AwaitingWorktree {
    message: Message,
    history: Option<String>,
    first_item: String,
    handoff: Option<Handoff>,
    cancel: Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preparing {
    Making,
    MakingAgain,
    Removing,
}

#[derive(Debug, Default)]
pub struct Prepared {
    pub update: Update,
    pub events: Option<SessionEvents>,
    pub returned: Option<Message>,
    pub problem: Option<String>,
    pub left_over: Option<Worktree>,
}

struct RewindTarget {
    text: String,
    attachments: Vec<Attachment>,
    cut_at: String,
    session: Option<SessionRef>,
    handoff: Option<Handoff>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SentBy {
    User,
    Queue,
    Chat,
}

#[derive(Debug, Default)]
pub struct Update {
    pub change: Change,
    pub meta_changed: bool,
    pub save_error: Option<anyhow::Error>,
    pub problem: Option<String>,
}

#[derive(Debug)]
pub struct Sent {
    pub update: Update,
    pub events: Option<SessionEvents>,
    pub worktree: Option<Order>,
}

#[derive(Debug)]
pub struct Rewound {
    pub update: Update,
    pub message: Message,
}

#[derive(Debug)]
pub struct SessionEvents {
    pub generation: u64,
    pub receiver: Receiver<HarnessEvent>,
}

impl ThreadRuntime {
    pub fn open(
        meta: ThreadMeta,
        store: ThreadStore,
        harness: Option<Arc<dyn Harness>>,
    ) -> Result<Self> {
        let items = store.load_items(&meta.id)?;
        Ok(Self {
            stopping: false,
            queue_paused: !meta.queue.is_empty(),
            meta,
            store,
            harness,
            transcript: Transcript::from_items(items),
            session: None,
            generation: 0,
            turn_started: None,
            now_started: None,
            background: BackgroundWork::default(),
            deleted: false,
            tools: None,
            awaiting_worktree: None,
            harnesses: HarnessRegistry::default(),
            next: None,
            carries_history: false,
            last_outcome: None,
        })
    }

    pub fn offer_tools(&mut self, tools: ToolServer) {
        self.tools = Some(tools);
    }

    pub fn offer_harnesses(&mut self, harnesses: HarnessRegistry) {
        self.harnesses = harnesses;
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
            ([], false) => Activity::Idle,
            ([], true) => Activity::Working,
            _ => Activity::Asking,
        }
    }

    pub fn now_for(&self) -> Duration {
        self.now_started
            .map_or(Duration::ZERO, |started| started.elapsed())
    }

    pub fn preparing(&self) -> Option<Preparing> {
        let awaiting = self.awaiting_worktree.as_ref()?;
        Some(match awaiting.cancel.is_cancelled() {
            true => Preparing::Removing,
            false if self.meta.wants_worktree => Preparing::Making,
            false => Preparing::MakingAgain,
        })
    }

    pub fn can_interrupt(&self) -> bool {
        match self.preparing() {
            Some(preparing) => preparing != Preparing::Removing,
            None => self.capabilities().interrupt,
        }
    }

    pub fn background(&self) -> &BackgroundWork {
        &self.background
    }

    pub fn stop_background(&mut self, id: &str) -> Result<()> {
        match self.session.as_mut() {
            Some(session) => session.stop_background(id),
            None => Ok(()),
        }
    }

    pub fn image_path(&self, file: &str) -> Option<PathBuf> {
        self.store.image_path(&self.meta.id, file)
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

    pub fn retitle(&mut self, provisional: &str, title: &str) -> Result<bool> {
        if self.meta.title != provisional || title == provisional {
            return Ok(false);
        }
        self.meta.title = title.to_owned();
        self.save_meta_if_saved()?;
        Ok(true)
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

    pub fn switch(&mut self, id: &HarnessId, settings: RunSettings) -> Result<Update> {
        if self.deleted {
            bail!("This chat has been deleted.");
        }
        if *id == self.meta.harness {
            let stays = self.next.take().is_some();
            let mut update = match settings == self.run_settings() {
                true => Update::default(),
                false => self.switch_model(settings)?,
            };
            update.meta_changed |= stays;
            return Ok(update);
        }
        let Some(harness) = self.harnesses.get(id) else {
            bail!("The \"{id}\" harness was not found. It may no longer be installed.");
        };
        let next = Next { harness, settings };
        let is_new = self.awaiting_worktree.is_some() && self.meta.wants_worktree;
        if self.transcript.is_turn_active() && !is_new {
            self.next = Some(next);
            return Ok(Update {
                meta_changed: true,
                ..Update::default()
            });
        }
        self.move_to(next)?;
        Ok(self.queue_changed())
    }

    fn move_to(&mut self, next: Next) -> Result<()> {
        if self.background.running().next().is_some() {
            bail!(
                "{} still has work running in the background. Stop it before you switch to {}.",
                self.harness_name(),
                next.harness.name()
            );
        }
        let last = match self.awaiting_worktree {
            Some(_) => None,
            None => self.transcript.items().last().map(|item| item.id.clone()),
        };
        let current = self.meta.harness.clone();
        let unread = self.meta.handoff.take();
        if unread.is_none()
            && self.capabilities().resume
            && let Some(session) = self.meta.session.take()
            && let Some(seen) = last.clone()
        {
            self.meta.parked.push(Parked {
                harness: current.clone(),
                session,
                rewound: self.meta.rewound,
                seen,
            });
        }
        let from = match unread {
            Some(handoff) if !handoff.announced => handoff.from,
            _ => current,
        };

        self.drop_session();
        self.meta.harness = next.harness.id();
        self.harness = Some(next.harness);
        self.meta.model = next.settings.model;
        self.meta.effort = next.settings.effort;
        self.meta.toggles = next.settings.toggles;

        let parked = self.parked_here().cloned();
        self.meta.session = parked.as_ref().map(|parked| parked.session.clone());
        self.meta.rewound = parked.as_ref().is_some_and(|parked| parked.rewound);
        let seen = parked.map(|parked| parked.seen);
        let missed_nothing = seen == last;
        match missed_nothing {
            true => self.forget_parked_here(),
            false => {
                self.meta.handoff = Some(Handoff {
                    from,
                    seen,
                    announced: false,
                })
            }
        }
        Ok(())
    }

    fn parked_here(&self) -> Option<&Parked> {
        let here = |parked: &&Parked| parked.harness == self.meta.harness;
        self.meta.parked.iter().find(here)
    }

    fn forget_parked_here(&mut self) {
        let harness = &self.meta.harness;
        self.meta.parked.retain(|parked| parked.harness != *harness);
    }

    fn history(&self) -> Option<String> {
        let handoff = self.meta.handoff.as_ref()?;
        History {
            items: self.transcript.items(),
            seen: handoff.seen.as_deref(),
            from: &self.name_of(&handoff.from),
            image_path: &|file| self.image_path(file),
            log: self.store.log_path(&self.meta.id),
        }
        .written()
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

    pub fn switch_model(&mut self, settings: RunSettings) -> Result<Update> {
        if !self.capabilities().switch_model {
            bail!("{} cannot change model during a chat.", self.harness_name());
        }
        if settings == self.run_settings() {
            return Ok(Update::default());
        }
        if let Some(session) = self.session.as_mut() {
            session.switch_model(&settings)?;
        }
        self.meta.model = settings.model;
        self.meta.effort = settings.effort;
        self.meta.toggles = settings.toggles;
        Ok(Update {
            meta_changed: true,
            save_error: self.save_meta_if_saved().err(),
            ..Update::default()
        })
    }

    pub fn set_permission_mode(&mut self, mode: PermissionMode) -> Result<Update> {
        if !self.capabilities().permission_modes.contains(&mode) {
            bail!(
                "{} does not have that permission mode.",
                self.harness_name()
            );
        }
        if let Some(session) = self.session.as_mut() {
            session.set_permission_mode(mode)?;
        }
        self.meta.permission_mode = mode;
        Ok(Update {
            meta_changed: true,
            save_error: self.save_meta_if_saved().err(),
            ..Update::default()
        })
    }

    pub fn set_completed(&mut self, completed: bool) -> Update {
        let changed = self.meta.set_completed(completed);
        self.meta_update(changed)
    }

    pub fn set_snoozed(&mut self, snoozed: Option<Snooze>) -> Update {
        let changed = self.meta.set_snoozed(snoozed);
        self.meta_update(changed)
    }

    pub fn mark_seen(&mut self) -> Update {
        let changed = self.meta.mark_seen(now_millis());
        self.meta_update(changed)
    }

    pub fn is_at_rest(&self) -> bool {
        let can_resume = self.capabilities().resume && self.meta.session.is_some();
        !self.is_busy()
            && self.background.running().next().is_none()
            && (self.session.is_none() || can_resume)
    }

    pub fn end_session(&mut self) {
        self.drop_session();
    }

    pub fn set_left_at(&mut self, left_at: LeftAt) -> Update {
        let changed = self.meta.set_left_at(left_at);
        self.meta_update(changed)
    }

    fn meta_update(&self, changed: bool) -> Update {
        if !changed {
            return Update::default();
        }
        Update {
            meta_changed: true,
            save_error: self.save_meta_if_saved().err(),
            ..Update::default()
        }
    }

    pub fn delete(&mut self) -> Result<()> {
        if let Some(awaiting) = self.awaiting_worktree.take() {
            awaiting.cancel.cancel();
        }
        self.drop_session();
        self.deleted = true;
        self.store.delete(&self.meta.id)
    }

    fn save_meta_if_saved(&self) -> Result<()> {
        if self.deleted || self.store.log_len(&self.meta.id) == 0 {
            return Ok(());
        }
        self.store.save_meta(&self.meta)
    }

    pub fn send(&mut self, message: impl Into<Message>) -> Result<Sent> {
        let message = message.into();
        if self.deleted {
            bail!("This chat has been deleted.");
        }
        if self.transcript.is_turn_active() {
            bail!("A turn is already in progress.");
        }
        let attachments = self.keep_uploads(&message.uploads)?;
        self.start_turn(message, attachments.clone(), None, SentBy::User)
            .inspect_err(|_| self.discard(&attachments))
    }

    fn start_turn(
        &mut self,
        message: Message,
        attachments: Vec<Attachment>,
        queued: Option<&str>,
        by: SentBy,
    ) -> Result<Sent> {
        let history = self.history();
        let sent_from = match self.meta.handoff {
            Some(_) => None,
            None => self.meta.session.clone(),
        };
        let title = match self.meta.title == DEFAULT_TITLE {
            true => title_from(&message.headline()),
            false => self.meta.title.clone(),
        };
        let work = self.worktree_work(&title);
        let events = match work {
            Some(_) => None,
            None => self.deliver(&self.with_notes(&message, history.clone()))?,
        };
        self.carries_history = self.meta.handoff.is_some() && !is_command(&message.text);
        let returnable = message.clone();
        let handoff = self.meta.handoff.clone();
        self.meta.queue.retain(|entry| Some(&*entry.id) != queued);
        self.queue_paused = false;
        self.stopping = false;

        let len_before = self.transcript.items().len();
        let switched = self.announce();
        let item =
            self.transcript
                .push_user_message(message.text, attachments, sent_from, message.origin);
        self.turn_started = Some(Instant::now());
        self.now_started = self.turn_started;
        self.meta.title = title;
        let worktree = work.map(|work| {
            let cancel = Cancel::default();
            self.drop_session();
            self.awaiting_worktree = Some(AwaitingWorktree {
                message: returnable,
                history,
                first_item: switched.as_ref().unwrap_or(&item).id.clone(),
                handoff,
                cancel: cancel.clone(),
            });
            Order::new(work, cancel)
        });
        self.meta.set_completed(false);
        if by == SentBy::User {
            self.meta.set_snoozed(None);
        }
        self.meta.unseen = None;
        self.meta.touch();
        self.meta.status_changed();
        let change = Change {
            finished: switched.into_iter().chain([item]).collect(),
            len_before,
            updated: Vec::new(),
        };
        let save_error = self
            .store
            .save_meta(&self.meta)
            .and_then(|()| self.save(&change, false))
            .err();

        Ok(Sent {
            update: Update {
                change,
                meta_changed: true,
                save_error,
                problem: None,
            },
            events,
            worktree,
        })
    }

    fn worktree_work(&self, title: &str) -> Option<Work> {
        let working_dir = self.meta.working_dir.clone();
        if self.meta.wants_worktree {
            return Some(Work::Make {
                folder: working_dir,
                title: title.to_owned(),
                chats: self.store.clone(),
            });
        }
        let (worktree, is_own) = match &self.meta.worktree {
            Some(own) => (own.clone(), true),
            None if working_dir.is_dir() => return None,
            None => (self.host_worktree()?, false),
        };
        (!worktree.is_there()).then_some(Work::BringBack {
            worktree,
            working_dir,
            is_own,
        })
    }

    fn host_worktree(&self) -> Option<Worktree> {
        let chats = self.store.list().ok()?;
        let around = chats
            .iter()
            .filter_map(|chat| chat.worktree.as_ref())
            .find(|worktree| self.meta.working_dir.starts_with(&worktree.path))?;
        worktree::holder(&around.path, &chats)?.worktree.clone()
    }

    fn announce(&mut self) -> Option<Item> {
        let handoff = self.meta.handoff.as_mut()?;
        let is_new = !handoff.announced && handoff.from != self.meta.harness;
        handoff.announced = true;
        is_new.then(|| {
            self.transcript
                .push_switch(handoff.from.clone(), self.meta.harness.clone())
        })
    }

    pub fn worktree_made(&mut self, made: Result<Created>) -> Prepared {
        let Some(awaiting) = self.awaiting_worktree.take() else {
            return Prepared {
                left_over: made.ok().and_then(Created::left_over),
                ..Prepared::default()
            };
        };
        if awaiting.cancel.is_cancelled() {
            let is_new = self.meta.wants_worktree;
            return Prepared {
                left_over: made.ok().filter(|_| is_new).and_then(Created::left_over),
                ..self.take_back(awaiting, None)
            };
        }
        let created = match made {
            Ok(created) => created,
            Err(error) => return self.take_back(awaiting, Some(format!("{error:#}"))),
        };
        if created.goes_with_chat {
            self.meta.work_in(created.worktree, created.working_dir);
        }
        let noted = self.with_notes(&awaiting.message, awaiting.history.clone());
        match self.deliver(&noted) {
            Ok(events) => {
                self.turn_started = Some(Instant::now());
                self.now_started = self.turn_started;
                Prepared {
                    update: self.queue_changed(),
                    events,
                    problem: (!created.problems.is_empty()).then(|| created.problems.join(" ")),
                    ..Prepared::default()
                }
            }
            Err(error) => self.take_back(awaiting, Some(format!("{error:#}"))),
        }
    }

    fn take_back(&mut self, awaiting: AwaitingWorktree, problem: Option<String>) -> Prepared {
        let len_before = self.transcript.items().len();
        self.transcript.withdraw(&awaiting.first_item);
        self.meta.handoff = awaiting.handoff;
        self.turn_started = None;
        self.stopping = false;
        self.queue_paused = true;
        self.last_outcome = Some(match &problem {
            Some(message) => TurnOutcome::Failed {
                message: message.clone(),
            },
            None => TurnOutcome::Interrupted,
        });
        self.meta.unseen = problem.as_ref().map(|_| Unseen::Failure);
        if problem.is_some() {
            self.meta.set_snoozed(None);
        }
        self.meta.status_changed();
        let switched = self.next.take().map_or(Ok(()), |next| self.move_to(next));
        let problem = problem.or(switched.err().map(|error| format!("{error:#}")));
        let save_error = self
            .store
            .append_rewind(&self.meta.id, &awaiting.first_item)
            .and_then(|()| self.store.save_meta(&self.meta))
            .err();
        Prepared {
            update: Update {
                change: Change {
                    len_before,
                    ..Change::default()
                },
                meta_changed: true,
                save_error,
                problem: None,
            },
            returned: Some(awaiting.message),
            problem,
            ..Prepared::default()
        }
    }

    pub fn queue(&self) -> &[Queued] {
        &self.meta.queue
    }

    pub fn is_queue_paused(&self) -> bool {
        self.queue_paused && !self.meta.queue.is_empty()
    }

    pub fn can_steer(&self) -> bool {
        self.transcript.is_turn_active()
            && self.awaiting_worktree.is_none()
            && !self.stopping
            && self.next.is_none()
            && self.capabilities().steer
    }

    pub fn follow_up(&mut self, message: impl Into<Message>, how: FollowUp) -> Result<Update> {
        let message = message.into();
        if self.deleted {
            bail!("This chat has been deleted.");
        }
        if !self.transcript.is_turn_active() {
            bail!("No turn is running.");
        }
        let attachments = self.keep_uploads(&message.uploads)?;
        self.line_up(message, attachments, how);
        self.queue_paused = false;
        self.meta.set_snoozed(None);
        self.meta.touch();
        Ok(self.queue_changed())
    }

    fn line_up(&mut self, message: Message, attachments: Vec<Attachment>, how: FollowUp) {
        let steers = how == FollowUp::Steer && self.can_steer();
        let noted = steers.then(|| self.with_notes(&message, None));
        let mut queued = Queued::new(message, attachments);
        queued.steering = noted.is_some_and(|message| {
            self.session
                .as_mut()
                .is_some_and(|session| session.steer(&queued.id, &message).is_ok())
        });
        self.meta.queue.push(queued);
    }

    pub fn receive(&mut self, message: Message) -> Result<Sent> {
        if self.deleted {
            bail!("This chat has been deleted.");
        }
        let attachments = self.keep_uploads(&message.uploads)?;
        if !self.transcript.is_turn_active() && !self.is_queue_paused() {
            return self
                .start_turn(message, attachments.clone(), None, SentBy::Chat)
                .inspect_err(|_| self.discard(&attachments));
        }
        self.line_up(message, attachments, FollowUp::Steer);
        Ok(Sent {
            update: self.queue_changed(),
            events: None,
            worktree: None,
        })
    }

    fn with_notes(&self, message: &Message, history: Option<String>) -> Message {
        let mentioned: Vec<Mentioned> = message
            .chats()
            .map(|chat| Mentioned {
                chat: chat.clone(),
                meta: self.store.load_meta(&chat.id),
                log: self.store.log_path(&chat.id),
            })
            .collect();
        let has_tools = self.tools.is_some() && self.capabilities().app_tools;
        let note = note(&self.meta, message.origin.as_ref(), &mentioned, has_tools);
        let notes: Vec<String> = history.into_iter().chain(note).collect();
        Message {
            history: (!notes.is_empty()).then(|| notes.join("\n\n")),
            ..message.clone()
        }
    }

    pub fn set_reports_to(&mut self, receiver: &ThreadId) -> Update {
        let changed = self.meta.set_reports_to(receiver);
        self.meta_update(changed)
    }

    pub fn forget_report_to(&mut self, receiver: &ThreadId) -> Update {
        let changed = self.meta.forget_report_to(receiver);
        self.meta_update(changed)
    }

    pub fn reported_to(&mut self, receiver: &ThreadId) -> Update {
        let changed = self.meta.reported_to(receiver);
        self.meta_update(changed)
    }

    pub fn rename(&mut self, title: &str) -> Update {
        let changed = self.meta.rename(title);
        self.meta_update(changed)
    }

    pub fn is_busy(&self) -> bool {
        self.transcript.is_turn_active() || (!self.queue_paused && !self.meta.queue.is_empty())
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

    pub fn send_queued(&mut self, id: &str) -> Result<Sent> {
        if self.deleted {
            bail!("This chat has been deleted.");
        }
        let index = self.settled_entry(id)?;
        if !self.transcript.is_turn_active() {
            return self.start_queued(index, SentBy::User);
        }
        if self.stopping || self.next.is_some() {
            let entry = self.meta.queue.remove(index);
            self.meta.queue.insert(0, entry);
            self.queue_paused = false;
        } else {
            let message = self.with_notes(&self.queued_message(index)?, None);
            match self.session.as_mut() {
                Some(session) => session.steer(id, &message)?,
                None => bail!("This chat has no running session."),
            }
            self.meta.queue[index].steering = true;
        }
        self.meta.set_snoozed(None);
        Ok(Sent {
            update: self.queue_changed(),
            events: None,
            worktree: None,
        })
    }

    pub fn send_next(&mut self) -> Option<Result<Sent>> {
        let waits = self.deleted || self.queue_paused || self.transcript.is_turn_active();
        if waits || self.meta.queue.is_empty() {
            return None;
        }
        let sent = self.start_queued(0, SentBy::Queue);
        self.queue_paused = sent.is_err();
        Some(sent)
    }

    pub fn edit_queued(&mut self, id: &str) -> Result<(Update, Message)> {
        let index = self.settled_entry(id)?;
        let message = self.queued_message(index)?;
        Ok((self.drop_queued(index), message))
    }

    pub fn remove_queued(&mut self, id: &str) -> Result<Update> {
        let index = self.settled_entry(id)?;
        Ok(self.drop_queued(index))
    }

    fn settled_entry(&self, id: &str) -> Result<usize> {
        let index = self.meta.queue.iter().position(|entry| entry.id == id);
        let Some(index) = index else {
            bail!("That message is no longer waiting.");
        };
        if self.meta.queue[index].steering {
            bail!("{} already has that message.", self.harness_name());
        }
        Ok(index)
    }

    fn start_queued(&mut self, index: usize, by: SentBy) -> Result<Sent> {
        let message = self.queued_message(index)?;
        let Queued {
            id, attachments, ..
        } = self.meta.queue[index].clone();
        self.start_turn(message, attachments, Some(&id), by)
    }

    fn queued_message(&self, index: usize) -> Result<Message> {
        let entry = &self.meta.queue[index];
        let uploads = match entry.uploads_in_memory() {
            Some(uploads) => uploads.to_vec(),
            None => self.read_back(&entry.attachments)?,
        };
        Ok(Message {
            text: entry.text.clone(),
            uploads,
            history: None,
            origin: entry.origin.clone(),
        })
    }

    fn drop_queued(&mut self, index: usize) -> Update {
        let entry = self.meta.queue.remove(index);
        self.discard(&entry.attachments);
        self.queue_changed()
    }

    fn queue_changed(&self) -> Update {
        Update {
            meta_changed: true,
            save_error: self.save_meta_if_saved().err(),
            ..Update::default()
        }
    }

    pub fn can_rewind_to(&self, item_id: &str) -> bool {
        self.rewind_target(item_id).is_some()
    }

    fn rewind_target(&self, item_id: &str) -> Option<RewindTarget> {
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

    pub fn rewind_to(&mut self, item_id: &str) -> Result<Rewound> {
        if self.deleted {
            bail!("This chat has been deleted.");
        }
        if self.transcript.is_turn_active() {
            bail!("Stop the current turn before editing an earlier message.");
        }
        let Some(target) = self.rewind_target(item_id) else {
            bail!("This chat cannot go back to that message.");
        };
        let uploads = self.read_back(&target.attachments)?;

        self.store.append_rewind(&self.meta.id, &target.cut_at)?;
        let len_before = self.transcript.items().len();
        self.transcript.cut_before(&target.cut_at);
        self.drop_session();
        let items = self.transcript.items();
        self.meta
            .parked
            .retain(|parked| items.iter().any(|item| item.id == parked.seen));
        self.forget_parked_here();
        self.meta.handoff = target.handoff;
        self.meta.rewound = target.session.is_some();
        self.meta.session = target.session;
        self.meta.unseen = None;
        self.last_outcome = Some(TurnOutcome::Interrupted);
        Ok(Rewound {
            update: Update {
                change: Change {
                    len_before,
                    ..Change::default()
                },
                meta_changed: true,
                save_error: self.store.save_meta(&self.meta).err(),
                problem: None,
            },
            message: Message {
                text: target.text,
                uploads,
                history: None,
                origin: None,
            },
        })
    }

    fn read_back(&self, attachments: &[Attachment]) -> Result<Vec<Upload>> {
        attachments
            .iter()
            .map(|attachment| {
                Upload::from_attachment(attachment, |file| self.image_path(file))
                    .with_context(|| format!("could not read {} again", attachment.name()))
            })
            .collect()
    }

    fn keep_uploads(&self, uploads: &[Upload]) -> Result<Vec<Attachment>> {
        let mut kept = Vec::with_capacity(uploads.len());
        for upload in uploads {
            match self.keep_upload(upload) {
                Ok(attachment) => kept.push(attachment),
                Err(error) => {
                    self.discard(&kept);
                    return Err(error);
                }
            }
        }
        Ok(kept)
    }

    fn keep_upload(&self, upload: &Upload) -> Result<Attachment> {
        match upload {
            Upload::Image(image) => Ok(Attachment::Image {
                name: image.name.clone(),
                media_type: image.media_type.to_owned(),
                file: self
                    .store
                    .save_image(&self.meta.id, image.media_type, &image.bytes)?,
            }),
            Upload::File { path } if path.exists() => Ok(Attachment::File { path: path.clone() }),
            Upload::File { path } => bail!(
                "{} is no longer there. Remove it from the message, or attach it again.",
                path.display()
            ),
            Upload::Chat(chat) => Ok(Attachment::Chat(chat.clone())),
        }
    }

    fn discard(&self, attachments: &[Attachment]) {
        let images = attachments
            .iter()
            .filter_map(|attachment| match attachment {
                Attachment::Image { file, .. } => Some(file.as_str()),
                Attachment::File { .. } | Attachment::Chat(_) => None,
            });
        self.store.discard_images(&self.meta.id, images);
    }

    fn deliver(&mut self, message: &Message) -> Result<Option<SessionEvents>> {
        let events = match self.session {
            Some(_) => None,
            None => Some(self.start_session()?),
        };
        let Some(session) = self.session.as_mut() else {
            bail!("The session did not start.");
        };
        if let Err(error) = session.send(message) {
            self.drop_session();
            return Err(error);
        }
        Ok(events)
    }

    fn drop_session(&mut self) {
        self.session = None;
        self.background.end_all(now_millis());
    }

    fn start_session(&mut self) -> Result<SessionEvents> {
        let Some(harness) = self.harness.clone() else {
            bail!(
                "This chat uses the \"{}\" harness, which was not found. It may no longer be installed.",
                self.meta.harness
            );
        };
        if let Some(worktree) = &mut self.meta.worktree {
            if !self.meta.working_dir.is_dir() {
                bail!(
                    "This chat works in {}, but its worktree does not have that folder any more.",
                    paths::abbreviate_home(&self.meta.working_dir)
                );
            }
            worktree.left_at = None;
        }
        if let Some(repo) = &self.meta.repo
            && !self.meta.working_dir.is_dir()
        {
            bail!(
                "This chat works in \"{repo}\", but there is no folder at {}. It may have been moved or deleted.",
                paths::abbreviate_home(&self.meta.working_dir)
            );
        }
        fs::create_dir_all(&self.meta.working_dir)
            .with_context(|| format!("creating {}", self.meta.working_dir.display()))?;

        let capabilities = harness.capabilities();
        let resume = match capabilities.resume {
            true => self.meta.session.clone(),
            false => None,
        };
        let mut tools = match capabilities.app_tools {
            true => self.tools.clone(),
            false => None,
        };
        if let Some(tools) = tools.as_mut().filter(|_| capabilities.plan) {
            tools.args.push(PLAN_FLAG.into());
        }
        let SessionHandle { session, events } = harness.start(SessionOptions {
            working_dir: self.meta.working_dir.clone(),
            model: self.meta.model.clone(),
            effort: self.meta.effort,
            toggles: self.meta.toggles.clone(),
            rewind: self.meta.rewound && resume.is_some(),
            resume,
            permission_mode: self.permission_mode(),
            tools,
        })?;
        self.session = Some(session);
        self.generation += 1;
        Ok(SessionEvents {
            generation: self.generation,
            receiver: events,
        })
    }

    pub fn handle_event(&mut self, generation: u64, event: HarnessEvent) -> Update {
        if generation != self.generation || self.session.is_none() {
            return Update::default();
        }
        self.apply(event)
    }

    pub fn session_closed(&mut self, generation: u64) -> Update {
        if generation != self.generation || self.session.is_none() {
            return Update::default();
        }
        self.drop_session();
        if !self.transcript.is_turn_active() {
            return Update::default();
        }
        self.apply(HarnessEvent::TurnEnded {
            outcome: TurnOutcome::Failed {
                message: "The harness stopped before finishing the turn.".into(),
            },
        })
    }

    fn apply(&mut self, mut event: HarnessEvent) -> Update {
        let image_error = self.keep_images(&mut event).err();
        let mut meta_changed = false;
        let mut taken = None;
        if let HarnessEvent::TurnEnded { outcome } = &event
            && std::mem::take(&mut self.carries_history)
            && was_read(self.transcript.last_turn(), outcome)
        {
            self.meta.handoff = None;
            self.forget_parked_here();
        }
        match &event {
            HarnessEvent::SessionUpdated { session } => {
                if self.meta.session.as_ref() != Some(session) || self.meta.rewound {
                    self.meta.session = Some(session.clone());
                    self.meta.rewound = false;
                    meta_changed = true;
                }
            }
            HarnessEvent::PermissionModeChanged { mode } => {
                if self.meta.permission_mode != *mode {
                    self.meta.permission_mode = *mode;
                    meta_changed = true;
                }
            }
            HarnessEvent::RequestOpened { .. } => meta_changed |= self.meta.set_snoozed(None),
            HarnessEvent::TurnEnded { outcome } => {
                if matches!(outcome, TurnOutcome::Failed { .. }) {
                    self.meta.set_snoozed(None);
                }
                self.meta.unseen = Unseen::after(outcome);
                self.last_outcome = Some(outcome.clone());
                self.meta.touch();
                self.stopping = false;
                self.queue_paused |= matches!(outcome, TurnOutcome::Failed { .. });
                for entry in &mut self.meta.queue {
                    entry.steering = false;
                }
                meta_changed = true;
            }
            HarnessEvent::TurnStarted => {
                self.turn_started.get_or_insert_with(Instant::now);
            }
            HarnessEvent::BackgroundChanged { tasks } => {
                self.background.list(tasks, now_millis());
            }
            HarnessEvent::BackgroundEnded { id, outcome } => {
                self.background.end(id, *outcome, now_millis());
            }
            HarnessEvent::SteerTaken { id } => {
                let index = self.meta.queue.iter().position(|entry| entry.id == *id);
                taken = index.map(|index| self.meta.queue.remove(index));
                meta_changed |= taken.is_some();
            }
            _ => {}
        }

        let turn_ended = matches!(event, HarnessEvent::TurnEnded { .. });
        let was_working = self.is_working();
        let len_before = self.transcript.items().len();
        let moves_on = matches!(
            &event,
            HarnessEvent::TurnStarted
                | HarnessEvent::RequestResolved { .. }
                | HarnessEvent::ItemCompleted {
                    item: Item {
                        kind: ItemKind::AssistantMessage { .. },
                        ..
                    },
                }
        );
        let mut change = self.transcript.apply(event);
        if moves_on || self.transcript.items().len() != len_before {
            self.now_started = Some(Instant::now());
        }
        if let Some(entry) = taken {
            let item =
                self.transcript
                    .push_steered_message(entry.text, entry.attachments, entry.origin);
            change.finished.push(item);
        }
        if turn_ended || was_working != self.is_working() {
            self.meta.status_changed();
            meta_changed = true;
        }
        if turn_ended && let Some(started) = self.turn_started.take() {
            let millis = started.elapsed().as_millis() as u64;
            change.finished.push(self.transcript.push_turn_time(millis));
        }
        let mut problem = None;
        if turn_ended
            && let Some(next) = self.next.take()
            && let Err(error) = self.move_to(next)
        {
            self.queue_paused = true;
            problem = Some(format!("{error:#}"));
        }
        let save_error = self.save(&change, meta_changed).err().or(image_error);
        Update {
            change,
            meta_changed,
            save_error,
            problem,
        }
    }

    fn keep_images(&self, event: &mut HarnessEvent) -> Result<()> {
        let (HarnessEvent::ItemStarted { item } | HarnessEvent::ItemCompleted { item }) = event
        else {
            return Ok(());
        };
        let ItemKind::ToolCall { images, .. } = &mut item.kind else {
            return Ok(());
        };
        let mut first_error = None;
        for image in images {
            let Image::Inline { media_type, data } = image else {
                continue;
            };
            let saved = BASE64
                .decode(data.as_bytes())
                .context("an image from the harness was not valid base64")
                .and_then(|bytes| self.store.save_image(&self.meta.id, media_type, &bytes));
            match saved {
                Ok(file) => {
                    *image = Image::Saved {
                        media_type: std::mem::take(media_type),
                        file,
                    }
                }
                Err(error) => first_error = first_error.or(Some(error)),
            }
        }
        first_error.map_or(Ok(()), Err)
    }

    fn save(&self, change: &Change, meta_changed: bool) -> Result<()> {
        if self.deleted {
            return Ok(());
        }
        for item in &change.finished {
            self.store.append_item(&self.meta.id, item)?;
        }
        if meta_changed {
            self.store.save_meta(&self.meta)?;
        }
        Ok(())
    }

    pub fn interrupt(&mut self) -> Result<()> {
        if let Some(awaiting) = &self.awaiting_worktree {
            awaiting.cancel.cancel();
            self.stopping = true;
            self.queue_paused = true;
            return Ok(());
        }
        if !self.capabilities().interrupt {
            bail!("{} cannot stop a turn.", self.harness_name());
        }
        if let Some(session) = self.session.as_mut() {
            session.interrupt()?;
        }
        if self.transcript.is_turn_active() {
            self.stopping = true;
            self.queue_paused = true;
        }
        Ok(())
    }

    pub fn respond(&mut self, request_id: &str, response: Response) -> Result<Update> {
        let Some(session) = self.session.as_mut() else {
            bail!("This chat has no running session to answer.");
        };
        session.respond(request_id, response)?;
        Ok(self.set_snoozed(None))
    }
}
