use std::collections::{HashMap, HashSet};
use std::mem::discriminant;
use std::thread;
use std::time::{Duration, Instant};

use polar_core::{
    Capabilities, Harness, HarnessEvent, Image, Item, ItemKind, Message, Request, RequestKind,
    Response, SessionHandle, SessionOptions, TurnOutcome, Upload,
};

const TURN_TIMEOUT: Duration = Duration::from_secs(30);

pub const PIXEL: &[u8] = include_bytes!("pixel.png");

#[derive(Debug, Default)]
pub struct Validator {
    capabilities: Capabilities,
    seen: usize,
    turn_active: bool,
    session_reported: bool,
    cursor: Option<String>,
    cursor_before_turn: Option<String>,
    items: HashMap<String, ItemState>,
    open_requests: HashSet<String>,
    used_request_ids: HashSet<String>,
    steers_taken: HashSet<String>,
    background: HashSet<String>,
    background_ended: HashSet<String>,
}

#[derive(Debug)]
struct ItemState {
    kind: ItemKind,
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
            HarnessEvent::SessionUpdated { session } => {
                self.session_reported = true;
                self.cursor = session.resume_cursor.clone();
            }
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
                self.cursor_before_turn = self.cursor.clone();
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
            HarnessEvent::SteerTaken { id } => {
                needs_turn()?;
                if !self.capabilities.steer {
                    return Err("the harness took a steer but does not declare steer".into());
                }
                if !self.steers_taken.insert(id.clone()) {
                    return Err(format!("steer \"{id}\" was already taken"));
                }
            }
            HarnessEvent::BackgroundChanged { tasks } => {
                if !self.capabilities.background {
                    return Err(
                        "the harness reported background work but does not declare background"
                            .into(),
                    );
                }
                let mut ids = HashSet::new();
                for task in tasks {
                    if task.id.is_empty() || task.label.trim().is_empty() {
                        return Err(format!("background work needs an id and a label: {task:?}"));
                    }
                    if !ids.insert(task.id.clone()) {
                        return Err(format!("background work \"{}\" is listed twice", task.id));
                    }
                    if self.background_ended.contains(&task.id) {
                        return Err(format!("background work \"{}\" had ended", task.id));
                    }
                    if task.output.as_ref().is_some_and(|path| !path.is_absolute()) {
                        return Err(format!("output needs a whole path: {task:?}"));
                    }
                }
                self.background = ids;
                self.background_ended.clear();
            }
            HarnessEvent::BackgroundEnded { id, .. } => {
                if !self.background.remove(id) {
                    return Err(format!("background work \"{id}\" ended but was not listed"));
                }
                self.background_ended.insert(id.clone());
            }
            HarnessEvent::PlanChanged { steps } => {
                needs_turn()?;
                if !self.capabilities.plan {
                    return Err("the harness reported a plan but does not declare plan".into());
                }
                if steps.iter().any(|step| step.text.trim().is_empty()) {
                    return Err(format!("every step of a plan needs words: {steps:?}"));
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
                    if self.capabilities.rewind
                        && (self.cursor.is_none() || self.cursor == self.cursor_before_turn)
                    {
                        return Err(
                            "the harness declares rewind but did not report where the turn left \
                             the session"
                                .into(),
                        );
                    }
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
        if let RequestKind::Question {
            choices,
            several,
            typed,
            ..
        } = &request.kind
        {
            if choices.is_empty() && !typed {
                return Err(format!("question \"{}\" cannot be answered", request.id));
            }
            if choices.is_empty() && *several {
                return Err(format!(
                    "question \"{}\" takes several choices but offers none",
                    request.id
                ));
            }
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
        ItemKind::TurnTime { .. } => Err("only a thread times its turns".into()),
        ItemKind::HarnessSwitched { .. } => Err("only a thread switches harness".into()),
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
        HarnessEvent::SteerTaken { .. } => "SteerTaken",
        HarnessEvent::BackgroundChanged { .. } => "BackgroundChanged",
        HarnessEvent::BackgroundEnded { .. } => "BackgroundEnded",
        HarnessEvent::PlanChanged { .. } => "PlanChanged",
        HarnessEvent::TurnEnded { .. } => "TurnEnded",
    }
}

pub fn validate(events: &[HarnessEvent], capabilities: Capabilities) -> Result<(), String> {
    let mut validator = Validator::new(capabilities);
    events.iter().try_for_each(|event| validator.observe(event))
}

pub fn check_harness(harness: &dyn Harness, options: SessionOptions) -> Result<(), String> {
    let capabilities = harness.capabilities();
    let mut validator = Validator::new(capabilities);
    let folder = options.working_dir.clone();
    let mut handle = harness
        .start(options)
        .map_err(|error| format!("the session did not start: {error:#}"))?;

    for turn in 1..=2 {
        let uploads = match turn {
            1 => Vec::new(),
            _ => Upload::from_image("pixel.png", PIXEL.to_vec())
                .into_iter()
                .chain([Upload::File {
                    path: folder.clone(),
                }])
                .collect(),
        };
        send(&mut handle, turn, uploads)?;
        let outcome = run_turn(&mut handle, &mut validator, None)
            .map_err(|problem| format!("turn {turn}: {problem}"))?;
        if outcome != TurnOutcome::Completed {
            return Err(format!("turn {turn} ended {outcome:?}, expected Completed"));
        }
    }

    if capabilities.interrupt {
        send(&mut handle, 3, Vec::new())?;
        handle
            .session
            .interrupt()
            .map_err(|error| format!("interrupt failed: {error:#}"))?;
        run_turn(&mut handle, &mut validator, None)
            .map_err(|problem| format!("interrupted turn: {problem}"))?;
    }

    if capabilities.steer {
        for (turn, stopped) in [(4, false), (5, true)] {
            let steer = format!("01900000-0000-7000-8000-00000000000{turn}");
            send(&mut handle, turn, Vec::new())?;
            let _ = handle
                .session
                .steer(&steer, &"Contract check: and this.".into());
            if stopped && capabilities.interrupt {
                handle
                    .session
                    .interrupt()
                    .map_err(|error| format!("interrupt failed: {error:#}"))?;
            }
            run_turn(&mut handle, &mut validator, Some(&steer))
                .map_err(|problem| format!("steered turn: {problem}"))?;
        }
        send(&mut handle, 6, Vec::new())?;
        run_turn(&mut handle, &mut validator, None)
            .map_err(|problem| format!("the turn after a steered one: {problem}"))?;
    }
    Ok(())
}

pub fn assert_harness_contract(harness: &dyn Harness, options: SessionOptions) {
    if let Err(violation) = check_harness(harness, options) {
        panic!(
            "{} breaks the harness contract: {violation}",
            harness.name()
        );
    }
}

fn send(handle: &mut SessionHandle, turn: usize, uploads: Vec<Upload>) -> Result<(), String> {
    let (with, history) = match uploads.is_empty() {
        true => ("", None),
        false => (
            " with an image, a folder and the history of a chat",
            Some("<earlier_conversation>\n[user]\nHi\n</earlier_conversation>".into()),
        ),
    };
    let message = Message {
        text: "Contract check: reply briefly.".into(),
        uploads,
        history,
        origin: None,
    };
    handle
        .session
        .send(&message)
        .map_err(|error| format!("turn {turn}: a message{with} was refused: {error:#}"))
}

fn run_turn(
    handle: &mut SessionHandle,
    validator: &mut Validator,
    steer: Option<&str>,
) -> Result<TurnOutcome, String> {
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
            HarnessEvent::SteerTaken { id } if Some(&*id) != steer => {
                return Err(format!("it took \"{id}\", which was not steered into it"));
            }
            HarnessEvent::TurnEnded { outcome } => return Ok(outcome),
            _ => {}
        }
    }
}

