//! The in-memory state of one conversation, built by applying harness events.

use crate::event::{HarnessEvent, Item, ItemKind, PermissionRequest};

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Transcript {
    items: Vec<Item>,
    turn_active: bool,
    pending_permission: Option<PermissionRequest>,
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

    pub fn pending_permission(&self) -> Option<&PermissionRequest> {
        self.pending_permission.as_ref()
    }

    /// Records what the user sent. Harnesses do not echo it back.
    pub fn push_user_message(&mut self, text: impl Into<String>) -> Item {
        let item = Item {
            id: new_item_id(),
            kind: ItemKind::UserMessage { text: text.into() },
        };
        self.items.push(item.clone());
        item
    }

    /// Applies one event. Returns the item to save when the event finished one.
    pub fn apply(&mut self, event: HarnessEvent) -> Option<Item> {
        match event {
            HarnessEvent::SessionStarted { .. } => None,
            HarnessEvent::TurnStarted => {
                self.turn_active = true;
                None
            }
            HarnessEvent::ItemStarted { item } => {
                self.upsert(item);
                None
            }
            HarnessEvent::TextDelta { item_id, delta } => {
                self.append_text(item_id, &delta);
                None
            }
            HarnessEvent::ItemCompleted { item } => {
                self.upsert(item.clone());
                Some(item)
            }
            HarnessEvent::PermissionRequested { request } => {
                self.pending_permission = Some(request);
                None
            }
            HarnessEvent::TurnCompleted => {
                self.end_turn();
                None
            }
            HarnessEvent::Error { message } => {
                self.end_turn();
                let item = Item {
                    id: new_item_id(),
                    kind: ItemKind::Error { message },
                };
                self.items.push(item.clone());
                Some(item)
            }
        }
    }

    fn end_turn(&mut self) {
        self.turn_active = false;
        self.pending_permission = None;
    }

    fn upsert(&mut self, item: Item) {
        match self
            .items
            .iter_mut()
            .rev()
            .find(|existing| existing.id == item.id)
        {
            Some(existing) => *existing = item,
            None => self.items.push(item),
        }
    }

    fn append_text(&mut self, item_id: String, delta: &str) {
        let existing = self.items.iter_mut().rev().find(|item| item.id == item_id);
        match existing {
            Some(Item {
                kind: ItemKind::AssistantMessage { text },
                ..
            }) => text.push_str(delta),
            // A delta for something that is not an assistant message has
            // nowhere to go; the item's final form arrives with ItemCompleted.
            Some(_) => {}
            // Some harnesses stream text without announcing the item first.
            None => self.items.push(Item {
                id: item_id,
                kind: ItemKind::AssistantMessage {
                    text: delta.to_owned(),
                },
            }),
        }
    }
}

fn new_item_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::ToolStatus;

    fn assistant(id: &str, text: &str) -> Item {
        Item {
            id: id.into(),
            kind: ItemKind::AssistantMessage { text: text.into() },
        }
    }

    #[test]
    fn streams_text_then_completes_the_item() {
        let mut transcript = Transcript::default();
        transcript.push_user_message("hi");

        assert_eq!(transcript.apply(HarnessEvent::TurnStarted), None);
        assert!(transcript.is_turn_active());

        transcript.apply(HarnessEvent::ItemStarted {
            item: assistant("a1", ""),
        });
        for delta in ["Hel", "lo"] {
            let saved = transcript.apply(HarnessEvent::TextDelta {
                item_id: "a1".into(),
                delta: delta.into(),
            });
            assert_eq!(saved, None, "streaming text is not saved until complete");
        }
        assert_eq!(transcript.items()[1], assistant("a1", "Hello"));

        let saved = transcript.apply(HarnessEvent::ItemCompleted {
            item: assistant("a1", "Hello!"),
        });
        assert_eq!(saved, Some(assistant("a1", "Hello!")));
        assert_eq!(
            transcript.items().len(),
            2,
            "completion replaces, not appends"
        );
        assert_eq!(transcript.items()[1], assistant("a1", "Hello!"));

        transcript.apply(HarnessEvent::TurnCompleted);
        assert!(!transcript.is_turn_active());
    }

    #[test]
    fn text_delta_without_item_started_creates_the_message() {
        let mut transcript = Transcript::default();
        transcript.apply(HarnessEvent::TextDelta {
            item_id: "a1".into(),
            delta: "Hi".into(),
        });
        assert_eq!(transcript.items(), [assistant("a1", "Hi")]);
    }

    #[test]
    fn tool_call_updates_in_place() {
        let running = Item {
            id: "t1".into(),
            kind: ItemKind::ToolCall {
                name: "Read".into(),
                input: "Cargo.toml".into(),
                output: None,
                status: ToolStatus::Running,
            },
        };
        let done = Item {
            id: "t1".into(),
            kind: ItemKind::ToolCall {
                name: "Read".into(),
                input: "Cargo.toml".into(),
                output: Some("[workspace]".into()),
                status: ToolStatus::Succeeded,
            },
        };

        let mut transcript = Transcript::default();
        transcript.apply(HarnessEvent::ItemStarted { item: running });
        let saved = transcript.apply(HarnessEvent::ItemCompleted { item: done.clone() });

        assert_eq!(saved, Some(done.clone()));
        assert_eq!(transcript.items(), [done]);
    }

    #[test]
    fn error_ends_the_turn_and_is_kept() {
        let mut transcript = Transcript::default();
        transcript.apply(HarnessEvent::TurnStarted);
        transcript.apply(HarnessEvent::PermissionRequested {
            request: PermissionRequest {
                request_id: "r1".into(),
                tool_name: "Bash".into(),
                summary: "ls".into(),
            },
        });
        assert!(transcript.pending_permission().is_some());

        let saved = transcript.apply(HarnessEvent::Error {
            message: "harness exited".into(),
        });

        assert!(!transcript.is_turn_active());
        assert!(transcript.pending_permission().is_none());
        let saved = saved.expect("errors are saved");
        assert_eq!(
            saved.kind,
            ItemKind::Error {
                message: "harness exited".into()
            }
        );
        assert_eq!(transcript.items(), [saved]);
    }
}
