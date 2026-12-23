use gpui::{AppContext, Context, EventEmitter, SharedString, Task};
use polar_core::runtime::{Sent, SessionEvents};
use polar_core::{
    Created, FollowUp, HarnessId, LeftAt, Message, Order, PermissionMode, Response, RunSettings,
    Snooze, ThreadId, ThreadRuntime, Update, Worktree,
};

pub enum ThreadEvent {
    TranscriptChanged { updated: Vec<usize> },
    MetaChanged,
    Returned(Message),
    Stopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Taken {
    Nothing,
    Answer,
    Message,
}

pub struct Thread {
    runtime: ThreadRuntime,
    problem: Option<SharedString>,
    _pump: Option<Task<()>>,
}

impl EventEmitter<ThreadEvent> for Thread {}

impl Thread {
    pub fn new(runtime: ThreadRuntime) -> Self {
        Self {
            runtime,
            problem: None,
            _pump: None,
        }
    }

    pub fn runtime(&self) -> &ThreadRuntime {
        &self.runtime
    }

    pub fn problem(&self) -> Option<SharedString> {
        self.problem.clone()
    }

    pub fn submit(&mut self, message: Message, how: FollowUp, cx: &mut Context<Self>) -> Taken {
        let transcript = self.runtime.transcript();
        if let Some(question) = transcript.text_question() {
            let request_id = question.id.clone();
            let answered = !message.text.trim().is_empty()
                && self.respond(&request_id, Response::Answer(vec![message.text]), cx);
            return match answered {
                true => Taken::Answer,
                false => Taken::Nothing,
            };
        }
        let taken = match transcript.is_turn_active() {
            true => self.follow_up(message, how, cx),
            false => self.send(message, cx),
        };
        match taken {
            true => Taken::Message,
            false => Taken::Nothing,
        }
    }

    fn follow_up(&mut self, message: Message, how: FollowUp, cx: &mut Context<Self>) -> bool {
        self.problem = None;
        match self.runtime.follow_up(message, how) {
            Ok(update) => {
                self.publish(update, cx);
                true
            }
            Err(error) => {
                self.report(error, cx);
                false
            }
        }
    }

    pub fn send_queued(&mut self, id: &str, cx: &mut Context<Self>) {
        self.problem = None;
        let sent = self.runtime.send_queued(id);
        self.sent(sent, cx);
    }

    pub fn edit_queued(&mut self, id: &str, cx: &mut Context<Self>) -> Option<Message> {
        self.problem = None;
        match self.runtime.edit_queued(id) {
            Ok((update, message)) => {
                self.publish(update, cx);
                Some(message)
            }
            Err(error) => {
                self.report(error, cx);
                None
            }
        }
    }

    pub fn remove_queued(&mut self, id: &str, cx: &mut Context<Self>) {
        self.problem = None;
        match self.runtime.remove_queued(id) {
            Ok(update) => self.publish(update, cx),
            Err(error) => self.report(error, cx),
        }
    }

    fn send_next(&mut self, cx: &mut Context<Self>) {
        if let Some(sent) = self.runtime.send_next() {
            self.sent(sent, cx);
        }
    }

    pub fn send(&mut self, message: impl Into<Message>, cx: &mut Context<Self>) -> bool {
        self.problem = None;
        let sent = self.runtime.send(message);
        self.sent(sent, cx)
    }

    pub fn receive(&mut self, message: Message, cx: &mut Context<Self>) -> bool {
        self.problem = None;
        let sent = self.runtime.receive(message);
        self.sent(sent, cx)
    }

    fn sent(&mut self, sent: anyhow::Result<Sent>, cx: &mut Context<Self>) -> bool {
        match sent {
            Ok(sent) => {
                if let Some(events) = sent.events {
                    self.pump(events, cx);
                }
                if let Some(order) = sent.worktree {
                    self.make_worktree(order, cx);
                }
                self.publish(sent.update, cx);
                true
            }
            Err(error) => {
                self.report(error, cx);
                false
            }
        }
    }

