use gpui::{AppContext, Context, EventEmitter, SharedString, Task};
use polar_core::runtime::SessionEvents;
use polar_core::{
    ChatState, Created, FollowUp, HarnessId, Message, Order, PermissionMode, Response, RunSettings,
    ThreadRuntime,
};
use polar_engine::{Action, Chat, Effect, Taken};

mod there;

pub use there::NOT_CONNECTED;

use crate::distant::Disk;
use there::There;

pub enum ThreadEvent {
    TranscriptChanged { updated: Vec<usize> },
    MetaChanged,
    Returned(Message),
    Stopped,
}

pub struct Thread {
    kind: Kind,
    _pump: Option<Task<()>>,
}

enum Kind {
    Here(Box<Chat>),
    There(Box<There>),
}

impl EventEmitter<ThreadEvent> for Thread {}

impl Thread {
    pub fn new(runtime: ThreadRuntime) -> Self {
        Self {
            kind: Kind::Here(Box::new(Chat::new(runtime))),
            _pump: None,
        }
    }

    pub fn state(&self) -> &ChatState {
        match &self.kind {
            Kind::Here(chat) => chat.state(),
            Kind::There(there) => there.state(),
        }
    }

    pub fn problem(&self) -> Option<SharedString> {
        match &self.kind {
            Kind::Here(chat) => chat.problem().map(|problem| problem.to_owned().into()),
            Kind::There(there) => there.problem(),
        }
    }

    pub fn disk(&self) -> Disk {
        match &self.kind {
            Kind::Here(_) => Disk::Here,
            Kind::There(there) => Disk::There(Box::new(there.place.clone())),
        }
    }

    pub fn run(&mut self, cx: &mut Context<Self>, run: &mut dyn FnMut(&mut Chat)) {
        self.with(cx, |chat| run(chat));
    }

    fn with<R>(&mut self, cx: &mut Context<Self>, run: impl FnOnce(&mut Chat) -> R) -> Option<R> {
        let before = self.problem();
        let Kind::Here(chat) = &mut self.kind else {
            return None;
        };
        let answer = run(chat);
        let effects = chat.take_effects();
        if !effects.is_empty() || self.problem() != before {
            cx.notify();
        }
        for effect in effects {
            match effect {
                Effect::Listen(events) => self.pump(events, cx),
                Effect::Make(order) => self.make_worktree(order, cx),
                Effect::MetaChanged => cx.emit(ThreadEvent::MetaChanged),
                Effect::TranscriptChanged { updated } => {
                    cx.emit(ThreadEvent::TranscriptChanged { updated });
                }
                Effect::Returned(message) => cx.emit(ThreadEvent::Returned(message)),
                Effect::Stopped => cx.emit(ThreadEvent::Stopped),
            }
        }
        Some(answer)
    }

    fn act(&mut self, action: Action, cx: &mut Context<Self>) -> Option<Message> {
        if let Kind::There(_) = self.kind {
            self.act_there(action, cx);
            return None;
        }
        self.with(cx, |chat| chat.act(action))?.returned
    }

    pub fn submit(&mut self, message: Message, how: FollowUp, cx: &mut Context<Self>) -> Taken {
        if let Kind::There(_) = self.kind {
            return self.submit_there(message, how, cx);
        }
        self.with(cx, |chat| chat.submit(message, how))
            .unwrap_or_default()
    }

    pub fn send(&mut self, message: impl Into<Message>, cx: &mut Context<Self>) -> bool {
        self.with(cx, |chat| chat.send(message)).unwrap_or(false)
    }

    pub fn send_queued(&mut self, id: &str, cx: &mut Context<Self>) {
        self.act(Action::SendQueued(id.to_owned()), cx);
    }

    pub fn edit_queued(&mut self, id: &str, cx: &mut Context<Self>) -> Option<Message> {
        self.act(Action::EditQueued(id.to_owned()), cx)
    }

    pub fn remove_queued(&mut self, id: &str, cx: &mut Context<Self>) {
        self.act(Action::RemoveQueued(id.to_owned()), cx);
    }

    pub fn rewind_to(&mut self, item_id: &str, cx: &mut Context<Self>) -> Option<Message> {
        self.act(Action::RewindTo(item_id.to_owned()), cx)
    }

    pub fn interrupt(&mut self, cx: &mut Context<Self>) {
        self.act(Action::Interrupt, cx);
    }

    pub fn stop_background(&mut self, id: &str, cx: &mut Context<Self>) {
        self.act(Action::StopBackground(id.to_owned()), cx);
    }

    pub fn permission_choices(&self) -> Vec<PermissionMode> {
        self.state().capabilities().permission_modes.to_vec()
    }

    pub fn select_permission_mode(&mut self, mode: PermissionMode, cx: &mut Context<Self>) {
        self.act(Action::SetPermissionMode(mode), cx);
    }

    pub fn switch(&mut self, harness: &HarnessId, settings: RunSettings, cx: &mut Context<Self>) {
        let harness = harness.clone();
        self.act(Action::Switch { harness, settings }, cx);
    }

    pub fn mark_seen(&mut self, cx: &mut Context<Self>) {
        self.act(Action::MarkSeen, cx);
    }

    pub fn respond(&mut self, request_id: &str, response: Response, cx: &mut Context<Self>) {
        let request = request_id.to_owned();
        self.act(Action::Respond { request, response }, cx);
    }

    pub fn delete(&mut self) -> anyhow::Result<()> {
        self._pump = None;
        match &mut self.kind {
            Kind::Here(chat) => chat.delete(),
            Kind::There(_) => Ok(()),
        }
    }

    fn make_worktree(&mut self, order: Order, cx: &mut Context<Self>) {
        let making = cx.background_spawn(async move { order.carry_out() });
        cx.spawn(async move |this, cx| {
            let mut made = Some(making.await);
            let left_over = this.update(cx, |this, cx| {
                let made: anyhow::Result<Created> = made.take()?;
                this.with(cx, |chat| chat.worktree_made(made))?
            });
            let left_over = match left_over {
                Ok(left_over) => left_over,
                Err(_) => made.and_then(|made| made.ok()).and_then(Created::left_over),
            };
            if let Some(worktree) = left_over {
                cx.background_spawn(async move { worktree.remove() })
                    .await
                    .ok();
            }
        })
        .detach();
    }

    pub fn end_session(&mut self) {
        if let Kind::Here(chat) = &mut self.kind {
            self._pump = None;
            chat.end_session();
        }
    }

    pub fn is_at_rest(&self) -> bool {
        match &self.kind {
            Kind::Here(chat) => chat.is_at_rest(),
            Kind::There(_) => false,
        }
    }

    fn pump(&mut self, events: SessionEvents, cx: &mut Context<Self>) {
        let SessionEvents {
            generation,
            receiver,
        } = events;
        self._pump = Some(cx.spawn(async move |this, cx| {
            while let Ok(event) = receiver.recv().await {
                let applied = this.update(cx, |this, cx| {
                    this.with(cx, |chat| chat.event(generation, event));
                });
                if applied.is_err() {
                    return;
                }
            }
            this.update(cx, |this, cx| {
                this.with(cx, |chat| chat.session_closed(generation));
            })
            .ok();
        }));
    }
}
