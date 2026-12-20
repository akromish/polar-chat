//! A thread as a GPUI entity. It wraps the headless [`ThreadRuntime`], reads
//! its session's events, and announces what changed. It draws nothing; see
//! `thread_view` for that.

use gpui::{Context, EventEmitter, SharedString, Task};
use polar_core::runtime::SessionEvents;
use polar_core::{Response, ThreadRuntime, Update};

pub enum ThreadEvent {
    /// Items were added or changed. `updated` lists earlier items whose
    /// content changed; anything past the count a view already knows is new.
    TranscriptChanged { updated: Vec<usize> },
    /// The title, session reference or timestamps changed.
    MetaChanged,
}

pub struct Thread {
    runtime: ThreadRuntime,
    /// The most recent thing that went wrong, for display.
    problem: Option<SharedString>,
    /// Reads the current session's events. Replacing it stops the old one.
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

    /// Handles text the user submitted from the composer. If the harness is
    /// waiting on a typed answer, the text answers it; otherwise it starts a
    /// turn. Returns whether the text was taken, so the composer knows to
    /// clear itself. Text submitted while a turn is running is not taken.
    pub fn submit(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        let transcript = self.runtime.transcript();
        if let Some(question) = transcript.text_question() {
            let request_id = question.id.clone();
            return self.respond(&request_id, Response::Answer(text.to_owned()), cx);
        }
        if transcript.is_turn_active() {
            return false;
        }
        self.send(text, cx)
    }

    /// Starts a turn. Returns whether the message was sent.
    pub fn send(&mut self, text: &str, cx: &mut Context<Self>) -> bool {
        self.problem = None;
        match self.runtime.send(text) {
            Ok(sent) => {
                if let Some(events) = sent.events {
                    self.pump(events, cx);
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

    pub fn interrupt(&mut self, cx: &mut Context<Self>) {
        if let Err(error) = self.runtime.interrupt() {
            self.report(error, cx);
        }
    }

    /// Steps to the next permission mode, as a click on the mode control
    /// does. The change applies at once if a session is running.
    pub fn cycle_permission_mode(&mut self, cx: &mut Context<Self>) {
        let supported = self.runtime.capabilities().permission_modes;
        let next = self.runtime.permission_mode().next_in(supported);
        if next == self.runtime.permission_mode() {
            return;
        }
        match self.runtime.set_permission_mode(next) {
            Ok(update) => self.publish(update, cx),
            Err(error) => self.report(error, cx),
        }
    }

    /// Answers a request. Returns whether the answer was delivered.
    pub fn respond(
        &mut self,
        request_id: &str,
        response: Response,
        cx: &mut Context<Self>,
    ) -> bool {
        match self.runtime.respond(request_id, response) {
            Ok(()) => true,
            Err(error) => {
                self.report(error, cx);
                false
            }
        }
    }

    /// Feeds a session's events to the runtime for as long as it lives.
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
                });
                if applied.is_err() {
                    return;
                }
            }
            this.update(cx, |this, cx| {
                let update = this.runtime.session_closed(generation);
                this.publish(update, cx);
            })
            .ok();
        }));
    }

    fn publish(&mut self, update: Update, cx: &mut Context<Self>) {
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
