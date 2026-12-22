use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use async_channel::Receiver;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;

use crate::background::BackgroundWork;
use crate::event::{
    Attachment, HarnessEvent, Image, ItemKind, PermissionMode, Response, SessionRef, ToolKind,
    TurnOutcome,
};
use crate::follow_up::{FollowUp, Queued};
use crate::git::Cancel;
use crate::harness::{Capabilities, Harness, Session, SessionHandle, SessionOptions, ToolServer};
use crate::message::{Message, Upload};
use crate::model::RunSettings;
use crate::paths;
use crate::snooze::Snooze;
use crate::store::ThreadStore;
use crate::thread::{DEFAULT_TITLE, ThreadMeta, Unseen, now_millis, title_from};
use crate::transcript::{Change, Transcript};
use crate::worktree::{Created, Order, Worktree};

pub struct ThreadRuntime {
    meta: ThreadMeta,
    store: ThreadStore,
    harness: Option<Arc<dyn Harness>>,
    transcript: Transcript,
    session: Option<Box<dyn Session>>,
    generation: u64,
    turn_started: Option<Instant>,
    background: BackgroundWork,
    deleted: bool,
    tools: Option<ToolServer>,
    stopping: bool,
    queue_paused: bool,
    awaiting_worktree: Option<AwaitingWorktree>,
}

