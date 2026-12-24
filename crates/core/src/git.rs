use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use rustix::process::{Pid, Signal, kill_process_group};

const ABOUT_ANOTHER_REPOSITORY: [&str; 12] = [
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_DIR",
    "GIT_GRAFT_FILE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_NAMESPACE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_PREFIX",
    "GIT_REPLACE_REF_BASE",
    "GIT_SHALLOW_FILE",
    "GIT_WORK_TREE",
];

const PATIENCE: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(4);
const TIME_TO_CLEAN_UP: Duration = Duration::from_secs(3);
const TIME_FOR_LAST_WORDS: Duration = Duration::from_millis(500);
const LONGEST_COMPLAINT: usize = 600;

#[derive(Debug, Clone, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    pub(crate) fn check(&self) -> Result<()> {
        if self.is_cancelled() {
            bail!("It was cancelled.");
        }
        Ok(())
    }
}

pub(crate) struct Git {
    folder: PathBuf,
    patience: Option<Duration>,
    cancel: Cancel,
    variables: Vec<(&'static str, OsString)>,
}

impl Git {
    pub fn at(folder: &Path) -> Self {
        Self {
            folder: folder.to_owned(),
            patience: Some(PATIENCE),
            cancel: Cancel::default(),
            variables: Vec::new(),
        }
    }

    pub fn until_cancelled(folder: &Path, cancel: &Cancel) -> Self {
        Self {
            folder: folder.to_owned(),
            patience: None,
            cancel: cancel.clone(),
            variables: Vec::new(),
        }
    }

    pub fn with(mut self, variable: &'static str, value: impl Into<OsString>) -> Self {
        self.variables.push((variable, value.into()));
        self
    }

    pub fn run<S: AsRef<OsStr>>(&self, args: impl IntoIterator<Item = S>) -> Result<Vec<u8>> {
        let (status, output, complaint) = self.finish(args)?;
        if !status.success() {
            bail!("git: {}", shortened(&complaint, status));
        }
        Ok(output)
    }

    pub fn succeeds<S: AsRef<OsStr>>(&self, args: impl IntoIterator<Item = S>) -> Result<bool> {
        Ok(self.finish(args)?.0.success())
    }

    pub fn line<S: AsRef<OsStr>>(&self, args: impl IntoIterator<Item = S>) -> Result<String> {
        let output = String::from_utf8(self.run(args)?).context("git: not text")?;
        Ok(output.trim_end_matches('\n').to_owned())
    }

    fn finish<S: AsRef<OsStr>>(
        &self,
        args: impl IntoIterator<Item = S>,
    ) -> Result<(ExitStatus, Vec<u8>, Vec<u8>)> {
        self.cancel.check()?;
        let mut command = Command::new("git");
        command
            .arg("-C")
            .arg(&self.folder)
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        for name in ABOUT_ANOTHER_REPOSITORY {
            command.env_remove(name);
        }
        command.envs(self.variables.iter().map(|(name, value)| (name, value)));
        #[cfg(test)]
        command.env("GIT_CONFIG_GLOBAL", "/dev/null");
        let mut child = command.spawn().context("git could not be started")?;
        let output = Reading::of(child.stdout.take());
        let complaint = Reading::of(child.stderr.take());
        let status = self.wait(&mut child)?;
        Ok((status, output.whole()?, complaint.so_far()))
    }

    fn wait(&self, child: &mut Child) -> Result<ExitStatus> {
        let started = Instant::now();
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(status);
            }
            if self.cancel.is_cancelled() {
                stop(child);
                self.cancel.check()?;
            }
            if self.patience.is_some_and(|most| started.elapsed() > most) {
                stop(child);
                bail!("git took too long.");
            }
            thread::sleep(POLL);
        }
    }
}

pub(crate) fn stop(child: &mut Child) {
    let group = i32::try_from(child.id()).ok().and_then(Pid::from_raw);
    let signal = |signal| group.map(|group| kill_process_group(group, signal));
    signal(Signal::TERM);
    let asked = Instant::now();
    while asked.elapsed() < TIME_TO_CLEAN_UP {
        if !matches!(child.try_wait(), Ok(None)) {
            break;
        }
        thread::sleep(POLL);
    }
    signal(Signal::KILL);
    child.wait().ok();
}

struct Reading {
    heard: Arc<Mutex<Vec<u8>>>,
    ended: Receiver<std::io::Result<()>>,
}

impl Reading {
    fn of(pipe: Option<impl Read + Send + 'static>) -> Self {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let (end, ended) = mpsc::channel();
        if let Some(mut pipe) = pipe {
            let heard = heard.clone();
            thread::spawn(move || {
                let mut chunk = [0; 16 * 1024];
                let result = loop {
                    match pipe.read(&mut chunk) {
                        Ok(0) => break Ok(()),
                        Ok(length) => {
                            if let Ok(mut heard) = heard.lock() {
                                heard.extend_from_slice(&chunk[..length]);
                            }
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                        Err(error) => break Err(error),
                    }
                };
                end.send(result).ok();
            });
        }
        Self { heard, ended }
    }

    fn whole(self) -> Result<Vec<u8>> {
        self.ended
            .recv()
            .context("git's answer was not read")?
            .context("git's answer was not read")?;
        Ok(self.take())
    }

    fn so_far(self) -> Vec<u8> {
        self.ended.recv_timeout(TIME_FOR_LAST_WORDS).ok();
        self.take()
    }

    fn take(&self) -> Vec<u8> {
        self.heard
            .lock()
            .map(|mut heard| std::mem::take(&mut *heard))
            .unwrap_or_default()
    }
}

fn shortened(complaint: &[u8], status: ExitStatus) -> String {
    let text = String::from_utf8_lossy(complaint);
    let said: Vec<&str> = text
        .lines()
        .map(|line| line.rsplit('\r').next().unwrap_or(line).trim())
        .filter(|line| !line.is_empty())
        .collect();
    let from = said
        .iter()
        .position(|line| {
            ["fatal: ", "error: ", "! ["]
                .iter()
                .any(|start| line.starts_with(start))
        })
        .unwrap_or(said.len().saturating_sub(3));
    let mut short: String = said[from..]
        .join(" ")
        .chars()
        .take(LONGEST_COMPLAINT)
        .collect();
    if short.is_empty() {
        short = format!("it stopped with {status}");
    }
    short
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_carries_what_git_said() {
        let folder = tempfile::tempdir().unwrap();
        let error = Git::at(folder.path()).run(["rev-parse", "HEAD"]);
        let error = error.unwrap_err().to_string();
        assert!(error.contains("not a git repository"), "{error}");
        let git = Git::at(folder.path());
        assert!(!git.succeeds(["rev-parse", "HEAD"]).unwrap());
    }

    #[test]
    fn cancelling_stops_git_and_what_it_started() {
        let folder = tempfile::tempdir().unwrap();
        let cancel = Cancel::default();
        let git = Git::until_cancelled(folder.path(), &cancel);
        let started = Instant::now();
        let canceller = thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            cancel.cancel();
        });
        let error = git.run(["-c", "alias.wait=!sleep 20", "wait"]).unwrap_err();
        canceller.join().unwrap();
        assert!(error.to_string().contains("cancelled"));
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(git.run(["version"]).is_err(), "nothing runs after that");
    }
}