fn first_answer(request: &Request) -> Response {
    match &request.kind {
        RequestKind::Approval { options, .. } => Response::Decision(options[0]),
        RequestKind::Question { choices, .. } => {
            let answer = choices.first().map(|choice| choice.label.clone());
            Response::Answer(vec![answer.unwrap_or_else(|| "ok".into())])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use polar_core::{
        BackgroundOutcome, BackgroundTask, Choice, Decision, FileChange, HarnessId, PermissionMode,
        PlanStatus, PlanStep, Session, SessionRef, ToolStatus,
    };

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
                description: None,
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
            completed(message("m2", "Done")),
            ended(Completed),
            TurnStarted,
            started(message("m3", "")),
            started(tool("t2", ToolStatus::Running)),
            approval("r2", Some("t2"), vec![Decision::Accept]),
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

    struct TextOnly;

    struct TextOnlySession(async_channel::Sender<HarnessEvent>);

    impl Harness for TextOnly {
        fn id(&self) -> HarnessId {
            HarnessId::new("text-only")
        }

        fn name(&self) -> &str {
            "Text only"
        }

        fn capabilities(&self) -> Capabilities {
            Capabilities::default()
        }

        fn start(&self, _: SessionOptions) -> anyhow::Result<SessionHandle> {
            let (sender, events) = async_channel::unbounded();
            Ok(SessionHandle {
                session: Box::new(TextOnlySession(sender)),
                events,
            })
        }
    }

    impl Session for TextOnlySession {
        fn send(&mut self, message: &Message) -> anyhow::Result<()> {
            if !message.uploads.is_empty() {
                anyhow::bail!("text only");
            }
            for event in [HarnessEvent::TurnStarted, ended(TurnOutcome::Completed)] {
                self.0.send_blocking(event)?;
            }
            Ok(())
        }

        fn respond(&mut self, _: &str, _: Response) -> anyhow::Result<()> {
            Ok(())
        }

        fn interrupt(&mut self) -> anyhow::Result<()> {
            Ok(())
        }

        fn set_permission_mode(&mut self, _: PermissionMode) -> anyhow::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_harness_must_take_images_files_and_history() {
        let options = SessionOptions {
            working_dir: "/work".into(),
            model: None,
            effort: None,
            toggles: Vec::new(),
            resume: None,
            permission_mode: PermissionMode::Ask,
            tools: None,
            rewind: false,
        };
        let refusal = check_harness(&TextOnly, options).unwrap_err();
        assert!(
            refusal.contains("an image, a folder and the history"),
            "{refusal}"
        );
    }

    #[test]
    fn a_harness_that_rewinds_says_where_each_completed_turn_ended() {
        let at = |cursor: Option<&str>| HarnessEvent::SessionUpdated {
            session: SessionRef {
                native_id: "s".into(),
                resume_cursor: cursor.map(Into::into),
            },
        };
        let rewinds = Capabilities {
            rewind: true,
            ..Capabilities::default()
        };
        let check = |events: &[HarnessEvent]| validate(events, rewinds);

        let turn = |cursor| [TurnStarted, at(cursor), ended(Completed)];
        let good = [turn(Some("1")), turn(Some("2"))].concat();
        assert_eq!(check(&good), Ok(()));
        let stopped = [TurnStarted, at(None), ended(Interrupted)];
        assert_eq!(check(&stopped), Ok(()));

        for bad in [
            turn(None).to_vec(),
            [turn(Some("1")), turn(Some("1"))].concat(),
        ] {
            let error = check(&bad).unwrap_err();
            assert!(error.contains("declares rewind"), "{error}");
        }
    }

    #[test]
    fn harnesses_do_not_emit_what_only_a_thread_writes() {
        let user = Item {
            id: "u1".into(),
            kind: ItemKind::UserMessage {
                text: "hi".into(),
                attachments: Vec::new(),
                sent_from: None,
                steered: false,
                origin: None,
            },
        };
        let error = Item {
            id: "e1".into(),
            kind: ItemKind::Error {
                message: "boom".into(),
            },
        };
        rejects(vec![TurnStarted, started(user)], "user messages");
        rejects(vec![TurnStarted, completed(error)], "through TurnEnded");
        let switched = Item {
            id: "s1".into(),
            kind: ItemKind::HarnessSwitched {
                from: HarnessId::new("a"),
                to: HarnessId::new("b"),
            },
        };
        rejects(vec![TurnStarted, completed(switched)], "switches harness");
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
    fn a_question_can_be_answered() {
        let question = |choices: &[&str], several, typed| {
            let choices = choices
                .iter()
                .map(|label| Choice::new(*label, ""))
                .collect();
            vec![
                TurnStarted,
                HarnessEvent::RequestOpened {
                    request: Request {
                        id: "r1".into(),
                        item_id: None,
                        kind: RequestKind::Question {
                            prompt: "Which one?".into(),
                            choices,
                            several,
                            typed,
                        },
                    },
                },
            ]
        };
        for answerable in [
            question(&["This", "That"], true, false),
            question(&[], false, true),
        ] {
            assert_eq!(validate(&answerable, Capabilities::default()), Ok(()));
        }
        rejects(question(&[], false, false), "cannot be answered");
        rejects(question(&[], true, true), "offers none");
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
    fn a_steer_is_taken_once_inside_a_turn_by_a_harness_that_declares_it() {
        let taken = || HarnessEvent::SteerTaken { id: "s1".into() };
        let steers = Capabilities {
            steer: true,
            ..Capabilities::default()
        };
        assert_eq!(
            validate(&[TurnStarted, taken(), ended(Completed)], steers),
            Ok(())
        );
        for (events, reason) in [
            (vec![taken()], "outside a turn"),
            (vec![TurnStarted, taken(), taken()], "already taken"),
        ] {
            let error = validate(&events, steers).unwrap_err();
            assert!(error.contains(reason), "{error}");
        }
        rejects(vec![TurnStarted, taken()], "does not declare steer");
    }

    #[test]
    fn background_work_is_listed_once_at_any_time_by_a_harness_that_declares_it() {
        let listed = |tasks: &[(&str, &str)]| HarnessEvent::BackgroundChanged {
            tasks: tasks
                .iter()
                .map(|(id, label)| BackgroundTask {
                    id: (*id).into(),
                    label: (*label).into(),
                    ..BackgroundTask::default()
                })
                .collect(),
        };
        let over = |id: &str| HarnessEvent::BackgroundEnded {
            id: id.into(),
            outcome: BackgroundOutcome::Completed,
        };
        let declares_it = Capabilities {
            background: true,
            ..Capabilities::default()
        };
        assert_eq!(
            validate(
                &[
                    TurnStarted,
                    listed(&[("b1", "Run the tests")]),
                    ended(Completed),
                    over("b1"),
                    listed(&[]),
                    listed(&[("b1", "Run them again")]),
                    listed(&[])
                ],
                declares_it
            ),
            Ok(())
        );
        for (events, reason) in [
            (vec![over("b1")], "was not listed"),
            (
                vec![listed(&[("b1", "one")]), over("b1"), over("b1")],
                "was not listed",
            ),
            (
                vec![
                    listed(&[("b1", "one")]),
                    over("b1"),
                    listed(&[("b1", "one")]),
                ],
                "had ended",
            ),
        ] {
            let error = validate(&events, declares_it).unwrap_err();
            assert!(error.contains(reason), "{error}");
        }
        for (tasks, reason) in [
            (vec![("b1", "one"), ("b1", "two")], "listed twice"),
            (vec![("b1", " ")], "needs an id and a label"),
            (vec![("", "one")], "needs an id and a label"),
        ] {
            let error = validate(&[listed(&tasks)], declares_it).unwrap_err();
            assert!(error.contains(reason), "{error}");
        }
        rejects(vec![listed(&[])], "does not declare background");
    }

    #[test]
    fn a_plan_belongs_to_a_turn_and_says_what_its_steps_are() {
        let plan = |text: &str| HarnessEvent::PlanChanged {
            steps: vec![PlanStep {
                text: text.into(),
                status: PlanStatus::Working,
            }],
        };
        let declares_it = Capabilities {
            plan: true,
            ..Capabilities::default()
        };
        let turn = [TurnStarted, plan("Look"), plan("Fix"), ended(Completed)];
        assert_eq!(validate(&turn, declares_it), Ok(()));
        for (events, reason) in [
            (vec![plan("Look")], "outside a turn"),
            (vec![TurnStarted, plan(" ")], "needs words"),
        ] {
            let error = validate(&events, declares_it).unwrap_err();
            assert!(error.contains(reason), "{error}");
        }
        rejects(vec![TurnStarted, plan("Look")], "does not declare plan");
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
        assert_eq!(
            validate(std::slice::from_ref(&changed), declares_it),
            Ok(())
        );

        let error = validate(&[changed], Capabilities::default()).unwrap_err();
        assert!(error.contains("does not declare"), "{error}");
    }
}