    fn make_worktree(&mut self, order: Order, cx: &mut Context<Self>) {
        let making = cx.background_spawn(async move { order.carry_out() });
        cx.spawn(async move |this, cx| {
            let mut made = Some(making.await);
            let left_over = this.update(cx, |this, cx| {
                let made = made.take()?;
                this.worktree_made(made, cx)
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

    fn worktree_made(
        &mut self,
        made: anyhow::Result<Created>,
        cx: &mut Context<Self>,
    ) -> Option<Worktree> {
        let prepared = self.runtime.worktree_made(made);
        if let Some(events) = prepared.events {
            self.pump(events, cx);
        }
        if let Some(problem) = prepared.problem {
            self.problem = Some(problem.into());
        }
        self.publish(prepared.update, cx);
        if let Some(message) = prepared.returned {
            cx.emit(ThreadEvent::Returned(message));
        }
        prepared.left_over
    }

    pub fn rewind_to(&mut self, item_id: &str, cx: &mut Context<Self>) -> Option<Message> {
        self.problem = None;
        match self.runtime.rewind_to(item_id) {
            Ok(rewound) => {
                self.publish(rewound.update, cx);
                cx.emit(ThreadEvent::Stopped);
                Some(rewound.message)
            }
            Err(error) => {
                self.report(error, cx);
                None
            }
        }
    }

    pub fn retitle(&mut self, provisional: &str, title: &str, cx: &mut Context<Self>) {
        match self.runtime.retitle(provisional, title) {
            Ok(false) => return,
            Ok(true) => {}
            Err(error) => {
                self.problem = Some(format!("Could not save this chat: {error:#}").into());
            }
        }
        cx.emit(ThreadEvent::MetaChanged);
        cx.notify();
    }

    pub fn interrupt(&mut self, cx: &mut Context<Self>) {
        match self.runtime.interrupt() {
            Ok(()) => cx.emit(ThreadEvent::Stopped),
            Err(error) => self.report(error, cx),
        }
        cx.notify();
    }

    pub fn stop_background(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Err(error) = self.runtime.stop_background(id) {
            self.report(error, cx);
        }
    }

    pub fn permission_choices(&self) -> Vec<PermissionMode> {
        self.runtime.capabilities().permission_modes.to_vec()
    }

    pub fn select_permission_mode(&mut self, mode: PermissionMode, cx: &mut Context<Self>) {
        if mode == self.runtime.permission_mode() || !self.permission_choices().contains(&mode) {
            return;
        }
        match self.runtime.set_permission_mode(mode) {
            Ok(update) => self.publish(update, cx),
            Err(error) => self.report(error, cx),
        }
    }

    pub fn switch(&mut self, harness: &HarnessId, settings: RunSettings, cx: &mut Context<Self>) {
        self.problem = None;
        match self.runtime.switch(harness, settings) {
            Ok(update) => self.publish(update, cx),
            Err(error) => self.report(error, cx),
        }
    }

    pub fn set_completed(&mut self, completed: bool, cx: &mut Context<Self>) {
        let update = self.runtime.set_completed(completed);
        self.publish_if_changed(update, cx);
    }

    pub fn set_snoozed(&mut self, snoozed: Option<Snooze>, cx: &mut Context<Self>) {
        let update = self.runtime.set_snoozed(snoozed);
        self.publish_if_changed(update, cx);
    }

    pub fn set_left_at(&mut self, left_at: LeftAt, cx: &mut Context<Self>) {
        let update = self.runtime.set_left_at(left_at);
        self.publish_if_changed(update, cx);
    }

    pub fn end_session(&mut self) {
        self._pump = None;
        self.runtime.end_session();
    }

    pub fn mark_seen(&mut self, cx: &mut Context<Self>) {
        let update = self.runtime.mark_seen();
        self.publish_if_changed(update, cx);
    }

    pub fn set_reports_to(&mut self, receiver: &ThreadId, cx: &mut Context<Self>) {
        let update = self.runtime.set_reports_to(receiver);
        self.publish_if_changed(update, cx);
    }

    pub fn forget_report_to(&mut self, receiver: &ThreadId, cx: &mut Context<Self>) {
        let update = self.runtime.forget_report_to(receiver);
        self.publish_if_changed(update, cx);
    }

    pub fn reported_to(&mut self, receiver: &ThreadId, cx: &mut Context<Self>) {
        let update = self.runtime.reported_to(receiver);
        self.publish_if_changed(update, cx);
    }

    pub fn rename(&mut self, title: &str, cx: &mut Context<Self>) {
        let update = self.runtime.rename(title);
        self.publish_if_changed(update, cx);
    }

    pub fn delete(&mut self) -> anyhow::Result<()> {
        self._pump = None;
        self.runtime.delete()
    }

    pub fn respond(
        &mut self,
        request_id: &str,
        response: Response,
        cx: &mut Context<Self>,
    ) -> bool {
        match self.runtime.respond(request_id, response) {
            Ok(update) => {
                if update.meta_changed {
                    self.publish(update, cx);
                }
                true
            }
            Err(error) => {
                self.report(error, cx);
                false
            }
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
                    let update = this.runtime.handle_event(generation, event);
                    this.publish(update, cx);
                    this.send_next(cx);
                });
                if applied.is_err() {
                    return;
                }
            }
            this.update(cx, |this, cx| {
                let update = this.runtime.session_closed(generation);
                this.publish(update, cx);
                this.send_next(cx);
            })
            .ok();
        }));
    }

    fn publish_if_changed(&mut self, update: Update, cx: &mut Context<Self>) {
        if update.meta_changed {
            self.publish(update, cx);
        }
    }

    fn publish(&mut self, update: Update, cx: &mut Context<Self>) {
        if let Some(problem) = update.problem {
            self.problem = Some(problem.into());
        }
        if let Some(error) = update.save_error {
            self.problem = Some(format!("Could not save this chat: {error:#}").into());
        }
        if update.meta_changed {
            cx.emit(ThreadEvent::MetaChanged);
        }
        cx.emit(ThreadEvent::TranscriptChanged {
            updated: update.change.updated,
        });
        cx.notify();
    }

    fn report(&mut self, error: anyhow::Error, cx: &mut Context<Self>) {
        self.problem = Some(format!("{error:#}").into());
        cx.notify();
    }
}
