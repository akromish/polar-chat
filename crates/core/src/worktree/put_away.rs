use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use super::removal::Registered;
use super::{Fate, SHORT_COMMIT, Worktree, complete, delete_branch};
use crate::git::{Cancel, Git};
use crate::paths;
use crate::thread::{ThreadId, ThreadMeta};

const PUT_AWAY_AFTER_MILLIS: u64 = 24 * 60 * 60 * 1000;
const HEADS: &str = "refs/heads/";

static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

pub(super) fn one_at_a_time() -> MutexGuard<'static, ()> {
    ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftAt {
    pub commit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

enum Start {
    Branch(String),
    NewBranch { name: String, commit: String },
    Commit(String),
}

pub fn holder<'a>(path: &Path, chats: &'a [ThreadMeta]) -> Option<&'a ThreadMeta> {
    let holds = |chat: &&ThreadMeta| {
        let worktree = chat.worktree.as_ref();
        worktree.is_some_and(|worktree| worktree.path == path)
    };
    chats
        .iter()
        .filter(holds)
        .max_by_key(|chat| chat.created_at)
}

pub fn due(
    chats: &[ThreadMeta],
    now: u64,
    is_in_use: impl Fn(&ThreadId) -> bool,
) -> Vec<(ThreadId, Worktree)> {
    let long_ago = |then: u64| then.saturating_add(PUT_AWAY_AFTER_MILLIS) <= now;
    let is_due = |chat: &ThreadMeta, worktree: &Worktree| {
        let path = &worktree.path;
        let is_holder = holder(path, chats).is_some_and(|holder| holder.id == chat.id);
        let mut inside = chats
            .iter()
            .filter(|other| other.working_dir.starts_with(path));
        chat.completed_at.is_some_and(long_ago)
            && is_holder
            && inside.all(|other| long_ago(other.updated_at) && !is_in_use(&other.id))
            && !is_in_use(&chat.id)
            && worktree.is_there()
    };
    chats
        .iter()
        .filter_map(|chat| Some((chat, chat.worktree.as_ref()?)))
        .filter(|(chat, worktree)| is_due(chat, worktree))
        .map(|(chat, worktree)| (chat.id.clone(), worktree.clone()))
        .collect()
}

impl Worktree {
    pub fn is_there(&self) -> bool {
        self.path.join(".git").symlink_metadata().is_ok()
    }

    pub fn ready_to_go(&self) -> Option<LeftAt> {
        let git = Git::at(&self.path);
        let commit = git
            .line(["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])
            .ok()?;
        let branch = git.line(["symbolic-ref", "--quiet", "HEAD"]).ok();
        let left_at = LeftAt {
            commit,
            branch: branch.and_then(|name| short_branch(&name)),
        };
        matches!(self.fate(), Fate::Goes { .. }).then_some(left_at)
    }

    pub(super) fn bring_back(&self, cancel: &Cancel) -> Result<Vec<String>> {
        let _alone = one_at_a_time();
        if self.is_there() {
            return Ok(Vec::new());
        }
        if fs::read_dir(&self.path).is_ok_and(|mut found| found.next().is_some()) {
            bail!("something else is in that folder now");
        }
        let git = Git::until_cancelled(&self.source, cancel);
        let registered = self.registration(&git)?;
        let start = self.start(&git, registered.as_ref())?;
        self.unregister(&git, None)?;
        if let Start::NewBranch { name, commit } = &start {
            git.run(["branch", "--no-track", "--", name, commit])?;
        }
        let filled = self.check_out(&git, &start).and_then(|()| {
            let problems = complete(&self.source, self, cancel)?;
            cancel.check()?;
            Ok(problems)
        });
        filled.inspect_err(|_| {
            self.clear();
            if let Start::NewBranch { name, commit } = &start {
                delete_branch(&Git::at(&self.source), name, commit).ok();
            }
            self.remove_empty_folders();
        })
    }

    fn check_out(&self, git: &Git, start: &Start) -> Result<()> {
        let mut args: Vec<OsString> = ["worktree", "add"].map(OsString::from).to_vec();
        if let Start::Commit(_) = start {
            args.push("--detach".into());
        }
        args.push("--".into());
        args.push(self.path.clone().into());
        args.push(match start {
            Start::Branch(name) | Start::NewBranch { name, .. } => name.into(),
            Start::Commit(commit) => commit.into(),
        });
        git.run(args)
            .with_context(|| match start {
                Start::Branch(name) => format!("it was on the branch {name}"),
                Start::NewBranch { commit, .. } | Start::Commit(commit) => {
                    let short = commit.get(..SHORT_COMMIT).unwrap_or(commit);
                    format!("it was at the commit {short}")
                }
            })
            .map(drop)
    }

    fn start(&self, git: &Git, registered: Option<&Registered>) -> Result<Start> {
        let has_branch = |name: &str| {
            let name = format!("{HEADS}{name}");
            git.succeeds(["show-ref", "--verify", "--quiet", "--", &name])
        };
        let known = [
            registered.and_then(Registered::left_at),
            self.left_at.clone(),
        ];
        for LeftAt { commit, branch } in known.into_iter().flatten() {
            if let Some(name) = &branch
                && has_branch(name)?
            {
                return Ok(Start::Branch(name.clone()));
            }
            let object = format!("{commit}^{{commit}}");
            if git.succeeds(["rev-parse", "--verify", "--quiet", &object])? {
                return Ok(match branch {
                    Some(name) => Start::NewBranch { name, commit },
                    None => Start::Commit(commit),
                });
            }
        }
        if has_branch(&self.branch)? {
            return Ok(Start::Branch(self.branch.clone()));
        }
        bail!(
            "its branch {} is gone too. Make that branch at the commit to go on from, then send \
             the message again: git -C '{}' branch {} <commit>",
            self.branch,
            self.source.display(),
            self.branch
        )
    }

    pub(super) fn gone_from(&self) -> String {
        format!(
            "This chat's worktree is not at {} any more, and it could not be made again",
            paths::abbreviate_home(&self.path)
        )
    }
}

impl Registered {
    fn left_at(&self) -> Option<LeftAt> {
        Some(LeftAt {
            commit: self.head.clone()?,
            branch: self.branch.as_deref().and_then(short_branch),
        })
    }
}

fn short_branch(name: &str) -> Option<String> {
    name.strip_prefix(HEADS).map(str::to_owned)
}
