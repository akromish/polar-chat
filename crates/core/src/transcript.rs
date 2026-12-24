use crate::chats::Origin;
use crate::event::{
    Attachment, HarnessEvent, Item, ItemKind, Request, RequestKind, SessionRef, ToolStatus,
    TurnOutcome,
};
use crate::harness::HarnessId;
use crate::plan::PlanStep;

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Transcript {
    items: Vec<Item>,
    open: Vec<String>,
    turn_active: bool,
    requests: Vec<Request>,
    plan: Vec<PlanStep>,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Change {
    pub finished: Vec<Item>,
    pub len_before: usize,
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

    pub fn is_open(&self, item_id: &str) -> bool {
        self.open.iter().any(|open| open == item_id)
    }

    pub(crate) fn open_ids(&self) -> &[String] {
        &self.open
    }

    pub(crate) fn items_mut(&mut self) -> &mut Vec<Item> {
        &mut self.items
    }

    pub(crate) fn stand(
        &mut self,
        open: Vec<String>,
        turn_active: bool,
        requests: Vec<Request>,
        plan: Vec<PlanStep>,
    ) {
        self.open = open;
        self.turn_active = turn_active;
        self.requests = requests;
        self.plan = plan;
    }

    pub fn requests(&self) -> &[Request] {
        &self.requests
    }

    pub fn plan(&self) -> &[PlanStep] {
        &self.plan
    }

    pub fn request_for_item(&self, item_id: &str) -> Option<&Request> {
        self.requests
            .iter()
            .find(|request| request.item_id.as_deref() == Some(item_id))
    }

    pub fn text_question(&self) -> Option<&Request> {
        self.requests
            .iter()
            .find(|request| matches!(&request.kind, RequestKind::Question { typed: true, .. }))
    }

    pub fn changed_files(&self) -> Vec<&str> {
        let mut paths: Vec<&str> = Vec::new();
        for item in self.items.iter().rev() {
            let ItemKind::ToolCall {
                changes,
                status: ToolStatus::Succeeded,
                ..
            } = &item.kind
            else {
                continue;
            };
            for change in changes.iter().rev() {
                if !paths.contains(&change.path.as_str()) {
                    paths.push(&change.path);
                }
            }
        }
        paths
    }

    pub fn own_message_before(&self, index: usize) -> Option<usize> {
        let earlier = &self.items[..index.min(self.items.len())];
        earlier.iter().rposition(is_own_message)
    }

    pub fn own_message_after(&self, index: usize) -> Option<usize> {
        let start = index + 1;
        let later = self.items.get(start..)?;
        Some(start + later.iter().position(is_own_message)?)
    }

    pub fn push_user_message(
        &mut self,
        text: impl Into<String>,
        attachments: Vec<Attachment>,
        sent_from: Option<SessionRef>,
        origin: Option<Origin>,
    ) -> Item {
        let item = Item {
            id: new_item_id(),
            kind: ItemKind::UserMessage {
                text: text.into(),
                attachments,
                sent_from,
                steered: false,
                origin,
            },
        };
        self.items.push(item.clone());
        self.turn_active = true;
        item
    }

    pub fn push_steered_message(
        &mut self,
        text: String,
        attachments: Vec<Attachment>,
        origin: Option<Origin>,
    ) -> Item {
        let item = Item {
            id: new_item_id(),
            kind: ItemKind::UserMessage {
                text,
                attachments,
                sent_from: None,
                steered: true,
                origin,
            },
        };
        self.items.push(item.clone());
        item
    }

    pub fn cut_before(&mut self, id: &str) {
        if let Some(index) = self.index_of(id) {
            self.items.truncate(index);
        }
    }

    pub fn withdraw(&mut self, id: &str) {
        self.cut_before(id);
        self.turn_active = false;
    }

    pub fn push_turn_time(&mut self, millis: u64) -> Item {
        let item = Item {
            id: new_item_id(),
            kind: ItemKind::TurnTime { millis },
        };
        self.items.push(item.clone());
        item
    }

    pub fn push_switch(&mut self, from: HarnessId, to: HarnessId) -> Item {
        let item = Item {
            id: new_item_id(),
            kind: ItemKind::HarnessSwitched { from, to },
        };
        self.items.push(item.clone());
        item
    }

    pub fn last_turn(&self) -> &[Item] {
        let start = self
            .items
            .iter()
            .rposition(|item| matches!(item.kind, ItemKind::UserMessage { steered: false, .. }))
            .map_or(0, |index| index + 1);
        &self.items[start..]
    }

    pub fn apply(&mut self, event: HarnessEvent) -> Change {
        let mut change = Change {
            len_before: self.items.len(),
            ..Change::default()
        };
        match event {
            HarnessEvent::SessionUpdated { .. }
            | HarnessEvent::PermissionModeChanged { .. }
            | HarnessEvent::SteerTaken { .. }
            | HarnessEvent::BackgroundChanged { .. }
            | HarnessEvent::BackgroundEnded { .. } => {}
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
            HarnessEvent::PlanChanged { steps } => self.plan = steps,
            HarnessEvent::TurnEnded { outcome } => self.end_turn(outcome, &mut change),
        }
        change
    }

    fn end_turn(&mut self, outcome: TurnOutcome, change: &mut Change) {
        self.turn_active = false;
        self.plan.clear();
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

    fn append_text(&mut self, item_id: String, delta: &str) -> Option<usize> {
        match self.index_of(&item_id) {
            Some(index) => {
                let text = self.items[index].kind.streaming_text_mut()?;
                text.push_str(delta);
                Some(index)
            }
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

pub(crate) fn new_item_id() -> String {
    uuid::Uuid::now_v7().to_string()
}

fn is_own_message(item: &Item) -> bool {
    matches!(item.kind, ItemKind::UserMessage { origin: None, .. })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::{Choice, Decision, FileChange};
    use crate::plan::PlanStatus;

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
                description: None,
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
    fn changed_files_are_listed_once_with_the_newest_first() {
        let edit = |id: &str, status, paths: &[&str]| {
            let mut item = tool(id, status);
            if let ItemKind::ToolCall { changes, .. } = &mut item.kind {
                *changes = paths
                    .iter()
                    .map(|path| FileChange {
                        path: (*path).into(),
                        diff: "+a".into(),
                    })
                    .collect();
            }
            item
        };
        let transcript = Transcript::from_items(vec![
            edit("t1", ToolStatus::Succeeded, &["main.rs", "report.md"]),
            edit("t2", ToolStatus::Succeeded, &["main.rs"]),
            edit("t3", ToolStatus::Denied, &["secret.txt"]),
            tool("t4", ToolStatus::Succeeded),
        ]);
        assert_eq!(transcript.changed_files(), ["main.rs", "report.md"]);
        assert!(Transcript::default().changed_files().is_empty());
    }

    #[test]
    fn a_users_own_messages_are_found_in_both_directions() {
        let mut transcript = Transcript::default();
        let from_a_chat = Origin::Reports { chats: Vec::new() };
        transcript.push_user_message("first", Vec::new(), None, None);
        transcript.apply(HarnessEvent::ItemStarted {
            item: assistant("a1", "reply"),
        });
        transcript.push_user_message("report", Vec::new(), None, Some(from_a_chat));
        transcript.push_user_message("second", Vec::new(), None, None);

        assert_eq!(transcript.own_message_before(0), None);
        assert_eq!(transcript.own_message_before(3), Some(0));
        assert_eq!(transcript.own_message_before(4), Some(3));
        assert_eq!(transcript.own_message_before(99), Some(3));
        assert_eq!(transcript.own_message_after(0), Some(3));
        assert_eq!(transcript.own_message_after(3), None);
        assert_eq!(transcript.own_message_after(99), None);
    }

    #[test]
    fn streams_text_then_completes_the_item() {
        let mut transcript = Transcript::default();
        assert!(!transcript.is_turn_active());
        transcript.push_user_message("hi", Vec::new(), None, None);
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
    fn a_plan_is_replaced_as_a_whole_and_goes_with_its_turn() {
        let step = |text: &str, status| PlanStep {
            text: text.into(),
            status,
        };
        let changed = |steps: &[PlanStep]| HarnessEvent::PlanChanged {
            steps: steps.to_vec(),
        };
        let first = [
            step("Look", PlanStatus::Working),
            step("Fix", PlanStatus::Pending),
        ];
        let second = [
            step("Look", PlanStatus::Done),
            step("Ask", PlanStatus::Working),
        ];
        for outcome in [TurnOutcome::Completed, TurnOutcome::Interrupted] {
            let mut transcript = Transcript::default();
            transcript.push_user_message("Fix it", Vec::new(), None, None);
            transcript.apply(changed(&first));
            assert_eq!(transcript.plan(), first);
            transcript.apply(changed(&second));
            assert_eq!(transcript.plan(), second);
            transcript.apply(ended(outcome));
            assert_eq!(transcript.plan(), []);
        }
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

        let again = transcript.apply(HarnessEvent::RequestResolved {
            request_id: "r1".into(),
        });
        assert_eq!(again.updated, Vec::<usize>::new());
    }

    #[test]
    fn only_a_question_that_takes_typing_is_answered_from_the_composer() {
        let question = |id: &str, typed: bool| HarnessEvent::RequestOpened {
            request: Request {
                id: id.into(),
                item_id: None,
                kind: RequestKind::Question {
                    prompt: "Which?".into(),
                    choices: vec![Choice::new("a", ""), Choice::new("b", "")],
                    several: false,
                    typed,
                },
            },
        };
        let mut transcript = Transcript::default();
        transcript.apply(HarnessEvent::TurnStarted);
        transcript.apply(HarnessEvent::RequestOpened {
            request: approval("r1", "t1"),
        });
        transcript.apply(question("q1", false));
        assert_eq!(transcript.text_question(), None);

        transcript.apply(question("q2", true));
        transcript.apply(question("q3", true));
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
