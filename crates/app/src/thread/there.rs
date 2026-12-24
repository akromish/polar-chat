use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use gpui::{AppContext as _, Context, SharedString, Task};
use polar_core::{
    Attachment, ChatState, FollowUp, HarnessRegistry, Image, Item, ItemKind, Message, ThreadId,
    ThreadMeta, now_millis,
};
use polar_engine::{Acted, Action, News, Taken, Watched};
use polar_remote::wire::{ActReply, Bytes};
use polar_remote::{Ask, RemoteChat, deliver};

use super::{Kind, Thread, ThreadEvent};
use crate::distant::Distant;

pub const NOT_CONNECTED: &str = "not connected";

pub struct There {
    pub(super) place: Distant,
    mirror: Mirror,
    problem: Option<SharedString>,
    outbox: VecDeque<(Message, FollowUp)>,
    sending: Option<Task<()>>,
    already_there: HashSet<PathBuf>,
    asked_images: HashSet<String>,
    is_online: bool,
    is_marking_seen: bool,
    is_taking_back: bool,
    not_started: Option<HarnessRegistry>,
}

enum Mirror {
    Unread(Box<ChatState>),
    Followed(Box<RemoteChat>),
}

impl There {
    pub(super) fn state(&self) -> &ChatState {
        match &self.mirror {
            Mirror::Unread(state) => state,
            Mirror::Followed(chat) => chat.state(),
        }
    }

    fn chat(&self) -> ThreadId {
        self.state().meta().id.clone()
    }

    pub(super) fn problem(&self) -> Option<SharedString> {
        let told = match &self.mirror {
            Mirror::Unread(_) => None,
            Mirror::Followed(chat) => chat.problem(),
        };
        self.problem
            .clone()
            .or_else(|| told.map(|problem| problem.to_owned().into()))
    }

    fn offline(&self) -> SharedString {
        format!("{} is {NOT_CONNECTED} right now.", self.place.name).into()
    }

    fn choose(&mut self, action: Action) -> bool {
        let Some(harnesses) = &self.not_started else {
            return false;
        };
        let mut meta = self.state().meta().clone();
        match action {
            Action::Switch { harness, settings } => {
                meta.harness = harness;
                meta.model = settings.model;
                meta.effort = settings.effort;
                meta.toggles = settings.toggles;
            }
            Action::SetPermissionMode(mode) => meta.permission_mode = mode,
            _ => return false,
        }
        let images = self.place.images_of(&meta.id).unwrap_or_default();
        let state = ChatState::unread(meta, harnesses.clone(), images);
        self.mirror = Mirror::Unread(Box::new(state));
        true
    }

    fn act(&self, action: Action) -> Ask {
        Ask::Act {
            chat: self.chat(),
            action,
        }
    }
}

impl Thread {
    pub fn there(meta: ThreadMeta, place: Distant, harnesses: HarnessRegistry) -> Self {
        let images = place.images_of(&meta.id).unwrap_or_default();
        let state = ChatState::unread(meta, harnesses, images);
        Self {
            kind: Kind::There(Box::new(There {
                place,
                mirror: Mirror::Unread(Box::new(state)),
                problem: None,
                outbox: VecDeque::new(),
                sending: None,
                already_there: HashSet::new(),
                asked_images: HashSet::new(),
                is_online: false,
                is_marking_seen: false,
                is_taking_back: false,
                not_started: None,
            })),
            _pump: None,
        }
    }

    pub fn not_started_there(meta: ThreadMeta, place: Distant, harnesses: HarnessRegistry) -> Self {
        let mut thread = Self::there(meta, place, harnesses.clone());
        if let Some(there) = thread.as_there_mut() {
            there.not_started = Some(harnesses);
        }
        thread
    }

    pub fn online(mut self, is_online: bool) -> Self {
        if let Some(there) = self.as_there_mut() {
            there.is_online = is_online;
        }
        self
    }

    pub fn place(&self) -> Option<&Distant> {
        self.as_there().map(|there| &there.place)
    }

    pub fn is_offline(&self) -> bool {
        self.as_there().is_some_and(|there| !there.is_online)
    }

    pub fn is_unread(&self) -> bool {
        self.as_there().is_some_and(|there| match there.mirror {
            Mirror::Unread(_) => there.not_started.is_none(),
            Mirror::Followed(_) => false,
        })
    }

    pub fn on_their_way(&self) -> impl Iterator<Item = &Message> {
        self.as_there()
            .into_iter()
            .flat_map(|there| there.outbox.iter().map(|(message, _)| message))
    }

    fn as_there(&self) -> Option<&There> {
        match &self.kind {
            Kind::Here(_) => None,
            Kind::There(there) => Some(there),
        }
    }

    fn as_there_mut(&mut self) -> Option<&mut There> {
        match &mut self.kind {
            Kind::Here(_) => None,
            Kind::There(there) => Some(there),
        }
    }