struct AwaitingWorktree {
    message: Message,
    item_id: String,
    cancel: Cancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preparing {
    Making,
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
    session: Option<SessionRef>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SentBy {
    User,
    Queue,
}

#[derive(Debug, Default)]
pub struct Update {
    pub change: Change,
    pub meta_changed: bool,
    pub save_error: Option<anyhow::Error>,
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
            background: BackgroundWork::default(),
            deleted: false,
            tools: None,
            awaiting_worktree: None,
        })
    }

    pub fn offer_tools(&mut self, tools: ToolServer) {
        self.tools = Some(tools);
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

    pub fn preparing(&self) -> Option<Preparing> {
        let awaiting = self.awaiting_worktree.as_ref()?;
        Some(match awaiting.cancel.is_cancelled() {
            true => Preparing::Removing,
            false => Preparing::Making,
        })
    }

    pub fn can_interrupt(&self) -> bool {
        match self.preparing() {
            Some(preparing) => preparing == Preparing::Making,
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

    pub fn retitle(&mut self, provisional: &str, title: &str) -> Result<bool> {
        if self.meta.title != provisional || title == provisional {
            return Ok(false);
        }
        self.meta.title = title.to_owned();
        self.save_meta_if_saved()?;
        Ok(true)
    }

    pub fn tool_kind(&self, tool_name: &str) -> ToolKind {
        match &self.harness {
            Some(harness) => harness.tool_kind(tool_name),
            None => ToolKind::Other,
        }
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
        let sent_from = self.meta.session.clone();
        let events = match self.meta.wants_worktree {
            true => None,
            false => self.deliver(&message)?,
        };
        let returnable = self.meta.wants_worktree.then(|| message.clone());
        self.meta.queue.retain(|entry| Some(&*entry.id) != queued);
        self.queue_paused = false;
        self.stopping = false;

        let len_before = self.transcript.items().len();
        let title = title_from(&message.headline());
        let item = self
            .transcript
            .push_user_message(message.text, attachments, sent_from);
        self.turn_started = Some(Instant::now());
        if self.meta.title == DEFAULT_TITLE {
            self.meta.title = title;
        }
        let worktree = returnable.map(|message| {
            let cancel = Cancel::default();
            let title = title_from(&message.headline());
            self.awaiting_worktree = Some(AwaitingWorktree {
                message,
                item_id: item.id.clone(),
                cancel: cancel.clone(),
            });
            Order::new(self.meta.working_dir.clone(), title, cancel)
        });
        self.meta.set_completed(false);
        if by == SentBy::User {
            self.meta.set_snoozed(None);
        }
        self.meta.unseen = None;
        self.meta.touch();
        self.meta.status_changed();
        let save_error = self
            .store
            .save_meta(&self.meta)
            .and_then(|()| self.store.append_item(&self.meta.id, &item))
            .err();

        Ok(Sent {
            update: Update {
                change: Change {
                    finished: vec![item],
                    len_before,
                    updated: Vec::new(),
                },
                meta_changed: true,
                save_error,
            },
            events,
            worktree,
        })
    }

    pub fn worktree_made(&mut self, made: Result<Created>) -> Prepared {
        let Some(awaiting) = self.awaiting_worktree.take() else {
            return Prepared {
                left_over: made.ok().map(|created| created.worktree),
                ..Prepared::default()
            };
        };
        if awaiting.cancel.is_cancelled() {
            return Prepared {
                left_over: made.ok().map(|created| created.worktree),
                ..self.take_back(awaiting, None)
            };
        }
        let created = match made {
            Ok(created) => created,
            Err(error) => return self.take_back(awaiting, Some(format!("{error:#}"))),
        };
        self.meta.work_in(created.worktree, created.working_dir);
        match self.deliver(&awaiting.message) {
            Ok(events) => {
                self.turn_started = Some(Instant::now());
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
        self.transcript.withdraw(&awaiting.item_id);
        self.turn_started = None;
        self.stopping = false;
        self.queue_paused = true;
        self.meta.unseen = problem.as_ref().map(|_| Unseen::Failure);
        if problem.is_some() {
            self.meta.set_snoozed(None);
        }
        self.meta.status_changed();
        let save_error = self
            .store
            .append_rewind(&self.meta.id, &awaiting.item_id)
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
        let mut queued = Queued::new(message.clone(), attachments);
        queued.steering = how == FollowUp::Steer
            && self.can_steer()
            && self
                .session
                .as_mut()
                .is_some_and(|session| session.steer(&queued.id, &message).is_ok());
        self.meta.queue.push(queued);
        self.queue_paused = false;
        self.meta.set_snoozed(None);
        self.meta.touch();
        Ok(self.queue_changed())
    }

    pub fn send_queued(&mut self, id: &str) -> Result<Sent> {
        if self.deleted {
            bail!("This chat has been deleted.");
        }
        let index = self.settled_entry(id)?;
        if !self.transcript.is_turn_active() {
            return self.start_queued(index, SentBy::User);
        }
        if self.stopping {
            let entry = self.meta.queue.remove(index);
            self.meta.queue.insert(0, entry);
            self.queue_paused = false;
        } else {
            let message = self.queued_message(index)?;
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
            ..
        } = &items[index].kind
        else {
            return None;
        };
        let session =
            match index {
                0 => None,
                _ => Some(sent_from.clone().filter(|session| {
                    self.capabilities().rewind && session.resume_cursor.is_some()
                })?),
            };
        Some(RewindTarget {
            text: text.clone(),
            attachments: attachments.clone(),
            session,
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

        self.store.append_rewind(&self.meta.id, item_id)?;
        let len_before = self.transcript.items().len();
        self.transcript.cut_before(item_id);
        self.drop_session();
        self.meta.rewound = target.session.is_some();
        self.meta.session = target.session;
        self.meta.unseen = None;
        Ok(Rewound {
            update: Update {
                change: Change {
                    len_before,
                    ..Change::default()
                },
                meta_changed: true,
                save_error: self.store.save_meta(&self.meta).err(),
            },
            message: Message {
                text: target.text,
                uploads,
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
        }
    }

    fn discard(&self, attachments: &[Attachment]) {
        let images = attachments
            .iter()
            .filter_map(|attachment| match attachment {
                Attachment::Image { file, .. } => Some(file.as_str()),
                Attachment::File { .. } => None,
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
        if let Some(worktree) = &self.meta.worktree
            && !self.meta.working_dir.is_dir()
        {
            bail!("{}", worktree.how_to_bring_back());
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
        let tools = match capabilities.app_tools {
            true => self.tools.clone(),
            false => None,
        };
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
        let mut change = self.transcript.apply(event);
        if let Some(entry) = taken {
            let item = self
                .transcript
                .push_steered_message(entry.text, entry.attachments);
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
        let save_error = self.save(&change, meta_changed).err().or(image_error);
        Update {
            change,
            meta_changed,
            save_error,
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
