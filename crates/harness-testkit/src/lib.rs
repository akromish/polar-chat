//! Checks that a harness adapter follows the event contract.
//!
//! [`Validator`] checks a stream of events against the rules. [`check_harness`]
//! drives a real harness through a few turns and validates what it emits.
//! Every adapter crate should run [`assert_harness_contract`] in its tests.
//!
//! The rules:
//!
//! 1. Turns do not overlap, and every turn ends with exactly one `TurnEnded`.
//! 2. Items and requests only appear inside a turn.
//! 3. An item id is used for one item only, across the whole session.
//! 4. `TextDelta` targets an item that has started, has not completed, and
//!    is an assistant message or reasoning.
//! 5. `ItemCompleted` keeps the item's kind, and for streamed text the
//!    completed text equals what was streamed.
//! 6. Harnesses never emit user messages or error items. A failure is
//!    reported through `TurnEnded`.
//! 7. A request id is used once. A request about an item names one that is
//!    still open. An approval offers at least one option.
//! 8. `RequestResolved` names a request that is open.
//! 9. A turn that ends `Completed` leaves no item or request open.
//! 10. A harness that declares `resume` reports its session before its first
//!     turn ends.
//! 11. A harness only reports a permission mode it declares.
//! 12. A tool call's file changes are well-formed diffs, and its images are
//!     sent inline with an image media type. Only a thread saves images.

use std::collections::{HashMap, HashSet};
use std::mem::discriminant;
use std::thread;
use std::time::{Duration, Instant};

use polar_core::{
    Capabilities, Harness, HarnessEvent, Image, Item, ItemKind, Request, RequestKind, Response,
    SessionHandle, SessionOptions, TurnOutcome,
};

/// How long [`check_harness`] waits for a turn to end.
const TURN_TIMEOUT: Duration = Duration::from_secs(30);

/// Checks events one at a time, in the order a session emitted them.
#[derive(Debug, Default)]
pub struct Validator {
    capabilities: Capabilities,
    seen: usize,
    turn_active: bool,
    session_reported: bool,
    items: HashMap<String, ItemState>,
    open_requests: HashSet<String>,
    used_request_ids: HashSet<String>,
}

#[derive(Debug)]
struct ItemState {
    kind: ItemKind,
    /// Text seen so far, for items that were started and stream.
    streamed: Option<String>,
    open: bool,
}

impl Validator {
    pub fn new(capabilities: Capabilities) -> Self {
        Self {
            capabilities,
            ..Self::default()
        }
    }

    /// Checks the next event. The error says which rule it broke.
    pub fn observe(&mut self, event: &HarnessEvent) -> Result<(), String> {
        self.seen += 1;
        self.check(event)
            .map_err(|problem| format!("event {} ({}): {problem}", self.seen, name(event)))
    }

