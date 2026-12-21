//! The in-memory state of one conversation, built by applying harness events.

use crate::event::{HarnessEvent, Item, ItemKind, Request, RequestKind, ToolStatus, TurnOutcome};

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Transcript {
    items: Vec<Item>,
    /// Ids of items that have started and not completed, in start order.
    open: Vec<String>,
    turn_active: bool,
    requests: Vec<Request>,
}

/// What one event did to a transcript.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Change {
    /// Items whose final form is now known, in order. These are what to save.
    pub finished: Vec<Item>,
    /// How many items there were before. Items at or past this index are new.
    pub len_before: usize,
    /// Indexes of earlier items whose content changed.
    pub updated: Vec<usize>,
}

impl Change {
    fn touch(&mut self, index: usize) {
        if index < self.len_before && !self.updated.contains(&index) {
            self.updated.push(index);
        }
    }
}

impl Transcript {
    /// Rebuilds a transcript from items loaded from disk.
    pub fn from_items(items: Vec<Item>) -> Self {
        Self {
            items,
            ..Self::default()
        }
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn is_turn_active(&self) -> bool {
        self.turn_active
    }

    /// Requests the harness is waiting on, oldest first.
    pub fn requests(&self) -> &[Request] {
        &self.requests
    }

    /// The open request about this item, if there is one.
    pub fn request_for_item(&self, item_id: &str) -> Option<&Request> {
        self.requests
            .iter()
            .find(|request| request.item_id.as_deref() == Some(item_id))
    }

    /// The oldest open question that takes any text as its answer.
    pub fn text_question(&self) -> Option<&Request> {
        self.requests.iter().find(|request| {
            matches!(&request.kind, RequestKind::Question { choices, .. } if choices.is_empty())
        })
    }

    /// Records what the user sent and marks the turn as running. Harnesses do
    /// not echo the message back, and the turn counts as running from here,
    /// not from the harness's `TurnStarted`, so there is no gap in which a
    /// second message could be sent.
    pub fn push_user_message(&mut self, text: impl Into<String>) -> Item {
        let item = Item {
            id: new_item_id(),
            kind: ItemKind::UserMessage { text: text.into() },
        };
        self.items.push(item.clone());
        self.turn_active = true;
        item
    }

    pub fn apply(&mut self, event: HarnessEvent) -> Change {
        let mut change = Change {
            len_before: self.items.len(),
            ..Change::default()
        };
        match event {
            HarnessEvent::SessionUpdated { .. } | HarnessEvent::PermissionModeChanged { .. } => {}
            HarnessEvent::TurnStarted => self.turn_active = true,
            HarnessEvent::ItemStarted { item } => {
                if !self.open.contains(&item.id) {
                    self.open.push(item.id.clone());
                }
                change.touch(self.upsert(item));
            }
            HarnessEvent::TextDelta { item_id, delta } => {
                if let Some(index) = self.append_text(item_id, &delta) {
                    change.touch(index);
                }
            }
            HarnessEvent::ItemCompleted { item } => {
                self.open.retain(|id| *id != item.id);
                change.touch(self.upsert(item.clone()));
                change.finished.push(item);
            }
            HarnessEvent::RequestOpened { request } => {
                self.touch_request_item(&request, &mut change);
                self.requests.push(request);
            }
            HarnessEvent::RequestResolved { request_id } => {
                if let Some(position) = self.requests.iter().position(|r| r.id == request_id) {
                    let request = self.requests.remove(position);
                    self.touch_request_item(&request, &mut change);
                }
            }
            HarnessEvent::TurnEnded { outcome } => self.end_turn(outcome, &mut change),
        }
        change
    }

    /// Closes everything the turn left unfinished, so that what the user saw
    /// is what gets saved.
    fn end_turn(&mut self, outcome: TurnOutcome, change: &mut Change) {
        self.turn_active = false;
        for request in std::mem::take(&mut self.requests) {
            self.touch_request_item(&request, change);
        }
        for id in std::mem::take(&mut self.open) {
            let Some(index) = self.index_of(&id) else {
                continue;
            };
            let item = &mut self.items[index];
            if let ItemKind::ToolCall { status, .. } = &mut item.kind
                && *status == ToolStatus::Running
            {
                *status = ToolStatus::Cancelled;
            }
            change.touch(index);
            // A message that never received any text is not worth keeping.
            if item.kind.streaming_text() != Some("") {
                change.finished.push(item.clone());
            }
        }
        if let TurnOutcome::Failed { message } = outcome {
            let item = Item {
                id: new_item_id(),
                kind: ItemKind::Error { message },
            };
            self.items.push(item.clone());
            change.finished.push(item);
        }
    }

    fn touch_request_item(&self, request: &Request, change: &mut Change) {
        if let Some(index) = request.item_id.as_deref().and_then(|id| self.index_of(id)) {
            change.touch(index);
        }
    }

    fn index_of(&self, id: &str) -> Option<usize> {
        self.items.iter().rposition(|item| item.id == id)
    }

    /// Replaces the item with this id, or adds it. Returns its index.
    fn upsert(&mut self, item: Item) -> usize {
        match self.index_of(&item.id) {
            Some(index) => {
                self.items[index] = item;
                index
            }
            None => {
                self.items.push(item);
                self.items.len() - 1
            }
        }
    }

    /// Returns the index of the item the text went to.
    fn append_text(&mut self, item_id: String, delta: &str) -> Option<usize> {
        match self.index_of(&item_id) {
            Some(index) => {
                // A delta for a kind that does not stream has nowhere to go;
                // that item's final form arrives with ItemCompleted.
                let text = self.items[index].kind.streaming_text_mut()?;
                text.push_str(delta);
                Some(index)
            }
            // Tolerate a harness that streams text without announcing the
            // item first, so the text is not lost.
            None => {
                self.open.push(item_id.clone());
                self.items.push(Item {
                    id: item_id,
                    kind: ItemKind::AssistantMessage {
                        text: delta.to_owned(),
                    },
                });
                Some(self.items.len() - 1)
            }
        }
    }
}

fn new_item_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::Decision;

