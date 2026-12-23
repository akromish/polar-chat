use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use async_channel::Sender;
use polar_core::{
    Capabilities, Decision, Harness, HarnessEvent, HarnessId, Item, ItemKind, Message, ModelChoice,
    PermissionMode, Prompt, Request, Response, RunSettings, Session, SessionHandle, SessionOptions,
    SessionRef, ToolKind, ToolStatus, TurnOutcome,
};

const DEMO_SCRIPT: &str = include_str!("../../../fixtures/demo.jsonl");

const TURN_CURSOR: &str = "turn-";

const RESPONSE_POLL: Duration = Duration::from_millis(5);

pub struct ReplayHarness {
    script: Arc<[HarnessEvent]>,
    delay: Duration,
    title: Option<String>,
}

impl ReplayHarness {
    pub const ID: &str = "replay";

    pub fn from_jsonl(script: &str, delay: Duration) -> Result<Self> {
        let events = script
            .lines()
            .enumerate()
            .filter(|(_, line)| !line.trim().is_empty())
            .map(|(index, line)| {
                serde_json::from_str::<HarnessEvent>(line)
                    .with_context(|| format!("replay script line {}", index + 1))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            script: events.into(),
            delay,
            title: None,
        })
    }

    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    pub fn demo(delay: Duration) -> Self {
        Self::from_jsonl(DEMO_SCRIPT, delay).expect("the bundled demo script is valid")
    }
}

impl Harness for ReplayHarness {
    fn id(&self) -> HarnessId {
        HarnessId::new(Self::ID)
    }

    fn name(&self) -> &str {
        "Replay"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            resume: true,
            interrupt: true,
            switch_model: true,
            permission_modes: &[PermissionMode::Ask, PermissionMode::FullAccess],
            app_tools: false,
            rewind: true,
            usage: false,
            steer: true,
            background: false,
            plan: true,
        }
    }

    fn title_model(&self) -> Option<ModelChoice> {
        self.title.as_ref().map(|_| ModelChoice {
            model: Self::ID.to_owned(),
            effort: None,
        })
    }

    fn complete(&self, _prompt: &Prompt) -> Result<String> {
        match &self.title {
            Some(title) => Ok(title.clone()),
            None => bail!("The replay harness has no answer to give."),
        }
    }

    fn tool_kind(&self, tool_name: &str) -> ToolKind {
        match tool_name {
            "Bash" => ToolKind::Command,
            "Read" => ToolKind::Read,
            "Edit" | "Write" => ToolKind::Edit,
            "Grep" => ToolKind::Search,
            _ => ToolKind::Other,
        }
    }

    fn start(&self, options: SessionOptions) -> Result<SessionHandle> {
        let (events_tx, events_rx) = async_channel::unbounded();
        let session = options.resume.unwrap_or_else(|| SessionRef {
            native_id: "replay-session".to_owned(),
            resume_cursor: None,
        });
        let turn = turns_played(&session);
        let _ = events_tx.send_blocking(HarnessEvent::SessionUpdated {
            session: session.clone(),
        });

        Ok(SessionHandle {
            session: Box::new(ReplaySession {
                script: self.script.clone(),
                delay: self.delay,
                events_tx,
                native_id: session.native_id,
                turn,
                control: None,
                mode: Arc::new(Mutex::new(options.permission_mode)),
            }),
            events: events_rx,
        })
    }
}

type Steers = Arc<Mutex<Option<Vec<String>>>>;

struct ReplaySession {
    script: Arc<[HarnessEvent]>,
    delay: Duration,
    events_tx: Sender<HarnessEvent>,
    native_id: String,
    turn: u32,
    control: Option<TurnControl>,
    mode: Arc<Mutex<PermissionMode>>,
}

struct TurnControl {
    interrupted: Arc<AtomicBool>,
    responses: mpsc::Sender<(String, Response)>,
    steers: Steers,
}

impl Session for ReplaySession {
    fn send(&mut self, _message: &Message) -> Result<()> {
        self.turn += 1;
        let interrupted = Arc::new(AtomicBool::new(false));
        let (responses_tx, responses_rx) = mpsc::channel();
        let steers: Steers = Arc::new(Mutex::new(Some(Vec::new())));
        self.control = Some(TurnControl {
            interrupted: interrupted.clone(),
            steers: steers.clone(),
            responses: responses_tx,
        });

        let playback = Playback {
            script: self.script.clone(),
            native_id: self.native_id.clone(),
            turn: self.turn,
            delay: self.delay,
            events_tx: self.events_tx.clone(),
            interrupted,
            responses: responses_rx,
            steers,
            mode: self.mode.clone(),
        };
        thread::spawn(move || playback.run());
        Ok(())
    }

