use std::fs;
use std::ops::Deref;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use async_channel::Receiver;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;

use crate::chats::Activity;
use crate::chats::ChatRef;
use crate::delegation::{Mentioned, note};
use crate::event::{
    Attachment, HarnessEvent, Image, Item, ItemKind, PermissionMode, Response, TurnOutcome,
};
use crate::follow_up::{FollowUp, Queued};
use crate::git::Cancel;
use crate::handoff::{Handoff, History, Parked, Told, is_command, was_read};
use crate::harness::{
    Harness, HarnessId, HarnessRegistry, Session, SessionHandle, SessionOptions, ToolServer,
};
use crate::message::{Message, Upload};
use crate::model::RunSettings;
use crate::own_folder;
use crate::paths;
use crate::plan::PLAN_FLAG;
use crate::snooze::Snooze;
use crate::state::{ChatState, Next, Preparing};
use crate::store::ThreadStore;
use crate::thread::{DEFAULT_TITLE, ThreadId, ThreadMeta, Unseen, now_millis, title_from};
use crate::transcript::{Change, Transcript};
use crate::worktree::{self, Created, LeftAt, Order, Work, Worktree};

pub struct ThreadRuntime {
    state: ChatState,
    store: ThreadStore,
    session: Option<Box<dyn Session>>,
    generation: u64,
    deleted: bool,
    tools: Option<ToolServer>,
    awaiting_worktree: Option<AwaitingWorktree>,
    carries_history: bool,
}

impl Deref for ThreadRuntime {
    type Target = ChatState;

    fn deref(&self) -> &ChatState {
        &self.state
    }
}

struct AwaitingWorktree {
    message: Message,
    history: Option<String>,
    first_item: String,
    handoff: Option<Handoff>,
    cancel: Cancel,
}

