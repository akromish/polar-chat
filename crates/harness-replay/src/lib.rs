//! A harness that plays back a recorded stream of events.
//!
//! It stands in for a real agent during UI work and in tests: every message
//! sent to it gets the same scripted turn, with no model call.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result};
use async_channel::Sender;
use polar_core::{
    Decision, Harness, HarnessEvent, HarnessId, Session, SessionHandle, SessionOptions,
};

const DEMO_SCRIPT: &str = include_str!("../../../fixtures/demo.jsonl");

pub struct ReplayHarness {
    script: Arc<[HarnessEvent]>,
    delay: Duration,
}

impl ReplayHarness {
    pub const ID: &str = "replay";

    /// Parses a script with one JSON event per line. `delay` is the pause
    /// before each event; zero plays the script as fast as possible.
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
        })
    }

    /// The built-in demo script from `fixtures/demo.jsonl`.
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

    fn start(&self, options: SessionOptions) -> Result<SessionHandle> {
        let (events_tx, events_rx) = async_channel::unbounded();
        let session_id = options
            .resume_session_id
            .unwrap_or_else(|| "replay-session".to_owned());
        // The receiver is held by the handle returned below, so this cannot fail.
        let _ = events_tx.send_blocking(HarnessEvent::SessionStarted { session_id });

        Ok(SessionHandle {
            session: Box::new(ReplaySession {
                script: self.script.clone(),
                delay: self.delay,
                events_tx,
                turn: 0,
                interrupted: Arc::new(AtomicBool::new(false)),
            }),
            events: events_rx,
        })
    }
}

struct ReplaySession {
    script: Arc<[HarnessEvent]>,
    delay: Duration,
    events_tx: Sender<HarnessEvent>,
    turn: u32,
    /// Shared with the thread playing the current turn. Replaced on each send,
    /// so interrupting one turn cannot stop a later one.
    interrupted: Arc<AtomicBool>,
}

impl Session for ReplaySession {
    fn send(&mut self, _text: &str) -> Result<()> {
        self.turn += 1;
        let turn = self.turn;
        let script = self.script.clone();
        let delay = self.delay;
        let events_tx = self.events_tx.clone();
        let interrupted = Arc::new(AtomicBool::new(false));
        self.interrupted = interrupted.clone();

        thread::spawn(move || {
            for event in script.iter() {
                if !delay.is_zero() {
                    thread::sleep(delay);
                }
                if interrupted.load(Ordering::Relaxed) {
                    let _ = events_tx.send_blocking(HarnessEvent::TurnCompleted);
                    return;
                }
                // A closed channel means the session was dropped; stop playing.
                if events_tx.send_blocking(for_turn(event, turn)).is_err() {
                    return;
                }
            }
        });
        Ok(())
    }

    fn respond(&mut self, _request_id: &str, _decision: Decision) -> Result<()> {
        Ok(())
    }

    fn interrupt(&mut self) -> Result<()> {
        self.interrupted.store(true, Ordering::Relaxed);
        Ok(())
    }
}

/// Gives the script's items ids that are unique to one turn, as a real
/// harness's are. Without this a second turn would overwrite the first.
fn for_turn(event: &HarnessEvent, turn: u32) -> HarnessEvent {
    let mut event = event.clone();
    match &mut event {
        HarnessEvent::ItemStarted { item } | HarnessEvent::ItemCompleted { item } => {
            item.id = format!("{}-turn{turn}", item.id);
        }
        HarnessEvent::TextDelta { item_id, .. } => {
            *item_id = format!("{item_id}-turn{turn}");
        }
        _ => {}
    }
    event
}

#[cfg(test)]
mod tests {
    use super::*;
    use polar_core::{ItemKind, ToolStatus, Transcript};

    fn options() -> SessionOptions {
        SessionOptions {
            working_dir: "/tmp".into(),
            model: None,
            resume_session_id: None,
        }
    }

    /// Reads events into a transcript until the turn ends.
    fn play_turn(handle: &SessionHandle, transcript: &mut Transcript) -> Vec<polar_core::Item> {
        let mut saved = Vec::new();
        loop {
            let event = handle.events.recv_blocking().expect("session is alive");
            let turn_over = matches!(
                event,
                HarnessEvent::TurnCompleted | HarnessEvent::Error { .. }
            );
            saved.extend(transcript.apply(event));
            if turn_over {
                return saved;
            }
        }
    }

    #[test]
    fn demo_script_plays_into_a_transcript() {
        let harness = ReplayHarness::demo(Duration::ZERO);
        let mut handle = harness.start(options()).unwrap();
        assert_eq!(
            handle.events.recv_blocking().unwrap(),
            HarnessEvent::SessionStarted {
                session_id: "replay-session".into()
            }
        );

        let mut transcript = Transcript::default();
        transcript.push_user_message("hello");
        handle.session.send("hello").unwrap();
        let saved = play_turn(&handle, &mut transcript);

        assert!(!transcript.is_turn_active());
        let kinds: Vec<&str> = transcript
            .items()
            .iter()
            .map(|item| match item.kind {
                ItemKind::UserMessage { .. } => "user",
                ItemKind::AssistantMessage { .. } => "assistant",
                ItemKind::ToolCall { .. } => "tool",
                ItemKind::Error { .. } => "error",
            })
            .collect();
        assert_eq!(kinds, ["user", "assistant", "tool", "assistant"]);

        // Everything the harness produced was handed back for saving, in order.
        assert_eq!(saved, transcript.items()[1..]);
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
    fn streamed_text_matches_the_completed_message() {
        // Guards the fixture itself: the deltas must add up to the final text,
        // or the transcript would visibly jump when an item completes.
        let harness = ReplayHarness::demo(Duration::ZERO);
        let mut streamed = Transcript::default();
        for event in harness.script.iter() {
            if let HarnessEvent::ItemCompleted { item } = event {
                let before = streamed
                    .items()
                    .iter()
                    .find(|existing| existing.id == item.id);
                if matches!(item.kind, ItemKind::AssistantMessage { .. }) {
                    assert_eq!(
                        before,
                        Some(item),
                        "deltas for {} differ from its final text",
                        item.id
                    );
                }
            }
            streamed.apply(event.clone());
        }
    }

    #[test]
    fn a_second_turn_adds_to_the_transcript() {
        let harness = ReplayHarness::demo(Duration::ZERO);
        let mut handle = harness.start(options()).unwrap();
        handle.events.recv_blocking().unwrap();

        let mut transcript = Transcript::default();
        for _ in 0..2 {
            handle.session.send("again").unwrap();
            play_turn(&handle, &mut transcript);
        }
        assert_eq!(transcript.items().len(), 6);
        assert_eq!(transcript.items()[0], {
            let mut first = transcript.items()[3].clone();
            first.id = first.id.replace("turn2", "turn1");
            first
        });
    }

    #[test]
    fn interrupt_ends_the_turn_early() {
        let harness = ReplayHarness::demo(Duration::from_millis(20));
        let mut handle = harness.start(options()).unwrap();
        handle.events.recv_blocking().unwrap();

        let mut transcript = Transcript::default();
        handle.session.send("hello").unwrap();
        handle.session.interrupt().unwrap();
        play_turn(&handle, &mut transcript);

        assert!(!transcript.is_turn_active());
        assert!(transcript.items().len() < 3, "the script was cut short");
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