    fn steer(&mut self, id: &str, _message: &Message) -> Result<()> {
        let Some(control) = &self.control else {
            bail!("no turn is running");
        };
        let mut steers = control
            .steers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        match steers.as_mut() {
            Some(waiting) => waiting.push(id.to_owned()),
            None => bail!("the turn is over"),
        }
        Ok(())
    }

    fn respond(&mut self, request_id: &str, response: Response) -> Result<()> {
        let Some(control) = &self.control else {
            bail!("no turn is running");
        };
        let _ = control.responses.send((request_id.to_owned(), response));
        Ok(())
    }

    fn interrupt(&mut self) -> Result<()> {
        if let Some(control) = &self.control {
            control.interrupted.store(true, Ordering::Relaxed);
        }
        Ok(())
    }

    fn set_permission_mode(&mut self, mode: PermissionMode) -> Result<()> {
        *self.mode.lock().unwrap_or_else(PoisonError::into_inner) = mode;
        Ok(())
    }

    fn switch_model(&mut self, _settings: &RunSettings) -> Result<()> {
        Ok(())
    }
}

struct Playback {
    script: Arc<[HarnessEvent]>,
    native_id: String,
    turn: u32,
    delay: Duration,
    events_tx: Sender<HarnessEvent>,
    interrupted: Arc<AtomicBool>,
    responses: mpsc::Receiver<(String, Response)>,
    steers: Steers,
    mode: Arc<Mutex<PermissionMode>>,
}

enum Waited {
    Answered(Response),
    Interrupted,
    SessionDropped,
}

impl Playback {
    fn run(self) {
        let mut turn_started = false;
        let mut started: HashMap<String, Item> = HashMap::new();
        let mut requests: HashMap<String, Request> = HashMap::new();
        let mut answers: HashMap<String, Response> = HashMap::new();
        let mut skipped: HashSet<String> = HashSet::new();
        let mut unasked: HashSet<String> = HashSet::new();

        for event in self.script.iter() {
            let event = for_turn(event, self.turn);
            if !self.delay.is_zero() {
                thread::sleep(self.delay);
            }
            if self.interrupted.load(Ordering::Relaxed) {
                self.end_interrupted(turn_started);
                return;
            }
            if item_id_of(&event).is_some_and(|id| skipped.contains(id)) {
                continue;
            }

            let mut denied = None;
            match &event {
                HarnessEvent::TurnStarted => turn_started = true,
                HarnessEvent::ItemStarted { item } => {
                    self.take_steers();
                    started.insert(item.id.clone(), item.clone());
                }
                HarnessEvent::RequestOpened { request } => {
                    if self.never_asks() {
                        unasked.insert(request.id.clone());
                        continue;
                    }
                    requests.insert(request.id.clone(), request.clone());
                }
                HarnessEvent::RequestResolved { request_id } if unasked.remove(request_id) => {
                    continue;
                }
                HarnessEvent::RequestResolved { request_id } => {
                    let response = match self.wait_for_response(request_id, &mut answers) {
                        Waited::Answered(response) => response,
                        Waited::Interrupted => {
                            self.end_interrupted(turn_started);
                            return;
                        }
                        Waited::SessionDropped => return,
                    };
                    if response == Response::Decision(Decision::Decline)
                        && let Some(request) = requests.remove(request_id)
                    {
                        denied = declined_item(&request, &mut started);
                    }
                }
                _ => {}
            }

            if !self.emit(event) {
                return;
            }
            if let Some(item) = denied {
                skipped.insert(item.id.clone());
                self.emit(HarnessEvent::ItemCompleted { item });
            }
        }
    }

    fn end_interrupted(&self, turn_started: bool) {
        if !turn_started {
            self.emit(HarnessEvent::TurnStarted);
        }
        self.emit(HarnessEvent::TurnEnded {
            outcome: TurnOutcome::Interrupted,
        });
    }