    pub fn set_online(&mut self, is_online: bool, cx: &mut Context<Self>) {
        if let Some(there) = self.as_there_mut()
            && there.is_online != is_online
        {
            there.is_online = is_online;
            there.asked_images.clear();
            cx.notify();
        }
    }

    pub fn watched(
        &mut self,
        watched: Watched,
        harnesses: HarnessRegistry,
        cx: &mut Context<Self>,
    ) {
        let Some(there) = self.as_there_mut() else {
            return;
        };
        let images = there.place.images_of(&there.chat()).unwrap_or_default();
        let chat = RemoteChat::new(&there.place.name, watched, harnesses, images);
        let known = there.state().transcript().items();
        let now = chat.state().transcript().items();
        let updated = known
            .iter()
            .zip(now)
            .enumerate()
            .filter(|(_, (known, now))| known != now)
            .map(|(index, _)| index)
            .collect();
        there.mirror = Mirror::Followed(Box::new(chat));
        there.problem = None;
        self.changed(0, updated, true, cx);
    }

    pub fn not_watched(&mut self, problem: String, cx: &mut Context<Self>) {
        if let Some(there) = self.as_there_mut() {
            there.problem = Some(problem.into());
            cx.notify();
        }
    }

    pub fn hear(&mut self, revision: u64, news: News, cx: &mut Context<Self>) -> Result<()> {
        let Some(there) = self.as_there_mut() else {
            return Ok(());
        };
        let known = there.state().transcript().items().len();
        let Mirror::Followed(chat) = &mut there.mirror else {
            return Ok(());
        };
        if let Some(applied) = chat.hear(revision, news)? {
            self.changed(known, applied.updated, applied.standing_changed, cx);
        }
        Ok(())
    }

    fn changed(
        &mut self,
        known: usize,
        updated: Vec<usize>,
        standing_changed: bool,
        cx: &mut Context<Self>,
    ) {
        let items = self.state().transcript().items();
        let touched = updated.iter().copied().chain(known..items.len());
        let images = touched
            .filter_map(|index| items.get(index))
            .flat_map(|item| images_in(item).map(|file| (item.id.clone(), file.to_owned())))
            .collect();
        self.fetch(images, cx);
        self.take_back(cx);
        cx.emit(ThreadEvent::TranscriptChanged { updated });
        if standing_changed {
            cx.emit(ThreadEvent::MetaChanged);
        }
        cx.notify();
    }

