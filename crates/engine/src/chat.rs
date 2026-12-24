use anyhow::{Error, Result};
use polar_core::runtime::{Sent, SessionEvents};
use polar_core::{
    ChatState, Created, FollowUp, HarnessEvent, HarnessId, LeftAt, Message, Order, PermissionMode,
    Response, RunSettings, Snooze, ThreadId, ThreadRuntime, Update, Worktree,
};
use serde::{Deserialize, Serialize};

pub struct Chat {
    runtime: ThreadRuntime,
    problem: Option<String>,
    effects: Vec<Effect>,
    is_outdated: bool,
}

#[derive(Debug)]
pub enum Effect {
    Listen(SessionEvents),
    Make(Order),
    MetaChanged,
    TranscriptChanged { updated: Vec<usize> },
    Returned(Message),
    Stopped,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Taken {
    #[default]
    Nothing,
    Answer,
    Message,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Submit {
        message: Message,
        how: FollowUp,
    },
    SendQueued(String),
    EditQueued(String),
    RemoveQueued(String),
    RewindTo(String),
    Respond {
        request: String,
        response: Response,
    },
    Interrupt,
    StopBackground(String),
    SetPermissionMode(PermissionMode),
    Switch {
        harness: HarnessId,
        settings: RunSettings,
    },
    SetCompleted(bool),
    SetSnoozed(Option<Snooze>),
    MarkSeen,
    MarkUnread,
    Rename(String),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Acted {
    pub taken: Taken,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub returned: Option<Message>,
}

impl Chat {
    pub fn new(runtime: ThreadRuntime) -> Self {
        Self {
            runtime,
            problem: None,
            effects: Vec::new(),
            is_outdated: false,
        }
    }

    pub fn state(&self) -> &ChatState {
        self.runtime.state()
    }

    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    pub fn act(&mut self, action: Action) -> Acted {
        let mut acted = Acted::default();
        match action {
            Action::Submit { message, how } => acted.taken = self.submit(message, how),
            Action::SendQueued(id) => self.send_queued(&id),
            Action::EditQueued(id) => acted.returned = self.edit_queued(&id),
            Action::RemoveQueued(id) => self.remove_queued(&id),
            Action::RewindTo(item) => acted.returned = self.rewind_to(&item),
            Action::Respond { request, response } => {
                self.respond(&request, response);
            }
            Action::Interrupt => self.interrupt(),
            Action::StopBackground(id) => self.stop_background(&id),
            Action::SetPermissionMode(mode) => self.select_permission_mode(mode),
            Action::Switch { harness, settings } => self.switch(&harness, settings),
            Action::SetCompleted(completed) => self.set_completed(completed),
            Action::SetSnoozed(snoozed) => self.set_snoozed(snoozed),
            Action::MarkSeen => self.mark_seen(),
            Action::MarkUnread => self.mark_unread(),
            Action::Rename(title) => self.rename(&title),
        }
        acted
    }

    pub fn submit(&mut self, message: Message, how: FollowUp) -> Taken {
        let transcript = self.runtime.transcript();
        if let Some(question) = transcript.text_question() {
            let request_id = question.id.clone();
            let answered = !message.text.trim().is_empty()
                && self.respond(&request_id, Response::Answer(vec![message.text]));
            return match answered {
                true => Taken::Answer,
                false => Taken::Nothing,
            };
        }
        let taken = match transcript.is_turn_active() {
            true => {
                self.problem = None;
                let update = self.runtime.follow_up(message, how);
                self.updated(update)
            }
            false => self.send(message),
        };
        match taken {
            true => Taken::Message,
            false => Taken::Nothing,
        }
    }

    pub fn send(&mut self, message: impl Into<Message>) -> bool {
        self.problem = None;
        let sent = self.runtime.send(message);
        self.sent(sent)
    }

    pub fn receive(&mut self, message: Message) -> bool {
        self.problem = None;
        let sent = self.runtime.receive(message);
        self.sent(sent)
    }

    pub fn send_queued(&mut self, id: &str) {
        self.problem = None;
        let sent = self.runtime.send_queued(id);
        self.sent(sent);
    }

    pub fn edit_queued(&mut self, id: &str) -> Option<Message> {
        self.problem = None;
        match self.runtime.edit_queued(id) {
            Ok((update, message)) => {
                self.publish(update);
                Some(message)
            }
            Err(error) => {
                self.report(error);
                None
            }
        }
    }

    pub fn remove_queued(&mut self, id: &str) {
        self.problem = None;
        let update = self.runtime.remove_queued(id);
        self.updated(update);
    }

    pub fn rewind_to(&mut self, item_id: &str) -> Option<Message> {
        self.problem = None;
        match self.runtime.rewind_to(item_id) {
            Ok(rewound) => {
                self.publish(rewound.update);
                self.effects.push(Effect::Stopped);
                Some(rewound.message)
            }
            Err(error) => {
                self.report(error);
                None
            }
        }
    }

    pub fn respond(&mut self, request_id: &str, response: Response) -> bool {
        match self.runtime.respond(request_id, response) {
            Ok(update) => {
                self.publish_if_changed(update);
                true
            }
            Err(error) => {
                self.report(error);
                false
            }
        }
    }

    pub fn interrupt(&mut self) {
        match self.runtime.interrupt() {
            Ok(()) => {
                self.publish(Update::default());
                self.effects.push(Effect::Stopped);
            }
            Err(error) => self.report(error),
        }
    }

    pub fn stop_background(&mut self, id: &str) {
        if let Err(error) = self.runtime.stop_background(id) {
            self.report(error);
        }
    }

    pub fn select_permission_mode(&mut self, mode: PermissionMode) {
        let choices = self.runtime.capabilities().permission_modes;
        if mode == self.runtime.permission_mode() || !choices.contains(&mode) {
            return;
        }
        let update = self.runtime.set_permission_mode(mode);
        self.updated(update);
    }

    pub fn switch(&mut self, harness: &HarnessId, settings: RunSettings) {
        self.problem = None;
        let update = self.runtime.switch(harness, settings);
        self.updated(update);
    }

    pub fn set_completed(&mut self, completed: bool) {
        let update = self.runtime.set_completed(completed);
        self.publish_if_changed(update);
    }

    pub fn set_snoozed(&mut self, snoozed: Option<Snooze>) {
        let update = self.runtime.set_snoozed(snoozed);
        self.publish_if_changed(update);
    }

    pub fn set_left_at(&mut self, left_at: LeftAt) {
        let update = self.runtime.set_left_at(left_at);
        self.publish_if_changed(update);
    }

    pub fn is_at_rest(&self) -> bool {
        self.runtime.is_at_rest()
    }

    pub fn end_session(&mut self) {
        self.runtime.end_session();
    }

    pub fn harness_updated(&mut self, harness: &HarnessId) {
        if self.runtime.meta().harness == *harness {
            self.is_outdated = true;
            self.leave_old_version();
        }
    }

    fn leave_old_version(&mut self) {
        if self.is_outdated && self.runtime.is_at_rest() {
            self.is_outdated = false;
            self.runtime.end_session();
        }
    }

    pub fn mark_unread(&mut self) {
        let update = self.runtime.mark_unread();
        self.publish_if_changed(update);
    }

    pub fn mark_seen(&mut self) {
        let update = self.runtime.mark_seen();
        self.publish_if_changed(update);
    }

    pub fn set_reports_to(&mut self, receiver: &ThreadId) {
        let update = self.runtime.set_reports_to(receiver);
        self.publish_if_changed(update);
    }

    pub fn forget_report_to(&mut self, receiver: &ThreadId) {
        let update = self.runtime.forget_report_to(receiver);
        self.publish_if_changed(update);
    }

    pub fn reported_to(&mut self, receiver: &ThreadId) {
        let update = self.runtime.reported_to(receiver);
        self.publish_if_changed(update);
    }

    pub fn rename(&mut self, title: &str) {
        let update = self.runtime.rename(title);
        self.publish_if_changed(update);
    }

    pub fn retitle(&mut self, provisional: &str, title: &str) {
        match self.runtime.retitle(provisional, title) {
            Ok(false) => return,
            Ok(true) => {}
            Err(error) => self.problem = Some(format!("Could not save this chat: {error:#}")),
        }
        self.effects.push(Effect::MetaChanged);
    }

    pub fn delete(&mut self) -> Result<()> {
        self.effects.clear();
        self.runtime.delete()
    }

    pub fn event(&mut self, generation: u64, event: HarnessEvent) {
        let update = self.runtime.handle_event(generation, event);
        self.publish(update);
        self.send_next();
        self.leave_old_version();
    }

    pub fn session_closed(&mut self, generation: u64) {
        let update = self.runtime.session_closed(generation);
        self.publish(update);
        self.send_next();
        self.leave_old_version();
    }

    pub fn worktree_made(&mut self, made: Result<Created>) -> Option<Worktree> {
        let prepared = self.runtime.worktree_made(made);
        self.effects.extend(prepared.events.map(Effect::Listen));
        if prepared.problem.is_some() {
            self.problem = prepared.problem;
        }
        self.publish(prepared.update);
        self.effects.extend(prepared.returned.map(Effect::Returned));
        prepared.left_over
    }

    fn send_next(&mut self) {
        if let Some(sent) = self.runtime.send_next() {
            self.sent(sent);
        }
    }

    fn sent(&mut self, sent: Result<Sent>) -> bool {
        match sent {
            Ok(sent) => {
                self.effects.extend(sent.events.map(Effect::Listen));
                self.effects.extend(sent.worktree.map(Effect::Make));
                self.publish(sent.update);
                true
            }
            Err(error) => {
                self.report(error);
                false
            }
        }
    }

    fn updated(&mut self, update: Result<Update>) -> bool {
        match update {
            Ok(update) => {
                self.publish(update);
                true
            }
            Err(error) => {
                self.report(error);
                false
            }
        }
    }

    fn publish_if_changed(&mut self, update: Update) {
        if update.meta_changed {
            self.publish(update);
        }
    }

    fn publish(&mut self, update: Update) {
        if update.problem.is_some() {
            self.problem = update.problem;
        }
        if let Some(error) = update.save_error {
            self.problem = Some(format!("Could not save this chat: {error:#}"));
        }
        if update.meta_changed {
            self.effects.push(Effect::MetaChanged);
        }
        self.effects.push(Effect::TranscriptChanged {
            updated: update.change.updated,
        });
    }

    fn report(&mut self, error: Error) {
        self.problem = Some(format!("{error:#}"));
    }
}