    fn take_steers(&self) {
        let mut steers = self.steers.lock().unwrap_or_else(PoisonError::into_inner);
        for id in steers.iter_mut().flat_map(|waiting| waiting.drain(..)) {
            let _ = self
                .events_tx
                .send_blocking(HarnessEvent::SteerTaken { id });
        }
    }

    fn emit(&self, event: HarnessEvent) -> bool {
        if let HarnessEvent::TurnEnded { .. } = event {
            self.steers
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            let session = SessionRef {
                native_id: self.native_id.clone(),
                resume_cursor: Some(format!("{TURN_CURSOR}{}", self.turn)),
            };
            let _ = self
                .events_tx
                .send_blocking(HarnessEvent::SessionUpdated { session });
        }
        self.events_tx.send_blocking(event).is_ok()
    }

    fn never_asks(&self) -> bool {
        *self.mode.lock().unwrap_or_else(PoisonError::into_inner) == PermissionMode::FullAccess
    }

    fn wait_for_response(
        &self,
        request_id: &str,
        answers: &mut HashMap<String, Response>,
    ) -> Waited {
        loop {
            if let Some(response) = answers.remove(request_id) {
                return Waited::Answered(response);
            }
            match self.responses.recv_timeout(RESPONSE_POLL) {
                Ok((id, response)) => {
                    answers.insert(id, response);
                }
                Err(RecvTimeoutError::Timeout) => {
                    if self.interrupted.load(Ordering::Relaxed) {
                        return Waited::Interrupted;
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return Waited::SessionDropped,
            }
        }
    }
}

fn declined_item(request: &Request, started: &mut HashMap<String, Item>) -> Option<Item> {
    let mut item = started.remove(request.item_id.as_deref()?)?;
    if let ItemKind::ToolCall { status, .. } = &mut item.kind {
        *status = ToolStatus::Denied;
    }
    Some(item)
}

fn item_id_of(event: &HarnessEvent) -> Option<&str> {
    match event {
        HarnessEvent::ItemStarted { item } | HarnessEvent::ItemCompleted { item } => Some(&item.id),
        HarnessEvent::TextDelta { item_id, .. } => Some(item_id),
        HarnessEvent::RequestOpened { request } => request.item_id.as_deref(),
        _ => None,
    }
}

fn turns_played(session: &SessionRef) -> u32 {
    let cursor = session.resume_cursor.as_deref();
    cursor
        .and_then(|cursor| cursor.strip_prefix(TURN_CURSOR)?.parse().ok())
        .unwrap_or(0)
}

fn for_turn(event: &HarnessEvent, turn: u32) -> HarnessEvent {
    let suffix = |id: &mut String| *id = format!("{id}-turn{turn}");
    let mut event = event.clone();
    match &mut event {
        HarnessEvent::ItemStarted { item } | HarnessEvent::ItemCompleted { item } => {
            suffix(&mut item.id);
        }
        HarnessEvent::TextDelta { item_id, .. } => suffix(item_id),
        HarnessEvent::RequestOpened { request } => {
            suffix(&mut request.id);
            if let Some(item_id) = &mut request.item_id {
                suffix(item_id);
            }
        }
        HarnessEvent::RequestResolved { request_id } => suffix(request_id),
        HarnessEvent::SessionUpdated { .. }
        | HarnessEvent::PermissionModeChanged { .. }
        | HarnessEvent::TurnStarted
        | HarnessEvent::SteerTaken { .. }
        | HarnessEvent::BackgroundChanged { .. }
        | HarnessEvent::BackgroundEnded { .. }
        | HarnessEvent::PlanChanged { .. }
        | HarnessEvent::TurnEnded { .. } => {}
    }
    event
}

#[cfg(test)]
mod tests {
    use super::*;
    use polar_core::Transcript;

    fn options() -> SessionOptions {
        SessionOptions {
            working_dir: "/tmp".into(),
            model: None,
            effort: None,
            toggles: Vec::new(),
            resume: None,
            permission_mode: PermissionMode::Ask,
            tools: None,
            rewind: false,
        }
    }

    fn start(harness: &ReplayHarness) -> SessionHandle {
        let handle = harness.start(options()).unwrap();
        assert!(matches!(
            handle.events.recv_blocking().unwrap(),
            HarnessEvent::SessionUpdated { .. }
        ));
        handle
    }

    fn next_in_turn(handle: &SessionHandle) -> HarnessEvent {
        loop {
            let event = handle.events.recv_blocking().unwrap();
            if !matches!(event, HarnessEvent::SessionUpdated { .. }) {
                return event;
            }
        }
    }

    fn play_turn(
        handle: &mut SessionHandle,
        transcript: &mut Transcript,
        answer: Decision,
    ) -> TurnOutcome {
        loop {
            let event = handle.events.recv_blocking().expect("session is alive");
            if let HarnessEvent::RequestOpened { request } = &event {
                handle
                    .session
                    .respond(&request.id, Response::Decision(answer))
                    .unwrap();
            }
            let outcome = match &event {
                HarnessEvent::TurnEnded { outcome } => Some(outcome.clone()),
                _ => None,
            };
            transcript.apply(event);
            if let Some(outcome) = outcome {
                return outcome;
            }
        }
    }

    fn kinds(transcript: &Transcript) -> Vec<&'static str> {
        transcript
            .items()
            .iter()
            .map(|item| match item.kind {
                ItemKind::UserMessage { .. } => "user",
                ItemKind::AssistantMessage { .. } => "assistant",
                ItemKind::Reasoning { .. } => "reasoning",
                ItemKind::ToolCall { .. } => "tool",
                ItemKind::Error { .. } => "error",
                ItemKind::TurnTime { .. } => "time",
                ItemKind::HarnessSwitched { .. } => "switch",
            })
            .collect()
    }

    #[test]
    fn a_resumed_session_reports_the_reference_it_was_given() {
        let harness = ReplayHarness::demo(Duration::ZERO);
        let resume = SessionRef {
            native_id: "earlier".into(),
            resume_cursor: Some("message-7".into()),
        };
        let handle = harness
            .start(SessionOptions {
                resume: Some(resume.clone()),
                ..options()
            })
            .unwrap();
        assert_eq!(
            handle.events.recv_blocking().unwrap(),
            HarnessEvent::SessionUpdated { session: resume }
        );
    }

    #[test]
    fn demo_script_plays_into_a_transcript() {
        let harness = ReplayHarness::demo(Duration::ZERO);
        let mut handle = start(&harness);

        let mut transcript = Transcript::default();
        transcript.push_user_message("hello", Vec::new(), None, None);
        handle.session.send(&"hello".into()).unwrap();
        let outcome = play_turn(&mut handle, &mut transcript, Decision::Accept);

        assert_eq!(outcome, TurnOutcome::Completed);
        assert!(!transcript.is_turn_active());
        assert!(transcript.requests().is_empty());
        assert_eq!(
            kinds(&transcript),
            ["user", "assistant", "tool", "assistant"]
        );
        assert!(matches!(
            &transcript.items()[2].kind,
            ItemKind::ToolCall {
                status: ToolStatus::Succeeded,
                output: Some(_),
                ..
            }
        ));
    }

    #[test]
    fn playback_waits_for_the_request_to_be_answered() {
        let harness = ReplayHarness::demo(Duration::ZERO);
        let mut handle = start(&harness);
        handle.session.send(&"hello".into()).unwrap();

        let request = loop {
            if let HarnessEvent::RequestOpened { request } = handle.events.recv_blocking().unwrap()
            {
                break request;
            }
        };
        thread::sleep(Duration::from_millis(30));
        assert!(
            handle.events.is_empty(),
            "nothing more is played until the request is answered"
        );

        handle
            .session
            .respond(&request.id, Response::Decision(Decision::Accept))
            .unwrap();
        assert_eq!(
            handle.events.recv_blocking().unwrap(),
            HarnessEvent::RequestResolved {
                request_id: request.id
            }
        );
    }

    #[test]
    fn declining_an_approval_denies_the_tool_call() {
        let harness = ReplayHarness::demo(Duration::ZERO);
        let mut handle = start(&harness);

        let mut transcript = Transcript::default();
        handle.session.send(&"hello".into()).unwrap();
        let outcome = play_turn(&mut handle, &mut transcript, Decision::Decline);

        assert_eq!(outcome, TurnOutcome::Completed);
        assert_eq!(kinds(&transcript), ["assistant", "tool", "assistant"]);
        assert!(matches!(
            &transcript.items()[1].kind,
            ItemKind::ToolCall {
                status: ToolStatus::Denied,
                output: None,
                ..
            }
        ));
    }

    #[test]
    fn full_access_never_asks() {
        let harness = ReplayHarness::demo(Duration::ZERO);
        let mut handle = harness
            .start(SessionOptions {
                permission_mode: PermissionMode::FullAccess,
                ..options()
            })
            .unwrap();
        handle.events.recv_blocking().unwrap();
        handle.session.send(&"hello".into()).unwrap();

        let mut transcript = Transcript::default();
        loop {
            let event = handle.events.recv_blocking().unwrap();
            assert!(
                !matches!(
                    event,
                    HarnessEvent::RequestOpened { .. } | HarnessEvent::RequestResolved { .. }
                ),
                "full access asked: {event:?}"
            );
            let ended = matches!(event, HarnessEvent::TurnEnded { .. });
            transcript.apply(event);
            if ended {
                break;
            }
        }
        assert!(matches!(
            &transcript.items()[1].kind,
            ItemKind::ToolCall {
                status: ToolStatus::Succeeded,
                ..
            }
        ));
    }

    #[test]
    fn the_mode_can_change_while_a_session_runs() {
        let harness = ReplayHarness::demo(Duration::ZERO);
        let mut handle = start(&harness);
        handle
            .session
            .set_permission_mode(PermissionMode::FullAccess)
            .unwrap();
        handle.session.send(&"hello".into()).unwrap();
        loop {
            match handle.events.recv_blocking().unwrap() {
                HarnessEvent::RequestOpened { .. } => {
                    panic!("asked after switching to full access")
                }
                HarnessEvent::TurnEnded { .. } => break,
                _ => {}
            }
        }
    }

    #[test]
    fn a_second_turn_adds_to_the_transcript() {
        let harness = ReplayHarness::demo(Duration::ZERO);
        let mut handle = start(&harness);

        let mut transcript = Transcript::default();
        for _ in 0..2 {
            handle.session.send(&"again".into()).unwrap();
            play_turn(&mut handle, &mut transcript, Decision::Accept);
        }
        assert_eq!(transcript.items().len(), 6);
        assert_ne!(transcript.items()[0].id, transcript.items()[3].id);
    }

    #[test]
    fn interrupt_ends_the_turn_early() {
        let harness = ReplayHarness::demo(Duration::from_millis(20));
        let mut handle = start(&harness);

        let mut transcript = Transcript::default();
        handle.session.send(&"hello".into()).unwrap();
        handle.session.interrupt().unwrap();
        let outcome = play_turn(&mut handle, &mut transcript, Decision::Accept);

        assert_eq!(outcome, TurnOutcome::Interrupted);
        assert!(!transcript.is_turn_active());
        assert!(transcript.items().len() < 3, "the script was cut short");
    }

    #[test]
    fn a_turn_interrupted_before_anything_played_still_starts_and_ends() {
        let harness = ReplayHarness::demo(Duration::from_millis(20));
        let mut handle = start(&harness);
        handle.session.send(&"hello".into()).unwrap();
        handle.session.interrupt().unwrap();

        assert_eq!(next_in_turn(&handle), HarnessEvent::TurnStarted);
        assert_eq!(
            next_in_turn(&handle),
            HarnessEvent::TurnEnded {
                outcome: TurnOutcome::Interrupted
            }
        );
    }

    #[test]
    fn interrupt_ends_a_turn_that_is_waiting_on_a_request() {
        let harness = ReplayHarness::demo(Duration::ZERO);
        let mut handle = start(&harness);
        handle.session.send(&"hello".into()).unwrap();

        loop {
            if let HarnessEvent::RequestOpened { .. } = handle.events.recv_blocking().unwrap() {
                break;
            }
        }
        handle.session.interrupt().unwrap();
        assert_eq!(
            next_in_turn(&handle),
            HarnessEvent::TurnEnded {
                outcome: TurnOutcome::Interrupted
            }
        );
    }

    #[test]
    fn a_bad_script_line_is_reported_with_its_number() {
        let error =
            ReplayHarness::from_jsonl("{\"type\":\"turn_started\"}\nnope\n", Duration::ZERO)
                .err()
                .unwrap();
        assert!(format!("{error:#}").contains("line 2"), "{error:#}");
    }
}
