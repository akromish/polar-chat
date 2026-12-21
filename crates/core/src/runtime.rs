//! One thread at work: its transcript, its harness session, and saving.
//!
//! This has no UI and no async runtime. Whoever owns a [`ThreadRuntime`]
//! reads the session's event channel and feeds each event to
//! [`ThreadRuntime::handle_event`].

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use async_channel::Receiver;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;

use crate::event::{HarnessEvent, Image, ItemKind, PermissionMode, Response, TurnOutcome};
use crate::harness::{Capabilities, Harness, Session, SessionHandle, SessionOptions};
use crate::store::ThreadStore;
use crate::thread::{DEFAULT_TITLE, ThreadMeta, title_from};
use crate::transcript::{Change, Transcript};

pub struct ThreadRuntime {
    meta: ThreadMeta,
    store: ThreadStore,
    /// `None` when the thread was made with a harness this build lacks.
    harness: Option<Arc<dyn Harness>>,
    transcript: Transcript,
    session: Option<Box<dyn Session>>,
    /// Counts sessions started, so events from an old one can be told apart.
    generation: u64,
}

/// What changed, for whoever is displaying the thread.
#[derive(Debug, Default)]
pub struct Update {
    pub change: Change,
    /// The title, session reference or timestamps changed.
    pub meta_changed: bool,
    /// Saving to disk failed. What is in memory is still right.
    pub save_error: Option<anyhow::Error>,
}

/// The result of sending a message.
#[derive(Debug)]
pub struct Sent {
    pub update: Update,
    /// Set when this message started a new session. The caller must pass
    /// every event to `handle_event` and call `session_closed` when the
    /// channel closes.
    pub events: Option<SessionEvents>,
}

#[derive(Debug)]
pub struct SessionEvents {
    /// Identifies the session these events belong to.
    pub generation: u64,
    pub receiver: Receiver<HarnessEvent>,
}

impl ThreadRuntime {
    /// Opens a thread, loading whatever it has saved. Fails if the saved
    /// transcript cannot be read, so that a damaged log is never appended to.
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
        })
    }

    pub fn meta(&self) -> &ThreadMeta {
        &self.meta
    }

    pub fn transcript(&self) -> &Transcript {
        &self.transcript
    }

    /// Where one of this thread's saved images is, for an
    /// [`Image::Saved`]. `None` if the name is not one the thread could
    /// have given.
    pub fn image_path(&self, file: &str) -> Option<PathBuf> {
        self.store.image_path(&self.meta.id, file)
    }

    /// The harness's display name, or its id if this build lacks it.
    pub fn harness_name(&self) -> String {
        match &self.harness {
            Some(harness) => harness.name().to_owned(),
            None => format!("{} (not available)", self.meta.harness),
        }
    }

    pub fn capabilities(&self) -> Capabilities {
        self.harness
            .as_ref()
            .map(|harness| harness.capabilities())
            .unwrap_or_default()
    }

    /// The mode this thread runs in: the one it was given if its harness
    /// supports that, and otherwise the first the harness does support.
    pub fn permission_mode(&self) -> PermissionMode {
        self.meta
            .permission_mode
            .resolve_in(self.capabilities().permission_modes)
    }

    /// Changes the thread's permission mode, now if a session is running and
    /// from the next session otherwise.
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

    /// A thread that has never been sent a message is not on disk yet, and
    /// changing a setting on it should not put it there.
    fn save_meta_if_saved(&self) -> Result<()> {
        if self.transcript.items().is_empty() {
            return Ok(());
        }
        self.store.save_meta(&self.meta)
    }

    /// Starts a turn with the user's message, starting a session first if
    /// none is running.
    pub fn send(&mut self, text: &str) -> Result<Sent> {
        if self.transcript.is_turn_active() {
            bail!("A turn is already in progress.");
        }
        let events = match self.session {
            Some(_) => None,
            None => Some(self.start_session()?),
        };
        let Some(session) = self.session.as_mut() else {
            bail!("The session did not start.");
        };
        if let Err(error) = session.send(text) {
            // A session that cannot take a message is not worth keeping.
            self.session = None;
            return Err(error);
        }

        let len_before = self.transcript.items().len();
        let item = self.transcript.push_user_message(text);
        if self.meta.title == DEFAULT_TITLE {
            self.meta.title = title_from(text);
        }
        self.meta.touch();
        // The meta goes first because saving it is what creates the thread's
        // folder the first time.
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

    fn start_session(&mut self) -> Result<SessionEvents> {
        let Some(harness) = self.harness.clone() else {
            bail!(
                "This chat uses the \"{}\" harness, which this build does not include.",
                self.meta.harness
            );
        };
        fs::create_dir_all(&self.meta.working_dir)
            .with_context(|| format!("creating {}", self.meta.working_dir.display()))?;

        let resume = match harness.capabilities().resume {
            true => self.meta.session.clone(),
            false => None,
        };
        let SessionHandle { session, events } = harness.start(SessionOptions {
            working_dir: self.meta.working_dir.clone(),
            model: self.meta.model.clone(),
            resume,
            permission_mode: self.permission_mode(),
        })?;
        self.session = Some(session);
        self.generation += 1;
        Ok(SessionEvents {
            generation: self.generation,
            receiver: events,
        })
    }

    /// Applies one event from the session with this generation. Events from
    /// a session that is no longer current are ignored.
    pub fn handle_event(&mut self, generation: u64, event: HarnessEvent) -> Update {
        if generation != self.generation || self.session.is_none() {
            return Update::default();
        }
        self.apply(event)
    }

    /// Call when a session's event channel closes. If a turn was still
    /// running, it is ended as failed.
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
                if self.meta.session.as_ref() != Some(session) {
                    self.meta.session = Some(session.clone());
                    meta_changed = true;
                }
            }
            HarnessEvent::PermissionModeChanged { mode } => {
                if self.meta.permission_mode != *mode {
                    self.meta.permission_mode = *mode;
                    meta_changed = true;
                }
            }
            HarnessEvent::TurnEnded { .. } => {
                self.meta.touch();
                meta_changed = true;
            }
            _ => {}
        }

        let change = self.transcript.apply(event);
        let save_error = self.save(&change, meta_changed).err().or(image_error);
        Update {
            change,
            meta_changed,
            save_error,
        }
    }

    /// Moves each image a harness sent inline into a file in the thread's
    /// folder, leaving its name in the item. An image that cannot be kept
    /// stays inline and the reason is returned; the rest are still moved.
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
        for item in &change.finished {
            self.store.append_item(&self.meta.id, item)?;
        }
        if meta_changed {
            self.store.save_meta(&self.meta)?;
        }
        Ok(())
    }

    /// Stops the turn in progress. The turn ends when the harness says so.
    pub fn interrupt(&mut self) -> Result<()> {
        if !self.capabilities().interrupt {
            bail!("{} cannot stop a turn.", self.harness_name());
        }
        match self.session.as_mut() {
            Some(session) => session.interrupt(),
            None => Ok(()),
        }
    }

    /// Answers a request the harness is waiting on.
    pub fn respond(&mut self, request_id: &str, response: Response) -> Result<()> {
        let Some(session) = self.session.as_mut() else {
            bail!("This chat has no running session to answer.");
        };
        session.respond(request_id, response)
    }
}
