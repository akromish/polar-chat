use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use gpui::{AppContext as _, Context};
use polar_core::{CodingScores, ModelScores};

const LOOK_EVERY: Duration = Duration::from_secs(60 * 60);
const FRESH_FOR: Duration = Duration::from_secs(24 * 60 * 60);

pub type FindScores = Arc<dyn Fn() -> Result<CodingScores> + Send + Sync>;

pub struct KnownScores {
    scores: Rc<CodingScores>,
    find: FindScores,
    choice: ModelScores,
    found_at: Option<Instant>,
}

impl KnownScores {
    pub fn new(find: FindScores, choice: ModelScores, cx: &mut Context<Self>) -> Self {
        cx.spawn(async move |this, cx| {
            while this.update(cx, |this, cx| this.look(cx)).is_ok() {
                cx.background_executor().timer(LOOK_EVERY).await;
            }
        })
        .detach();
        Self {
            scores: Rc::default(),
            find,
            choice,
            found_at: None,
        }
    }

    pub fn scores(&self) -> Rc<CodingScores> {
        self.scores.clone()
    }

    pub fn choose(&mut self, choice: ModelScores, cx: &mut Context<Self>) {
        self.choice = choice;
        match choice {
            ModelScores::On => self.look(cx),
            ModelScores::Off => {
                self.scores = Rc::default();
                self.found_at = None;
            }
        }
        cx.notify();
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let is_fresh = |found: Instant| now.duration_since(found) < FRESH_FOR;
        if self.choice == ModelScores::Off || self.found_at.is_some_and(is_fresh) {
            return;
        }
        let find = self.find.clone();
        let finding = cx.background_spawn(async move { find() });
        cx.spawn(async move |this, cx| {
            if let Ok(scores) = finding.await {
                this.update(cx, |this, cx| {
                    if this.choice == ModelScores::On {
                        this.scores = Rc::new(scores);
                        this.found_at = Some(now);
                        cx.notify();
                    }
                })
                .ok();
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use gpui::{Entity, TestAppContext, TestDispatcher};

    use super::*;

    const LIST: &str = r#"{"data": [
        {"id": "a", "benchmarks": {"artificial_analysis": {"coding_agent_index": 58}}}
    ]}"#;

    fn pass_hours(hours: usize, cx: &mut TestAppContext) {
        for _ in 0..hours {
            cx.background_executor.advance_clock(LOOK_EVERY);
            cx.run_until_parked();
        }
    }

    fn has_scores(known: &Entity<KnownScores>, cx: &mut TestAppContext) -> bool {
        cx.read(|cx| *known.read(cx).scores() != CodingScores::default())
    }

    #[test]
    fn scores_are_asked_for_once_a_day_and_not_while_they_are_off() {
        let mut cx = TestAppContext::build(TestDispatcher::new(0), None);
        let asked = Arc::new(AtomicUsize::new(0));
        let counted = asked.clone();
        let find: FindScores = Arc::new(move || match counted.fetch_add(1, Ordering::SeqCst) {
            0 => anyhow::bail!("no connection yet"),
            _ => CodingScores::read(LIST),
        });
        let times = || asked.load(Ordering::SeqCst);
        let known = cx.update(|cx| cx.new(|cx| KnownScores::new(find, ModelScores::On, cx)));
        cx.run_until_parked();
        assert_eq!((times(), has_scores(&known, &mut cx)), (1, false));

        pass_hours(1, &mut cx);
        assert_eq!((times(), has_scores(&known, &mut cx)), (2, true));
        pass_hours(23, &mut cx);
        assert_eq!(times(), 2);
        pass_hours(1, &mut cx);
        assert_eq!(times(), 3);

        cx.update(|cx| known.update(cx, |known, cx| known.choose(ModelScores::Off, cx)));
        pass_hours(48, &mut cx);
        assert_eq!((times(), has_scores(&known, &mut cx)), (3, false));

        cx.update(|cx| known.update(cx, |known, cx| known.choose(ModelScores::On, cx)));
        cx.run_until_parked();
        assert_eq!((times(), has_scores(&known, &mut cx)), (4, true));
    }
}