    fn check(&mut self, event: &HarnessEvent) -> Result<(), String> {
        let in_turn = self.turn_active;
        let needs_turn = || match in_turn {
            true => Ok(()),
            false => Err("it arrived outside a turn".to_owned()),
        };
        match event {
            HarnessEvent::SessionUpdated { .. } => self.session_reported = true,
            HarnessEvent::PermissionModeChanged { mode } => {
                if !self.capabilities.permission_modes.contains(mode) {
                    return Err(format!(
                        "the harness reported {mode:?}, a permission mode it does not declare"
                    ));
                }
            }
            HarnessEvent::TurnStarted => {
                if self.turn_active {
                    return Err("a turn is already running".into());
                }
                self.turn_active = true;
            }
            HarnessEvent::ItemStarted { item } => {
                needs_turn()?;
                check_kind(item)?;
                if self.items.contains_key(&item.id) {
                    return Err(format!("item id \"{}\" was already used", item.id));
                }
                self.items.insert(
                    item.id.clone(),
                    ItemState {
                        kind: item.kind.clone(),
                        streamed: item.kind.streaming_text().map(str::to_owned),
                        open: true,
                    },
                );
            }
            HarnessEvent::TextDelta { item_id, delta } => {
                needs_turn()?;
                let state = self.open_item(item_id)?;
                let Some(streamed) = &mut state.streamed else {
                    return Err(format!(
                        "item \"{item_id}\" is not a kind that streams text"
                    ));
                };
                streamed.push_str(delta);
            }
            HarnessEvent::ItemCompleted { item } => {
                needs_turn()?;
                check_kind(item)?;
                match self.items.get_mut(&item.id) {
                    // An item may arrive complete without having been started.
                    None => {
                        self.items.insert(
                            item.id.clone(),
                            ItemState {
                                kind: item.kind.clone(),
                                streamed: None,
                                open: false,
                            },
                        );
                    }
                    Some(state) => {
                        if !state.open {
                            return Err(format!("item \"{}\" already completed", item.id));
                        }
                        if discriminant(&state.kind) != discriminant(&item.kind) {
                            return Err(format!("item \"{}\" changed kind", item.id));
                        }
                        if let (Some(streamed), Some(completed)) =
                            (&state.streamed, item.kind.streaming_text())
                            && streamed != completed
                        {
                            return Err(format!(
                                "item \"{}\" completed with text that differs from what was streamed",
                                item.id
                            ));
                        }
                        state.open = false;
                    }
                }
            }
            HarnessEvent::RequestOpened { request } => {
                needs_turn()?;
                self.check_request(request)?;
                self.used_request_ids.insert(request.id.clone());
                self.open_requests.insert(request.id.clone());
            }
            HarnessEvent::RequestResolved { request_id } => {
                needs_turn()?;
                if !self.open_requests.remove(request_id) {
                    return Err(format!("request \"{request_id}\" is not open"));
                }
            }
            HarnessEvent::TurnEnded { outcome } => {
                needs_turn()?;
                self.turn_active = false;
                if self.capabilities.resume && !self.session_reported {
                    return Err(
                        "the harness declares resume but has not reported its session".into(),
                    );
                }
                let open_items: Vec<&str> = self
                    .items
                    .iter()
                    .filter(|(_, state)| state.open)
                    .map(|(id, _)| id.as_str())
                    .collect();
                if *outcome == TurnOutcome::Completed {
                    if !open_items.is_empty() {
                        return Err(format!(
                            "the turn completed with items still open: {open_items:?}"
                        ));
                    }
                    if !self.open_requests.is_empty() {
                        return Err(format!(
                            "the turn completed with requests still open: {:?}",
                            self.open_requests
                        ));
                    }
                }
                // An interrupted or failed turn may leave things unfinished.
                for state in self.items.values_mut() {
                    state.open = false;
                }
                self.open_requests.clear();
            }
        }
        Ok(())
    }

    fn open_item(&mut self, id: &str) -> Result<&mut ItemState, String> {
        match self.items.get_mut(id) {
            None => Err(format!("item \"{id}\" has not started")),
            Some(state) if !state.open => Err(format!("item \"{id}\" already completed")),
            Some(state) => Ok(state),
        }
    }

    fn check_request(&mut self, request: &Request) -> Result<(), String> {
        if self.used_request_ids.contains(&request.id) {
            return Err(format!("request id \"{}\" was already used", request.id));
        }
        if let Some(item_id) = &request.item_id {
            self.open_item(item_id)?;
        }
        if let RequestKind::Approval { options, .. } = &request.kind
            && options.is_empty()
        {
            return Err(format!("approval \"{}\" offers no options", request.id));
        }
        Ok(())
    }
}