#[derive(Debug, Default)]
pub struct Prepared {
    pub update: Update,
    pub events: Option<SessionEvents>,
    pub returned: Option<Message>,
    pub problem: Option<String>,
    pub left_over: Option<Worktree>,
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
        let transcript = Transcript::from_items(store.load_items(&meta.id)?);
        let images = store.images_dir(&meta.id);
        Ok(Self {
            state: ChatState::new(meta, transcript, harness, images),
            store,
            session: None,
            generation: 0,
            deleted: false,
            tools: None,
            awaiting_worktree: None,
            carries_history: false,
        })
    }

    pub fn state(&self) -> &ChatState {
        &self.state
    }

    pub fn offer_tools(&mut self, tools: ToolServer) {
        self.tools = Some(tools);
    }

    pub fn offer_harnesses(&mut self, harnesses: HarnessRegistry) {
        self.state.harnesses = harnesses;
    }

    pub fn stop_background(&mut self, id: &str) -> Result<()> {
        match self.session.as_mut() {
            Some(session) => session.stop_background(id),
            None => Ok(()),
        }
    }

    pub fn retitle(&mut self, provisional: &str, title: &str) -> Result<bool> {
        if self.state.meta.title != provisional || title == provisional {
            return Ok(false);
        }
        self.state.meta.title = title.to_owned();
        self.save_meta_if_saved()?;
        Ok(true)
    }

    pub fn switch(&mut self, id: &HarnessId, settings: RunSettings) -> Result<Update> {
        if self.deleted {
            bail!("This chat has been deleted.");
        }
        if *id == self.state.meta.harness {
            let stays = self.state.next.take().is_some();
            let mut update = match settings == self.run_settings() {
                true => Update::default(),
                false => self.switch_model(settings)?,
            };
            update.meta_changed |= stays;
            return Ok(update);
        }
        let Some(harness) = self.state.harnesses.get(id) else {
            bail!("The \"{id}\" harness was not found. It may no longer be installed.");
        };
        let next = Next { harness, settings };
        let is_new = self.awaiting_worktree.is_some() && self.state.meta.wants_worktree;
        if self.state.transcript.is_turn_active() && !is_new {
            self.state.next = Some(next);
            return Ok(Update {
                meta_changed: true,
                ..Update::default()
            });
        }
        self.move_to(next)?;
        Ok(self.queue_changed())
    }

    fn move_to(&mut self, next: Next) -> Result<()> {
        if self.state.background.running().next().is_some() {
            bail!(
                "{} still has work running in the background. Stop it before you switch to {}.",
                self.harness_name(),
                next.harness.name()
            );
        }
        let last = match self.awaiting_worktree {
            Some(_) => None,
            None => self
                .state
                .transcript
                .items()
                .last()
                .map(|item| item.id.clone()),
        };
        let current = self.state.meta.harness.clone();
        let unread = self.state.meta.handoff.take();
        if unread.is_none()
            && self.capabilities().resume
            && let Some(session) = self.state.meta.session.take()
            && let Some(seen) = last.clone()
        {
            self.state.meta.parked.push(Parked {
                harness: current.clone(),
                session,
                rewound: self.state.meta.rewound,
                seen,
            });
        }
        let from = match unread {
            Some(handoff) if !handoff.announced => handoff.from,
            _ => current,
        };

        self.drop_session();
        self.state.meta.harness = next.harness.id();
        self.state.harness = Some(next.harness);
        self.state.meta.model = next.settings.model;
        self.state.meta.effort = next.settings.effort;
        self.state.meta.toggles = next.settings.toggles;

        let parked = self.parked_here().cloned();
        self.state.meta.session = parked.as_ref().map(|parked| parked.session.clone());
        self.state.meta.rewound = parked.as_ref().is_some_and(|parked| parked.rewound);
        let seen = parked.map(|parked| parked.seen);
        let missed_nothing = seen == last;
        if seen.is_none() {
            self.set_beside_read(false);
        }
        match missed_nothing {
            true => self.forget_parked_here(),
            false => {
                self.state.meta.handoff = Some(Handoff {
                    from,
                    seen,
                    announced: false,
                })
            }
        }
        Ok(())
    }

    fn parked_here(&self) -> Option<&Parked> {
        let here = |parked: &&Parked| parked.harness == self.state.meta.harness;
        self.state.meta.parked.iter().find(here)
    }

    fn forget_parked_here(&mut self) {
        let harness = &self.state.meta.harness;
        self.state
            .meta
            .parked
            .retain(|parked| parked.harness != *harness);
    }

    fn history(&self) -> Option<String> {
        let told: Vec<String> = [self.told_beside(), self.told_before()]
            .into_iter()
            .flatten()
            .collect();
        (!told.is_empty()).then(|| told.join("\n\n"))
    }

    fn told_before(&self) -> Option<String> {
        let handoff = self.state.meta.handoff.as_ref()?;
        History {
            items: self.state.transcript.items(),
            seen: handoff.seen.as_deref(),
            told: Told::MovedFrom(&self.name_of(&handoff.from)),
            image_path: &|file| self.image_path(file),
            log: self.store.log_path(&self.state.meta.id),
        }
        .written()
    }

    fn told_beside(&self) -> Option<String> {
        let chat = self.unread_beside()?;
        let items = self.store.load_items(chat).ok()?;
        let known = self.store.load_meta(chat)?;
        History {
            items: &items,
            seen: None,
            told: Told::Beside(&ChatRef::from(&known)),
            image_path: &|file| self.store.image_path(chat, file),
            log: self.store.log_path(chat),
        }
        .written()
    }

    fn unread_beside(&self) -> Option<&ThreadId> {
        let beside = self.state.meta.beside.as_ref()?;
        (!beside.was_read).then_some(&beside.chat)
    }

    fn set_beside_read(&mut self, was_read: bool) {
        if let Some(beside) = &mut self.state.meta.beside {
            beside.was_read = was_read;
        }
    }

    fn has_untold(&self) -> bool {
        self.state.meta.handoff.is_some() || self.unread_beside().is_some()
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
        self.state.meta.model = settings.model;
        self.state.meta.effort = settings.effort;
        self.state.meta.toggles = settings.toggles;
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
        self.state.meta.permission_mode = mode;
        Ok(Update {
            meta_changed: true,
            save_error: self.save_meta_if_saved().err(),
            ..Update::default()
        })
    }

    pub fn set_completed(&mut self, completed: bool) -> Update {
        let changed = self.state.meta.set_completed(completed);
        self.meta_update(changed)
    }

    pub fn set_snoozed(&mut self, snoozed: Option<Snooze>) -> Update {
        let changed = self.state.meta.set_snoozed(snoozed);
        self.meta_update(changed)
    }

    pub fn mark_unread(&mut self) -> Update {
        let changed = self.state.meta.mark_unread(now_millis());
        self.meta_update(changed)
    }

    pub fn mark_seen(&mut self) -> Update {
        let changed = self.state.meta.mark_seen(now_millis());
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
        let changed = self.state.meta.set_left_at(left_at);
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
        self.store.delete(&self.state.meta.id)
    }

    fn save_meta_if_saved(&self) -> Result<()> {
        if self.deleted || self.store.log_len(&self.state.meta.id) == 0 {
            return Ok(());
        }
        self.store.save_meta(&self.state.meta)
    }

    pub fn send(&mut self, message: impl Into<Message>) -> Result<Sent> {
        let message = message.into();
        if self.deleted {
            bail!("This chat has been deleted.");
        }
        if self.state.transcript.is_turn_active() {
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
        let sent_from = match self.has_untold() {
            true => None,
            false => self.state.meta.session.clone(),
        };
        let title = match self.state.meta.title == DEFAULT_TITLE {
            true => title_from(&message.headline()),
            false => self.state.meta.title.clone(),
        };
        let made_in = self.make_own_folder(&title)?;
        let work = self.worktree_work(&title);
        let delivered = match work {
            Some(_) => Ok(None),
            None => self.deliver(&self.with_notes(&message, history.clone())),
        };
        let events = match delivered {
            Ok(events) => events,
            Err(error) => {
                self.unmake_own_folder(made_in);
                return Err(error);
            }
        };
        self.carries_history = self.has_untold() && !is_command(&message.text);
        let returnable = message.clone();
        let handoff = self.state.meta.handoff.clone();
        self.state
            .meta
            .queue
            .retain(|entry| Some(&*entry.id) != queued);
        self.state.queue_paused = false;
        self.state.stopping = false;

        let len_before = self.state.transcript.items().len();
        let switched = self.announce();
        let item = self.state.transcript.push_user_message(
            message.text,
            attachments,
            sent_from,
            message.origin,
        );
        self.state.turn_started = Some(Instant::now());
        self.state.meta.title = title;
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
            self.state.preparing = Some(match self.state.meta.wants_worktree {
                true => Preparing::Making,
                false => Preparing::MakingAgain,
            });
            Order::new(work, cancel)
        });
        self.state.meta.set_completed(false);
        if by == SentBy::User {
            self.state.meta.set_snoozed(None);
        }
        self.state.meta.unseen = None;
        self.state.meta.touch();
        self.state.meta.status_changed();
        let change = Change {
            finished: switched.into_iter().chain([item]).collect(),
            len_before,
            updated: Vec::new(),
        };
        let save_error = self
            .store
            .save_meta(&self.state.meta)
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

    fn make_own_folder(&mut self, title: &str) -> Result<Option<PathBuf>> {
        if !self.state.meta.wants_folder {
            return Ok(None);
        }
        let named = self.store.list()?.into_iter();
        let named: Vec<PathBuf> = named.map(|chat| chat.working_dir).collect();
        let parent = self.state.meta.working_dir.clone();
        let folder = own_folder::make(&parent, title, &named)?;
        self.state.meta.work_in_own(folder);
        Ok(Some(parent))
    }

    fn unmake_own_folder(&mut self, made_in: Option<PathBuf>) {
        let Some(parent) = made_in else {
            return;
        };
        let meta = &mut self.state.meta;
        fs::remove_dir(&meta.working_dir).ok();
        meta.working_dir = parent;
        meta.wants_folder = true;
        meta.own_folder = false;
    }

    fn worktree_work(&self, title: &str) -> Option<Work> {
        let working_dir = self.meta.working_dir.clone();
        if self.meta.wants_worktree {
            return Some(Work::Make {
                folder: working_dir,
                title: title.to_owned(),
                chats: self.store.clone(),
                carried: self.meta.carried.clone(),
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
        let handoff = self.state.meta.handoff.as_mut()?;
        let is_new = !handoff.announced && handoff.from != self.state.meta.harness;
        handoff.announced = true;
        is_new.then(|| {
            self.state
                .transcript
                .push_switch(handoff.from.clone(), self.state.meta.harness.clone())
        })
    }

    pub fn worktree_made(&mut self, made: Result<Created>) -> Prepared {
        let Some(awaiting) = self.awaiting_worktree.take() else {
            return Prepared {
                left_over: made.ok().and_then(Created::left_over),
                ..Prepared::default()
            };
        };
        self.state.preparing = None;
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
            self.state
                .meta
                .work_in(created.worktree, created.working_dir);
        }
        let noted = self.with_notes(&awaiting.message, awaiting.history.clone());
        match self.deliver(&noted) {
            Ok(events) => {
                self.state.turn_started = Some(Instant::now());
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
        let len_before = self.state.transcript.items().len();
        self.state.transcript.withdraw(&awaiting.first_item);
        self.state.meta.handoff = awaiting.handoff;
        self.state.turn_started = None;
        self.state.stopping = false;
        self.state.queue_paused = true;
        self.state.last_outcome = Some(match &problem {
            Some(message) => TurnOutcome::Failed {
                message: message.clone(),
            },
            None => TurnOutcome::Interrupted,
        });
        self.state.meta.unseen = problem.as_ref().map(|_| Unseen::Failure);
        if problem.is_some() {
            self.state.meta.set_snoozed(None);
        }
        self.state.meta.status_changed();
        let next = self.state.next.take();
        let switched = next.map_or(Ok(()), |next| self.move_to(next));
        let problem = problem.or(switched.err().map(|error| format!("{error:#}")));
        let save_error = self
            .store
            .append_rewind(&self.state.meta.id, &awaiting.first_item)
            .and_then(|()| self.store.save_meta(&self.state.meta))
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

    pub fn follow_up(&mut self, message: impl Into<Message>, how: FollowUp) -> Result<Update> {
        let message = message.into();
        if self.deleted {
            bail!("This chat has been deleted.");
        }
        if !self.state.transcript.is_turn_active() {
            bail!("No turn is running.");
        }
        let attachments = self.keep_uploads(&message.uploads)?;
        self.line_up(message, attachments, how);
        self.state.queue_paused = false;
        self.state.meta.set_snoozed(None);
        self.state.meta.touch();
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
        self.state.meta.queue.push(queued);
    }

    pub fn receive(&mut self, message: Message) -> Result<Sent> {
        if self.deleted {
            bail!("This chat has been deleted.");
        }
        let attachments = self.keep_uploads(&message.uploads)?;
        if !self.state.transcript.is_turn_active() && !self.is_queue_paused() {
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
        let note = note(
            &self.state.meta,
            message.origin.as_ref(),
            &mentioned,
            has_tools,
        );
        let notes: Vec<String> = history.into_iter().chain(note).collect();
        Message {
            history: (!notes.is_empty()).then(|| notes.join("\n\n")),
            ..message.clone()
        }
    }

    pub fn set_reports_to(&mut self, receiver: &ThreadId) -> Update {
        let changed = self.state.meta.set_reports_to(receiver);
        self.meta_update(changed)
    }

    pub fn forget_report_to(&mut self, receiver: &ThreadId) -> Update {
        let changed = self.state.meta.forget_report_to(receiver);
        self.meta_update(changed)
    }

    pub fn reported_to(&mut self, receiver: &ThreadId) -> Update {
        let changed = self.state.meta.reported_to(receiver);
        self.meta_update(changed)
    }

    pub fn rename(&mut self, title: &str) -> Update {
        let changed = self.state.meta.rename(title);
        self.meta_update(changed)
    }

    pub fn send_queued(&mut self, id: &str) -> Result<Sent> {
        if self.deleted {
            bail!("This chat has been deleted.");
        }
        let index = self.settled_entry(id)?;
        if !self.state.transcript.is_turn_active() {
            return self.start_queued(index, SentBy::User);
        }
        if self.state.stopping || self.state.next.is_some() {
            let entry = self.state.meta.queue.remove(index);
            self.state.meta.queue.insert(0, entry);
            self.state.queue_paused = false;
        } else {
            let message = self.with_notes(&self.queued_message(index)?, None);
            match self.session.as_mut() {
                Some(session) => session.steer(id, &message)?,
                None => bail!("This chat has no running session."),
            }
            self.state.meta.queue[index].steering = true;
        }
        self.state.meta.set_snoozed(None);
        Ok(Sent {
            update: self.queue_changed(),
            events: None,
            worktree: None,
        })
    }

    pub fn send_next(&mut self) -> Option<Result<Sent>> {
        let waits =
            self.deleted || self.state.queue_paused || self.state.transcript.is_turn_active();
        if waits || self.state.meta.queue.is_empty() {
            return None;
        }
        let sent = self.start_queued(0, SentBy::Queue);
        self.state.queue_paused = sent.is_err();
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
        let index = self
            .state
            .meta
            .queue
            .iter()
            .position(|entry| entry.id == id);
        let Some(index) = index else {
            bail!("That message is no longer waiting.");
        };
        if self.state.meta.queue[index].steering {
            bail!("{} already has that message.", self.harness_name());
        }
        Ok(index)
    }

    fn start_queued(&mut self, index: usize, by: SentBy) -> Result<Sent> {
        let message = self.queued_message(index)?;
        let Queued {
            id, attachments, ..
        } = self.state.meta.queue[index].clone();
        self.start_turn(message, attachments, Some(&id), by)
    }

    fn queued_message(&self, index: usize) -> Result<Message> {
        let entry = &self.state.meta.queue[index];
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
        let entry = self.state.meta.queue.remove(index);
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

    pub fn rewind_to(&mut self, item_id: &str) -> Result<Rewound> {
        if self.deleted {
            bail!("This chat has been deleted.");
        }
        if self.state.transcript.is_turn_active() {
            bail!("Stop the current turn before editing an earlier message.");
        }
        let Some(target) = self.rewind_target(item_id) else {
            bail!("This chat cannot go back to that message.");
        };
        let uploads = self.read_back(&target.attachments)?;

        self.store
            .append_rewind(&self.state.meta.id, &target.cut_at)?;
        let len_before = self.state.transcript.items().len();
        self.state.transcript.cut_before(&target.cut_at);
        self.drop_session();
        let items = self.state.transcript.items();
        self.state
            .meta
            .parked
            .retain(|parked| items.iter().any(|item| item.id == parked.seen));
        self.forget_parked_here();
        self.state.meta.handoff = target.handoff;
        self.state.meta.rewound = target.session.is_some();
        if target.session.is_none() {
            self.set_beside_read(false);
        }
        self.state.meta.session = target.session;
        self.state.meta.unseen = None;
        self.state.last_outcome = Some(TurnOutcome::Interrupted);
        Ok(Rewound {
            update: Update {
                change: Change {
                    len_before,
                    ..Change::default()
                },
                meta_changed: true,
                save_error: self.store.save_meta(&self.state.meta).err(),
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
                    .save_image(&self.state.meta.id, image.media_type, &image.bytes)?,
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
        self.store.discard_images(&self.state.meta.id, images);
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
        if self.activity() == Activity::Background {
            self.state.meta.status_changed();
        }
        self.state.background.end_all(now_millis());
    }

    fn start_session(&mut self) -> Result<SessionEvents> {
        let Some(harness) = self.state.harness.clone() else {
            bail!(
                "This chat uses the \"{}\" harness, which was not found. It may no longer be installed.",
                self.state.meta.harness
            );
        };
        if let Some(worktree) = &mut self.state.meta.worktree {
            if !self.state.meta.working_dir.is_dir() {
                bail!(
                    "This chat works in {}, but its worktree does not have that folder any more.",
                    paths::abbreviate_home(&self.state.meta.working_dir)
                );
            }
            worktree.left_at = None;
        }
        if let Some(repo) = &self.state.meta.repo
            && !self.state.meta.working_dir.is_dir()
        {
            bail!(
                "This chat works in \"{repo}\", but there is no folder at {}. It may have been moved or deleted.",
                paths::abbreviate_home(&self.state.meta.working_dir)
            );
        }
        fs::create_dir_all(&self.state.meta.working_dir)
            .with_context(|| format!("creating {}", self.state.meta.working_dir.display()))?;

        let capabilities = harness.capabilities();
        let resume = match capabilities.resume {
            true => self.state.meta.session.clone(),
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
            working_dir: self.state.meta.working_dir.clone(),
            model: self.state.meta.model.clone(),
            effort: self.state.meta.effort,
            toggles: self.state.meta.toggles.clone(),
            rewind: self.state.meta.rewound && resume.is_some(),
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
        let ends_background = !self.background.is_idle();
        self.drop_session();
        if !self.state.transcript.is_turn_active() {
            return self.meta_update(ends_background);
        }
        self.apply(HarnessEvent::TurnEnded {
            outcome: TurnOutcome::Failed {
                message: "The harness stopped before finishing the turn.".into(),
            },
        })
    }

    fn mode_refused(&self, wanted: PermissionMode, instead: PermissionMode) -> String {
        format!(
            "{} did not allow {}, so this chat is on {}. Its own settings may turn that mode off.",
            self.harness_name(),
            wanted.label(),
            instead.label()
        )
    }

    fn apply(&mut self, mut event: HarnessEvent) -> Update {
        let image_error = self.keep_images(&mut event).err();
        let mut meta_changed = false;
        let mut taken = None;
        let mut problem = None;
        let was = self.activity();
        if let HarnessEvent::TurnEnded { outcome } = &event
            && std::mem::take(&mut self.carries_history)
            && was_read(self.state.transcript.last_turn(), outcome)
        {
            self.state.meta.handoff = None;
            self.set_beside_read(true);
            self.forget_parked_here();
        }
        match &event {
            HarnessEvent::SessionUpdated { session } => {
                if self.state.meta.session.as_ref() != Some(session) || self.state.meta.rewound {
                    self.state.meta.session = Some(session.clone());
                    self.state.meta.rewound = false;
                    meta_changed = true;
                }
            }
            HarnessEvent::PermissionModeChanged { mode } => {
                let wanted = self.permission_mode();
                if mode.reach() < wanted.reach() {
                    problem = Some(self.mode_refused(wanted, *mode));
                }
                if self.state.meta.permission_mode != *mode {
                    self.state.meta.permission_mode = *mode;
                    meta_changed = true;
                }
            }
            HarnessEvent::RequestOpened { .. } => meta_changed |= self.state.meta.set_snoozed(None),
            HarnessEvent::TurnEnded { outcome } => {
                if matches!(outcome, TurnOutcome::Failed { .. }) {
                    self.state.meta.set_snoozed(None);
                }
                self.state.meta.unseen = Unseen::after(outcome);
                self.state.last_outcome = Some(outcome.clone());
                self.state.meta.touch();
                self.state.stopping = false;
                self.state.queue_paused |= matches!(outcome, TurnOutcome::Failed { .. });
                for entry in &mut self.state.meta.queue {
                    entry.steering = false;
                }
                meta_changed = true;
            }
            HarnessEvent::TurnStarted => {
                self.state.turn_started.get_or_insert_with(Instant::now);
            }
            HarnessEvent::BackgroundChanged { tasks } => {
                self.state.background.list(tasks, now_millis());
            }
            HarnessEvent::BackgroundEnded { id, outcome } => {
                self.state.background.end(id, *outcome, now_millis());
            }
            HarnessEvent::SteerTaken { id } => {
                let index = self
                    .state
                    .meta
                    .queue
                    .iter()
                    .position(|entry| entry.id == *id);
                taken = index.map(|index| self.state.meta.queue.remove(index));
                meta_changed |= taken.is_some();
            }
            _ => {}
        }

        let turn_ended = matches!(event, HarnessEvent::TurnEnded { .. });
        let mut change = self.state.transcript.apply(event);
        if let Some(entry) = taken {
            let item = self.state.transcript.push_steered_message(
                entry.text,
                entry.attachments,
                entry.origin,
            );
            change.finished.push(item);
        }
        if turn_ended || was != self.activity() {
            self.state.meta.status_changed();
            meta_changed = true;
        }
        if turn_ended && let Some(started) = self.state.turn_started.take() {
            let millis = started.elapsed().as_millis() as u64;
            change
                .finished
                .push(self.state.transcript.push_turn_time(millis));
        }
        if turn_ended
            && let Some(next) = self.state.next.take()
            && let Err(error) = self.move_to(next)
        {
            self.state.queue_paused = true;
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
                .and_then(|bytes| {
                    self.store
                        .save_image(&self.state.meta.id, media_type, &bytes)
                });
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
            self.store.append_item(&self.state.meta.id, item)?;
        }
        if meta_changed {
            self.store.save_meta(&self.state.meta)?;
        }
        Ok(())
    }

    pub fn interrupt(&mut self) -> Result<()> {
        if let Some(awaiting) = &self.awaiting_worktree {
            awaiting.cancel.cancel();
            self.state.preparing = Some(Preparing::Removing);
            self.state.stopping = true;
            self.state.queue_paused = true;
            return Ok(());
        }
        if !self.capabilities().interrupt {
            bail!("{} cannot stop a turn.", self.harness_name());
        }
        if let Some(session) = self.session.as_mut() {
            session.interrupt()?;
        }
        if self.state.transcript.is_turn_active() {
            self.state.stopping = true;
            self.state.queue_paused = true;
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