    fn fetch(&mut self, images: Vec<(String, String)>, cx: &mut Context<Self>) {
        let Some(there) = self.as_there_mut() else {
            return;
        };
        let chat = there.chat();
        let Some(folder) = there.place.images_of(&chat) else {
            return;
        };
        for (item, file) in images {
            let is_known = there.state().image_path(&file).is_some();
            if is_known || !there.asked_images.insert(file.clone()) {
                continue;
            }
            let reply = there.place.link.ask::<Bytes>(Ask::Image {
                chat: chat.clone(),
                file: file.clone(),
            });
            let folder = folder.clone();
            let kept = cx.background_spawn(async move {
                let Bytes(bytes) = reply.get().await?;
                keep_image(&folder, &file, &bytes)
            });
            cx.spawn(async move |this, cx| {
                if kept.await.is_err() {
                    return;
                }
                this.update(cx, |this, cx| {
                    let items = this.state().transcript().items();
                    let shown = items.iter().position(|known| known.id == item);
                    cx.emit(ThreadEvent::TranscriptChanged {
                        updated: shown.into_iter().collect(),
                    });
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    fn take_back(&mut self, cx: &mut Context<Self>) {
        let Some(there) = self.as_there_mut() else {
            return;
        };
        let is_waiting = matches!(&there.mirror, Mirror::Followed(chat) if chat.has_returned());
        if !is_waiting || there.is_taking_back {
            return;
        }
        there.is_taking_back = true;
        let ask = Ask::TakeReturned(there.chat());
        let reply = there.place.link.ask::<Option<Message>>(ask);
        cx.spawn(async move |this, cx| {
            let returned = reply.get().await;
            this.update(cx, |this, cx| {
                if let Some(there) = this.as_there_mut() {
                    there.is_taking_back = false;
                }
                if let Ok(Some(message)) = returned {
                    this.give_back(message, true, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn give_back(&mut self, message: Message, was_there: bool, cx: &mut Context<Self>) {
        if let Some(there) = self.as_there_mut()
            && was_there
        {
            there
                .already_there
                .extend(message.files().map(Path::to_owned));
        }
        cx.emit(ThreadEvent::Returned(message));
    }

    pub(super) fn act_there(&mut self, action: Action, cx: &mut Context<Self>) {
        let Some(there) = self.as_there_mut() else {
            return;
        };
        if there.not_started.is_some() {
            if there.choose(action) {
                cx.emit(ThreadEvent::MetaChanged);
                cx.notify();
            }
            return;
        }
        let is_quiet = action == Action::MarkSeen;
        if !there.is_online {
            if !is_quiet {
                there.problem = Some(there.offline());
                cx.notify();
            }
            return;
        }
        if is_quiet {
            let meta = there.state().meta();
            let is_new = meta.unseen.is_some() || meta.woke_at(now_millis()).is_some();
            if !is_new || std::mem::replace(&mut there.is_marking_seen, true) {
                return;
            }
        } else {
            there.problem = None;
        }
        let reply = there.place.link.ask::<ActReply>(there.act(action));
        cx.spawn(async move |this, cx| {
            let done = reply.get().await;
            this.update(cx, |this, cx| {
                match (done, this.as_there_mut()) {
                    (_, Some(there)) if is_quiet => there.is_marking_seen = false,
                    (Ok(reply), _) => {
                        if let Some(message) = reply.acted.returned {
                            this.give_back(message, true, cx);
                        }
                    }
                    (Err(error), Some(there)) => {
                        there.problem = Some(format!("{error:#}").into());
                    }
                    (Err(_), None) => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn submit_there(
        &mut self,
        message: Message,
        how: FollowUp,
        cx: &mut Context<Self>,
    ) -> Taken {
        let answers = self.state().transcript().text_question().is_some();
        let Some(there) = self.as_there_mut() else {
            return Taken::Nothing;
        };
        cx.notify();
        if !there.is_online {
            there.problem = Some(there.offline());
            return Taken::Nothing;
        }
        if answers && message.text.trim().is_empty() {
            return Taken::Nothing;
        }
        there.problem = None;
        let (message, taken) = match answers {
            true => (Message::from(message.text.as_str()), Taken::Answer),
            false => (message, Taken::Message),
        };
        there.outbox.push_back((message, how));
        self.send_what_waits(cx);
        taken
    }

    fn send_what_waits(&mut self, cx: &mut Context<Self>) {
        let Some(there) = self.as_there_mut() else {
            return;
        };
        if there.sending.is_some() {
            return;
        }
        let Some((message, how)) = there.outbox.front().cloned() else {
            return;
        };
        let (link, chat) = (there.place.link.clone(), there.chat());
        let already_there = there.already_there.clone();
        let to_start = there
            .not_started
            .is_some()
            .then(|| Box::new(there.state().meta().clone()));
        let sent = cx.background_spawn(async move {
            let message = deliver(&link, &chat, message, &already_there).await?;
            if let Some(meta) = to_start {
                link.ask::<()>(Ask::Start { meta, message }).get().await?;
                link.watch(chat);
                return Ok(ActReply {
                    acted: Acted {
                        taken: Taken::Message,
                        returned: None,
                    },
                    problem: None,
                });
            }
            let action = Action::Submit { message, how };
            link.ask::<ActReply>(Ask::Act { chat, action }).get().await
        });
        there.sending = Some(cx.spawn(async move |this, cx| {
            let sent = sent.await;
            this.update(cx, |this, cx| this.sent(sent, cx)).ok();
        }));
    }

    fn sent(&mut self, sent: Result<ActReply>, cx: &mut Context<Self>) {
        let Some(there) = self.as_there_mut() else {
            return;
        };
        there.sending = None;
        let message = there.outbox.pop_front().map(|(message, _)| message);
        if sent.is_ok() {
            there.not_started = None;
        }
        let problem = match sent {
            Ok(reply) if reply.acted.taken != Taken::Nothing => None,
            Ok(reply) => Some(reply.problem.unwrap_or_else(|| "It was not taken.".into())),
            Err(error) => Some(format!("{error:#}")),
        };
        if let Some(problem) = problem {
            there.problem = Some(problem.into());
            if let Some(message) = message {
                self.give_back(message, false, cx);
            }
        }
        self.send_what_waits(cx);
        cx.notify();
    }
}

fn images_in(item: &Item) -> impl Iterator<Item = &str> {
    let (attached, made) = match &item.kind {
        ItemKind::UserMessage { attachments, .. } => (attachments.as_slice(), &[][..]),
        ItemKind::ToolCall { images, .. } => (&[][..], images.as_slice()),
        _ => (&[][..], &[][..]),
    };
    let attached = attached.iter().filter_map(|attachment| match attachment {
        Attachment::Image { file, .. } => Some(file.as_str()),
        Attachment::File { .. } | Attachment::Chat(_) => None,
    });
    let made = made.iter().filter_map(|image| match image {
        Image::Saved { file, .. } => Some(file.as_str()),
        Image::Inline { .. } => None,
    });
    attached.chain(made)
}

fn keep_image(folder: &Path, file: &str, bytes: &[u8]) -> Result<()> {
    let path = polar_core::store::image_in(folder, file).context("this is not an image's name")?;
    let whole = path.with_extension("part");
    std::fs::create_dir_all(folder)?;
    std::fs::write(&whole, bytes)?;
    std::fs::rename(whole, path)?;
    Ok(())
}