fn check_kind(item: &Item) -> Result<(), String> {
    match &item.kind {
        ItemKind::UserMessage { .. } => Err("harnesses must not emit user messages".into()),
        ItemKind::Error { .. } => {
            Err("harnesses report failure through TurnEnded, not error items".into())
        }
        ItemKind::ToolCall {
            changes, images, ..
        } => {
            if let Some(change) = changes.iter().find(|change| !change.is_well_formed()) {
                return Err(format!(
                    "the diff for \"{}\" has a line that is not part of a diff",
                    change.path
                ));
            }
            for image in images {
                match image {
                    Image::Inline { media_type, data }
                        if media_type.starts_with("image/") && !data.is_empty() => {}
                    Image::Inline { .. } => {
                        return Err("an image needs an image media type and data".into());
                    }
                    Image::Saved { .. } => {
                        return Err("harnesses send images inline; only a thread saves them".into());
                    }
                }
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn name(event: &HarnessEvent) -> &'static str {
    match event {
        HarnessEvent::SessionUpdated { .. } => "SessionUpdated",
        HarnessEvent::TurnStarted => "TurnStarted",
        HarnessEvent::ItemStarted { .. } => "ItemStarted",
        HarnessEvent::TextDelta { .. } => "TextDelta",
        HarnessEvent::ItemCompleted { .. } => "ItemCompleted",
        HarnessEvent::RequestOpened { .. } => "RequestOpened",
        HarnessEvent::RequestResolved { .. } => "RequestResolved",
        HarnessEvent::PermissionModeChanged { .. } => "PermissionModeChanged",
        HarnessEvent::TurnEnded { .. } => "TurnEnded",
    }
}

/// Validates a whole recorded stream.
pub fn validate(events: &[HarnessEvent], capabilities: Capabilities) -> Result<(), String> {
    let mut validator = Validator::new(capabilities);
    events.iter().try_for_each(|event| validator.observe(event))
}

/// Drives `harness` through two full turns, and an interrupted one if it
/// declares `interrupt`, validating every event. Requests are answered with
/// the first option offered.
pub fn check_harness(harness: &dyn Harness, options: SessionOptions) -> Result<(), String> {
    let capabilities = harness.capabilities();
    let mut validator = Validator::new(capabilities);
    let mut handle = harness
        .start(options)
        .map_err(|error| format!("the session did not start: {error:#}"))?;

    for turn in 1..=2 {
        send(&mut handle, turn)?;
        let outcome = run_turn(&mut handle, &mut validator)
            .map_err(|problem| format!("turn {turn}: {problem}"))?;
        if outcome != TurnOutcome::Completed {
            return Err(format!("turn {turn} ended {outcome:?}, expected Completed"));
        }
    }

    if capabilities.interrupt {
        send(&mut handle, 3)?;
        handle
            .session
            .interrupt()
            .map_err(|error| format!("interrupt failed: {error:#}"))?;
        // The turn may finish before the interrupt lands, so any outcome is
        // acceptable; what matters is that it ends.
        run_turn(&mut handle, &mut validator)
            .map_err(|problem| format!("interrupted turn: {problem}"))?;
    }
    Ok(())
}

/// [`check_harness`], panicking with the violation. For use in tests.
pub fn assert_harness_contract(harness: &dyn Harness, options: SessionOptions) {
    if let Err(violation) = check_harness(harness, options) {
        panic!(
            "{} breaks the harness contract: {violation}",
            harness.name()
        );
    }
}

fn send(handle: &mut SessionHandle, turn: usize) -> Result<(), String> {
    handle
        .session
        .send("Contract check: reply briefly.")
        .map_err(|error| format!("turn {turn}: send failed: {error:#}"))
}

/// Reads and validates events until the turn ends.
fn run_turn(handle: &mut SessionHandle, validator: &mut Validator) -> Result<TurnOutcome, String> {
    let deadline = Instant::now() + TURN_TIMEOUT;
    loop {
        let event = match handle.events.try_recv() {
            Ok(event) => event,
            Err(error) if error.is_closed() => {
                return Err("the session closed before the turn ended".into());
            }
            Err(_) => {
                if Instant::now() > deadline {
                    return Err(format!("no TurnEnded within {TURN_TIMEOUT:?}"));
                }
                thread::sleep(Duration::from_millis(1));
                continue;
            }
        };
        validator.observe(&event)?;
        match event {
            HarnessEvent::RequestOpened { request } => {
                handle
                    .session
                    .respond(&request.id, first_answer(&request))
                    .map_err(|error| format!("respond failed: {error:#}"))?;
            }
            HarnessEvent::TurnEnded { outcome } => return Ok(outcome),
            _ => {}
        }
    }
}

fn first_answer(request: &Request) -> Response {
    match &request.kind {
        // The validator has already rejected an approval with no options.
        RequestKind::Approval { options, .. } => Response::Decision(options[0]),
        RequestKind::Question { choices, .. } => {
            Response::Answer(choices.first().cloned().unwrap_or_else(|| "ok".into()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use polar_core::{Decision, FileChange, PermissionMode, SessionRef, ToolStatus};

    fn message(id: &str, text: &str) -> Item {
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
                input: "file".into(),
                output: None,
                status,
                changes: Vec::new(),
                images: Vec::new(),
            },
        }
    }

    fn started(item: Item) -> HarnessEvent {
        HarnessEvent::ItemStarted { item }
    }

    fn completed(item: Item) -> HarnessEvent {
        HarnessEvent::ItemCompleted { item }
    }

    fn delta(id: &str, text: &str) -> HarnessEvent {
        HarnessEvent::TextDelta {
            item_id: id.into(),
            delta: text.into(),
        }
    }

    fn ended(outcome: TurnOutcome) -> HarnessEvent {
        HarnessEvent::TurnEnded { outcome }
    }

    fn approval(id: &str, item_id: Option<&str>, options: Vec<Decision>) -> HarnessEvent {
        HarnessEvent::RequestOpened {
            request: Request {
                id: id.into(),
                item_id: item_id.map(Into::into),
                kind: RequestKind::Approval {
                    title: "Read".into(),
                    detail: "file".into(),
                    options,
                },
            },
        }
    }

    fn resolved(id: &str) -> HarnessEvent {
        HarnessEvent::RequestResolved {
            request_id: id.into(),
        }
    }

    use HarnessEvent::TurnStarted;
    use TurnOutcome::{Completed, Interrupted};

    /// Asserts the stream is rejected at its last event, for the given reason.
    #[track_caller]
    fn rejects(events: Vec<HarnessEvent>, reason: &str) {
        let (last, before) = events.split_last().unwrap();
        let mut validator = Validator::default();
        for event in before {
            validator.observe(event).expect("the lead-up is valid");
        }
        let error = validator
            .observe(last)
            .expect_err("the last event is invalid");
        assert!(error.contains(reason), "expected {reason:?} in {error:?}");
    }

    #[test]
    fn accepts_a_well_formed_session() {
        let events = [
            HarnessEvent::SessionUpdated {
                session: SessionRef {
                    native_id: "s".into(),
                    resume_cursor: None,
                },
            },
            TurnStarted,
            started(message("m1", "")),
            delta("m1", "Hi "),
            delta("m1", "there"),
            completed(message("m1", "Hi there")),
            started(tool("t1", ToolStatus::Running)),
            approval("r1", Some("t1"), vec![Decision::Accept, Decision::Decline]),
            resolved("r1"),
            completed(tool("t1", ToolStatus::Succeeded)),
            // An item may arrive already complete.
            completed(message("m2", "Done")),
            ended(Completed),
            TurnStarted,
            started(message("m3", "")),
            started(tool("t2", ToolStatus::Running)),
            approval("r2", Some("t2"), vec![Decision::Accept]),
            // An interrupted turn may leave items and requests open.
            ended(Interrupted),
        ];
        let capabilities = Capabilities {
            resume: true,
            interrupt: true,
            ..Capabilities::default()
        };
        assert_eq!(validate(&events, capabilities), Ok(()));
    }

    #[test]
    fn errors_name_the_event() {
        let error = validate(&[TurnStarted, TurnStarted], Capabilities::default()).unwrap_err();
        assert!(error.starts_with("event 2 (TurnStarted):"), "{error}");
    }

    #[test]
    fn turns_must_not_overlap_and_must_be_open_to_end() {
        rejects(vec![TurnStarted, TurnStarted], "already running");
        rejects(vec![ended(Completed)], "outside a turn");
        rejects(
            vec![TurnStarted, ended(Completed), ended(Completed)],
            "outside a turn",
        );
    }

    #[test]
    fn items_and_requests_need_a_turn() {
        rejects(vec![started(message("m1", ""))], "outside a turn");
        rejects(vec![completed(message("m1", "x"))], "outside a turn");
        rejects(vec![delta("m1", "x")], "outside a turn");
        rejects(
            vec![approval("r1", None, vec![Decision::Accept])],
            "outside a turn",
        );
        rejects(vec![resolved("r1")], "outside a turn");
    }

    #[test]
    fn item_ids_are_not_reused_even_across_turns() {
        rejects(
            vec![
                TurnStarted,
                completed(message("m1", "x")),
                ended(Completed),
                TurnStarted,
                started(message("m1", "")),
            ],
            "already used",
        );
        rejects(
            vec![
                TurnStarted,
                completed(message("m1", "x")),
                completed(message("m1", "x")),
            ],
            "already completed",
        );
    }

    #[test]
    fn deltas_need_an_open_item_that_streams() {
        rejects(vec![TurnStarted, delta("m1", "x")], "has not started");
        rejects(
            vec![TurnStarted, completed(message("m1", "x")), delta("m1", "y")],
            "already completed",
        );
        rejects(
            vec![
                TurnStarted,
                started(tool("t1", ToolStatus::Running)),
                delta("t1", "x"),
            ],
            "not a kind that streams",
        );
    }

    #[test]
    fn completion_must_match_what_was_streamed() {
        rejects(
            vec![
                TurnStarted,
                started(message("m1", "")),
                delta("m1", "Hello"),
                completed(message("m1", "Hello!")),
            ],
            "differs from what was streamed",
        );
        rejects(
            vec![
                TurnStarted,
                started(message("m1", "")),
                completed(tool("m1", ToolStatus::Succeeded)),
            ],
            "changed kind",
        );
    }

    #[test]
    fn harnesses_do_not_emit_user_messages_or_errors() {
        let user = Item {
            id: "u1".into(),
            kind: ItemKind::UserMessage { text: "hi".into() },
        };
        let error = Item {
            id: "e1".into(),
            kind: ItemKind::Error {
                message: "boom".into(),
            },
        };
        rejects(vec![TurnStarted, started(user)], "user messages");
        rejects(vec![TurnStarted, completed(error)], "through TurnEnded");
    }

    #[test]
    fn a_tool_call_carries_well_formed_diffs_and_inline_images() {
        let with = |changes: Vec<FileChange>, images: Vec<Image>| {
            let mut item = tool("t1", ToolStatus::Succeeded);
            if let ItemKind::ToolCall {
                changes: item_changes,
                images: item_images,
                ..
            } = &mut item.kind
            {
                *item_changes = changes;
                *item_images = images;
            }
            completed(item)
        };
        let diff = |diff: &str| FileChange {
            path: "a.txt".into(),
            diff: diff.into(),
        };
        let png = |data: &str| Image::Inline {
            media_type: "image/png".into(),
            data: data.into(),
        };

        let mut validator = Validator::default();
        validator.observe(&TurnStarted).unwrap();
        validator
            .observe(&with(vec![diff(" one\n-two\n+TWO")], vec![png("aGk=")]))
            .unwrap();

        rejects(
            vec![TurnStarted, with(vec![diff("not a diff")], vec![])],
            "not part of a diff",
        );
        rejects(
            vec![TurnStarted, with(vec![], vec![png("")])],
            "media type and data",
        );
        let text = Image::Inline {
            media_type: "text/plain".into(),
            data: "aGk=".into(),
        };
        rejects(
            vec![TurnStarted, with(vec![], vec![text])],
            "media type and data",
        );
        let saved = Image::Saved {
            media_type: "image/png".into(),
            file: "a.png".into(),
        };
        rejects(
            vec![TurnStarted, with(vec![], vec![saved])],
            "only a thread saves",
        );
    }

    #[test]
    fn requests_are_checked() {
        rejects(
            vec![TurnStarted, approval("r1", None, vec![])],
            "offers no options",
        );
        rejects(
            vec![
                TurnStarted,
                approval("r1", Some("missing"), vec![Decision::Accept]),
            ],
            "has not started",
        );
        rejects(
            vec![
                TurnStarted,
                approval("r1", None, vec![Decision::Accept]),
                resolved("r1"),
                approval("r1", None, vec![Decision::Accept]),
            ],
            "already used",
        );
        rejects(vec![TurnStarted, resolved("r1")], "is not open");
    }

    #[test]
    fn a_completed_turn_leaves_nothing_open() {
        rejects(
            vec![TurnStarted, started(message("m1", "")), ended(Completed)],
            "items still open",
        );
        rejects(
            vec![
                TurnStarted,
                approval("r1", None, vec![Decision::Accept]),
                ended(Completed),
            ],
            "requests still open",
        );
    }

    #[test]
    fn a_resuming_harness_must_report_its_session() {
        let capabilities = Capabilities {
            resume: true,
            ..Capabilities::default()
        };
        let error = validate(&[TurnStarted, ended(Completed)], capabilities).unwrap_err();
        assert!(error.contains("has not reported its session"), "{error}");
        assert_eq!(
            validate(&[TurnStarted, ended(Completed)], Capabilities::default()),
            Ok(())
        );
    }

    #[test]
    fn a_reported_permission_mode_must_be_a_declared_one() {
        let changed = HarnessEvent::PermissionModeChanged {
            mode: PermissionMode::AcceptEdits,
        };
        let declares_it = Capabilities {
            permission_modes: &[PermissionMode::Ask, PermissionMode::AcceptEdits],
            ..Capabilities::default()
        };
        // Allowed between turns as well as inside one.
        assert_eq!(
            validate(std::slice::from_ref(&changed), declares_it),
            Ok(())
        );

        let error = validate(&[changed], Capabilities::default()).unwrap_err();
        assert!(error.contains("does not declare"), "{error}");
    }
}