    fn assistant(id: &str, text: &str) -> Item {
        Item {
            id: id.into(),
            kind: ItemKind::AssistantMessage { text: text.into() },
        }
    }

    fn tool(id: &str, status: ToolStatus) -> Item {
        Item {
            id: id.into(),
            kind: ItemKind::ToolCall {
                name: "Read".into(),
                input: "Cargo.toml".into(),
                output: None,
                status,
                changes: Vec::new(),
                images: Vec::new(),
            },
        }
    }

    fn delta(id: &str, text: &str) -> HarnessEvent {
        HarnessEvent::TextDelta {
            item_id: id.into(),
            delta: text.into(),
        }
    }

    fn approval(id: &str, item_id: &str) -> Request {
        Request {
            id: id.into(),
            item_id: Some(item_id.into()),
            kind: RequestKind::Approval {
                title: "Read".into(),
                detail: "Cargo.toml".into(),
                options: vec![Decision::Accept, Decision::Decline],
            },
        }
    }

    fn ended(outcome: TurnOutcome) -> HarnessEvent {
        HarnessEvent::TurnEnded { outcome }
    }

    #[test]
    fn streams_text_then_completes_the_item() {
        let mut transcript = Transcript::default();
        assert!(!transcript.is_turn_active());
        transcript.push_user_message("hi");
        assert!(
            transcript.is_turn_active(),
            "running as soon as the user sends"
        );

        transcript.apply(HarnessEvent::TurnStarted);
        assert!(transcript.is_turn_active());

        let started = transcript.apply(HarnessEvent::ItemStarted {
            item: assistant("a1", ""),
        });
        assert_eq!(started.len_before, 1, "the new row starts at index 1");
        assert!(started.updated.is_empty() && started.finished.is_empty());

        for text in ["Hel", "lo"] {
            let streamed = transcript.apply(delta("a1", text));
            assert!(streamed.finished.is_empty(), "streaming text is not saved");
            assert_eq!(streamed.updated, [1], "the existing row changed");
        }
        assert_eq!(transcript.items()[1], assistant("a1", "Hello"));

        let completed = transcript.apply(HarnessEvent::ItemCompleted {
            item: assistant("a1", "Hello!"),
        });
        assert_eq!(completed.finished, [assistant("a1", "Hello!")]);
        assert_eq!(transcript.items().len(), 2, "completion replaces the row");

        let end = transcript.apply(ended(TurnOutcome::Completed));
        assert!(!transcript.is_turn_active());
        assert!(end.finished.is_empty(), "nothing was left unfinished");
    }

    #[test]
    fn reasoning_streams_like_a_message() {
        let mut transcript = Transcript::default();
        transcript.apply(HarnessEvent::ItemStarted {
            item: Item {
                id: "r1".into(),
                kind: ItemKind::Reasoning {
                    text: String::new(),
                },
            },
        });
        transcript.apply(delta("r1", "Considering"));
        assert_eq!(
            transcript.items()[0].kind,
            ItemKind::Reasoning {
                text: "Considering".into()
            }
        );
    }

    #[test]
    fn text_delta_without_item_started_creates_the_message() {
        let mut transcript = Transcript::default();
        transcript.apply(delta("a1", "Hi"));
        assert_eq!(transcript.items(), [assistant("a1", "Hi")]);
    }

