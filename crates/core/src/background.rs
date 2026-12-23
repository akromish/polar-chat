use std::path::PathBuf;

use serde::{Deserialize, Serialize};

const FINISHED_KEPT: usize = 20;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundTask {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundOutcome {
    Completed,
    Failed,
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundRun {
    pub number: u64,
    pub task: BackgroundTask,
    pub started_at: u64,
    pub ended: Option<BackgroundEnd>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundEnd {
    pub at: u64,
    pub outcome: Option<BackgroundOutcome>,
}

impl BackgroundRun {
    pub fn is_running(&self) -> bool {
        self.ended.is_none()
    }

    pub fn millis(&self, now: u64) -> u64 {
        let end = self.ended.map_or(now, |end| end.at);
        end.saturating_sub(self.started_at)
    }

    fn end(&mut self, at: u64, outcome: Option<BackgroundOutcome>) {
        self.ended = Some(BackgroundEnd { at, outcome });
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BackgroundWork {
    runs: Vec<BackgroundRun>,
    begun: u64,
}

impl BackgroundWork {
    pub fn running(&self) -> impl Iterator<Item = &BackgroundRun> {
        self.runs.iter().filter(|run| run.is_running())
    }

    pub fn finished(&self) -> impl Iterator<Item = &BackgroundRun> {
        let mut finished: Vec<_> = self.runs.iter().filter(|run| !run.is_running()).collect();
        finished.sort_by_key(|run| std::cmp::Reverse(run.ended.map(|end| end.at)));
        finished.into_iter()
    }

    pub fn is_idle(&self) -> bool {
        self.running().next().is_none()
    }

    pub(crate) fn list(&mut self, tasks: &[BackgroundTask], now: u64) {
        for run in self.runs.iter_mut().filter(|run| run.is_running()) {
            match tasks.iter().find(|task| task.id == run.task.id) {
                Some(task) => run.task = task.clone(),
                None => run.end(now, None),
            }
        }
        for task in tasks {
            if self.running().any(|run| run.task.id == task.id) {
                continue;
            }
            self.begun += 1;
            self.runs.push(BackgroundRun {
                number: self.begun,
                task: task.clone(),
                started_at: now,
                ended: None,
            });
        }
        self.forget_the_oldest();
    }

    pub(crate) fn end(&mut self, id: &str, outcome: BackgroundOutcome, now: u64) {
        let run = self
            .runs
            .iter_mut()
            .find(|run| run.is_running() && run.task.id == id);
        if let Some(run) = run {
            run.end(now, Some(outcome));
        }
        self.forget_the_oldest();
    }

    pub(crate) fn end_all(&mut self, now: u64) {
        for run in self.runs.iter_mut().filter(|run| run.is_running()) {
            run.end(now, Some(BackgroundOutcome::Stopped));
        }
        self.forget_the_oldest();
    }

    fn forget_the_oldest(&mut self) {
        let kept: Vec<u64> = self
            .finished()
            .take(FINISHED_KEPT)
            .map(|run| run.number)
            .collect();
        self.runs
            .retain(|run| run.is_running() || kept.contains(&run.number));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: &str) -> BackgroundTask {
        BackgroundTask {
            id: id.into(),
            label: format!("Run {id}"),
            ..BackgroundTask::default()
        }
    }

    fn ids<'a>(runs: impl Iterator<Item = &'a BackgroundRun>) -> Vec<&'a str> {
        runs.map(|run| run.task.id.as_str()).collect()
    }

    #[test]
    fn work_moves_from_running_to_finished_with_its_times_and_outcome() {
        let mut work = BackgroundWork::default();
        assert!(work.is_idle());
        work.list(&[task("tests")], 1_000);
        work.list(&[task("tests"), task("server")], 4_000);
        assert_eq!(ids(work.running()), ["tests", "server"]);
        assert_eq!(work.running().next().unwrap().millis(9_000), 8_000);

        let detailed = BackgroundTask {
            command: Some("cargo test".into()),
            output: Some("/tmp/tests.output".into()),
            ..task("tests")
        };
        work.list(&[detailed.clone(), task("server")], 5_000);
        let run = work.running().next().unwrap();
        assert_eq!((&run.task, run.started_at), (&detailed, 1_000));

        work.end("tests", BackgroundOutcome::Failed, 61_000);
        work.list(&[task("server")], 61_500);
        assert_eq!(ids(work.running()), ["server"]);
        let run = work.finished().next().unwrap();
        assert_eq!(run.millis(90_000), 60_000);
        assert_eq!(run.ended.unwrap().outcome, Some(BackgroundOutcome::Failed));

        work.list(&[], 70_000);
        assert!(work.is_idle());
        assert_eq!(ids(work.finished()), ["server", "tests"], "newest first");
        assert_eq!(work.finished().next().unwrap().ended.unwrap().outcome, None);
    }

    #[test]
    fn work_that_starts_again_is_a_run_of_its_own() {
        let mut work = BackgroundWork::default();
        work.list(&[task("tests")], 1);
        work.end("tests", BackgroundOutcome::Completed, 2);
        work.list(&[], 2);
        work.list(&[task("tests")], 5);
        let again = work.running().next().unwrap();
        let before = work.finished().next().unwrap();
        assert_eq!(again.started_at, 5);
        assert_ne!(again.number, before.number);
    }

    #[test]
    fn work_stops_with_its_session_and_only_the_latest_is_kept() {
        let mut work = BackgroundWork::default();
        for number in 0..30 {
            work.list(&[task(&number.to_string())], number);
        }
        work.end_all(40);
        assert!(work.is_idle());
        let last = work.finished().next().unwrap();
        assert_eq!(last.task.id, "29");
        assert_eq!(
            last.ended.unwrap().outcome,
            Some(BackgroundOutcome::Stopped)
        );
        assert_eq!(work.finished().count(), FINISHED_KEPT);
    }
}
