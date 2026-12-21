use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use async_channel::Receiver;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;

use crate::event::{
    Attachment, HarnessEvent, Image, ItemKind, PermissionMode, Response, SessionRef, ToolKind,
    TurnOutcome,
};
use crate::harness::{Capabilities, Harness, Session, SessionHandle, SessionOptions, ToolServer};
use crate::message::{Message, Upload};
use crate::model::RunSettings;
use crate::store::ThreadStore;
use crate::thread::{DEFAULT_TITLE, ThreadMeta, Unseen, title_from};
use crate::transcript::{Change, Transcript};

pub struct ThreadRuntime {
    meta: ThreadMeta,
    store: ThreadStore,
    harness: Option<Arc<dyn Harness>>,
    transcript: Transcript,
    session: Option<Box<dyn Session>>,
    generation: u64,
    turn_started: Option<Instant>,
    deleted: bool,
    tools: Option<ToolServer>,
}

struct RewindTarget {
    text: String,
    attachments: Vec<Attachment>,
    session: Option<SessionRef>,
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
            meta,
            store,
            harness,
            transcript: Transcript::from_items(items),
            session: None,
            generation: 0,
            turn_started: None,
            deleted: false,
            tools: None,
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
        if !self.meta.set_completed(completed) {
            return Update::default();
        }
        Update {
            meta_changed: true,
            save_error: self.save_meta_if_saved().err(),
            ..Update::default()
        }
    }

    pub fn mark_seen(&mut self) -> Update {
        if self.meta.unseen.take().is_none() {
            return Update::default();
        }
        Update {
            meta_changed: true,
            save_error: self.save_meta_if_saved().err(),
            ..Update::default()
        }
    }

    pub fn delete(&mut self) -> Result<()> {
        self.session = None;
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
        let sent_from = self.meta.session.clone();
        let attachments = self.keep_uploads(&message.uploads)?;
        let events = match self.deliver(&message) {
            Ok(events) => events,
            Err(error) => {
                self.discard(&attachments);
                return Err(error);
            }
        };

        let len_before = self.transcript.items().len();
        let title = title_from(&message.headline());
        let item = self
            .transcript
            .push_user_message(message.text, attachments, sent_from);
        self.turn_started = Some(Instant::now());
        if self.meta.title == DEFAULT_TITLE {
            self.meta.title = title;
        }
        self.meta.set_completed(false);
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
        })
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
        let mut uploads = Vec::with_capacity(target.attachments.len());
        for attachment in &target.attachments {
            let upload = Upload::from_attachment(attachment, |file| self.image_path(file))
                .with_context(|| format!("could not read {} again", attachment.name()))?;
            uploads.push(upload);
        }

        self.store.append_rewind(&self.meta.id, item_id)?;
        let len_before = self.transcript.items().len();
        self.transcript.cut_before(item_id);
        self.session = None;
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
            self.session = None;
            return Err(error);
        }
        Ok(events)
    }

    fn start_session(&mut self) -> Result<SessionEvents> {
        let Some(harness) = self.harness.clone() else {
            bail!(
                "This chat uses the \"{}\" harness, which was not found. It may no longer be installed.",
                self.meta.harness
            );
        };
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
        self.session = None;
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
            HarnessEvent::TurnEnded { outcome } => {
                self.meta.unseen = Unseen::after(outcome);
                self.meta.touch();
                meta_changed = true;
            }
            _ => {}
        }

        let turn_ended = matches!(event, HarnessEvent::TurnEnded { .. });
        let was_working = self.is_working();
        let mut change = self.transcript.apply(event);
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
        if !self.capabilities().interrupt {
            bail!("{} cannot stop a turn.", self.harness_name());
        }
        match self.session.as_mut() {
            Some(session) => session.interrupt(),
            None => Ok(()),
        }
    }

    pub fn respond(&mut self, request_id: &str, response: Response) -> Result<()> {
        let Some(session) = self.session.as_mut() else {
            bail!("This chat has no running session to answer.");
        };
        session.respond(request_id, response)
    }
}
