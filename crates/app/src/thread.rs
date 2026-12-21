use gpui::{Context, EventEmitter, SharedString, Task};
use polar_core::runtime::SessionEvents;
use polar_core::{Response, ThreadRuntime, Update};

pub enum ThreadEvent {
    TranscriptChanged { updated: Vec<usize> },
    MetaChanged,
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