    #[test]
    fn a_delta_for_a_tool_call_is_ignored() {
        let mut transcript = Transcript::default();
        transcript.apply(HarnessEvent::ItemStarted {
            item: tool("t1", ToolStatus::Running),
        });
        let change = transcript.apply(delta("t1", "stray"));
        assert!(change.updated.is_empty());
        assert_eq!(transcript.items(), [tool("t1", ToolStatus::Running)]);
    }

    #[test]
    fn an_interrupted_turn_keeps_what_was_streamed() {
        let mut transcript = Transcript::default();
        transcript.apply(HarnessEvent::TurnStarted);
        transcript.apply(HarnessEvent::ItemStarted {
            item: assistant("a1", ""),
        });
        transcript.apply(delta("a1", "Half an ans"));
        transcript.apply(HarnessEvent::ItemStarted {
            item: tool("t1", ToolStatus::Running),
        });
        transcript.apply(HarnessEvent::ItemStarted {
            item: assistant("a2", ""),
        });

        let end = transcript.apply(ended(TurnOutcome::Interrupted));

        assert!(!transcript.is_turn_active());
        assert_eq!(
            end.finished,
            [
                assistant("a1", "Half an ans"),
                tool("t1", ToolStatus::Cancelled)
            ],
            "partial text and the cancelled tool are saved; the empty message is not"
        );
        assert_eq!(end.updated, [0, 1, 2]);
        assert_eq!(transcript.items()[1], tool("t1", ToolStatus::Cancelled));
    }

    #[test]
    fn a_failed_turn_adds_an_error_after_what_was_streamed() {
        let mut transcript = Transcript::default();
        transcript.apply(HarnessEvent::TurnStarted);
        transcript.apply(delta("a1", "Partial"));

        let end = transcript.apply(ended(TurnOutcome::Failed {
            message: "harness exited".into(),
        }));

        assert!(!transcript.is_turn_active());
        assert_eq!(end.finished.len(), 2);
        assert_eq!(end.finished[0], assistant("a1", "Partial"));
        assert_eq!(
            end.finished[1].kind,
            ItemKind::Error {
                message: "harness exited".into()
            }
        );
        assert_eq!(transcript.items(), end.finished);
    }

    #[test]
    fn requests_open_and_resolve() {
        let mut transcript = Transcript::default();
        transcript.apply(HarnessEvent::TurnStarted);
        transcript.apply(HarnessEvent::ItemStarted {
            item: tool("t1", ToolStatus::Running),
        });

        let opened = transcript.apply(HarnessEvent::RequestOpened {
            request: approval("r1", "t1"),
        });
        assert_eq!(opened.updated, [0], "the tool call's row is affected");
        assert_eq!(transcript.requests(), [approval("r1", "t1")]);
        assert_eq!(
            transcript.request_for_item("t1"),
            Some(&approval("r1", "t1"))
        );
        assert_eq!(transcript.request_for_item("other"), None);

        let resolved = transcript.apply(HarnessEvent::RequestResolved {
            request_id: "r1".into(),
        });
        assert_eq!(resolved.updated, [0]);
        assert!(transcript.requests().is_empty());

        // Resolving something that is not open changes nothing.
        let again = transcript.apply(HarnessEvent::RequestResolved {
            request_id: "r1".into(),
        });
        assert_eq!(again.updated, Vec::<usize>::new());
    }

    #[test]
    fn only_a_question_without_choices_takes_typed_text() {
        let question = |id: &str, choices: &[&str]| HarnessEvent::RequestOpened {
            request: Request {
                id: id.into(),
                item_id: None,
                kind: RequestKind::Question {
                    prompt: "Which?".into(),
                    choices: choices.iter().map(|choice| choice.to_string()).collect(),
                },
            },
        };
        let mut transcript = Transcript::default();
        transcript.apply(HarnessEvent::TurnStarted);
        transcript.apply(HarnessEvent::RequestOpened {
            request: approval("r1", "t1"),
        });
        transcript.apply(question("q1", &["a", "b"]));
        assert_eq!(transcript.text_question(), None);

        transcript.apply(question("q2", &[]));
        transcript.apply(question("q3", &[]));
        assert_eq!(
            transcript
                .text_question()
                .map(|request| request.id.as_str()),
            Some("q2"),
            "the oldest one is answered first"
        );
    }

    #[test]
    fn ending_a_turn_clears_open_requests() {
        let mut transcript = Transcript::default();
        transcript.apply(HarnessEvent::TurnStarted);
        transcript.apply(HarnessEvent::ItemStarted {
            item: tool("t1", ToolStatus::Running),
        });
        transcript.apply(HarnessEvent::RequestOpened {
            request: approval("r1", "t1"),
        });

        transcript.apply(ended(TurnOutcome::Interrupted));

        assert!(transcript.requests().is_empty());
    }
}
