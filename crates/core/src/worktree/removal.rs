use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use anyhow::{Context, Result, bail};

use super::put_away::one_at_a_time;
use super::{FOLDER, Worktree, delete_branch, nul_paths, submodules};
use crate::git::Git;

const MADE_AGAIN_FOLDERS: [&str; 38] = [
    ".angular",
    ".build",
    ".cache",
    ".dart_tool",
    ".expo",
    ".gradle",
    ".mypy_cache",
    ".next",
    ".nuxt",
    ".nyc_output",
    ".output",
    ".parcel-cache",
    ".pnpm-store",
    ".pytest_cache",
    ".ruff_cache",
    ".svelte-kit",
    ".terraform",
    ".tox",
    ".turbo",
    ".venv",
    ".vite",
    ".zig-cache",
    "DerivedData",
    "Pods",
    "__pycache__",
    "_build",
    "bower_components",
    "build",
    "coverage",
    "dist",
    "node_modules",
    "out",
    "target",
    "vendor",
    "venv",
    "zig-cache",
    "zig-out",
    ".yarn",
];
const MADE_AGAIN_FILES: [&str; 4] = [".DS_Store", ".eslintcache", "Thumbs.db", "desktop.ini"];
const MADE_AGAIN_ENDINGS: [&str; 4] = [".log", ".pyc", ".pyo", ".tsbuildinfo"];

const MOST_FILES_COMPARED: usize = 5_000;
const MOST_BYTES_COMPARED: u64 = 64 * 1024 * 1024;
const FILES_NAMED: usize = 3;

const SET_ASIDE: &str = ".removing-";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fate {
    Goes { unmerged_commits: usize },
    Stays { because: String },
}

impl Fate {
    fn stays(because: impl Into<String>) -> Self {
        Self::Stays {
            because: because.into(),
        }
    }
}

pub fn finish_removals(base: &Path) {
    let folders = |inside: &Path| -> Vec<PathBuf> {
        fs::read_dir(inside)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .map(|entry| entry.path())
            .collect()
    };
    let homes = base.ancestors().map(|above| above.join(FOLDER));
    for repository in homes.flat_map(|home| folders(&home)) {
        for folder in folders(&repository) {
            let name = folder.file_name().unwrap_or_default();
            if name.as_bytes().starts_with(SET_ASIDE.as_bytes()) {
                fs::remove_dir_all(&folder).ok();
            }
        }
    }
}

pub(super) struct Registered {
    pub(super) path: PathBuf,
    pub(super) branch: Option<String>,
    pub(super) head: Option<String>,
    locked: bool,
}

#[must_use]
#[derive(Debug)]
pub struct SetAside {
    worktree: Worktree,
    folder: Option<PathBuf>,
}

impl SetAside {
    pub fn finish(self) -> Result<()> {
        let Self { worktree, folder } = self;
        let branch = {
            let _alone = one_at_a_time();
            match worktree.is_there() {
                true => Ok(()),
                false => {
                    let git = Git::at(&worktree.source);
                    worktree.unregister(&git, folder.as_deref())?;
                    worktree.remove_merged_branch(&git)
                }
            }
        };
        if let Some(aside) = folder {
            fs::remove_dir_all(&aside)
                .with_context(|| format!("Some of it is still at {}", aside.display()))?;
        }
        worktree.remove_empty_folders();
        branch
    }
}

impl Worktree {
    pub fn fate(&self) -> Fate {
        self.examine()
            .unwrap_or_else(|error| Fate::stays(format!("it could not be checked: {error:#}")))
    }

    pub fn remove(&self) -> Result<Fate> {
        let fate = self.fate();
        if let Fate::Goes { .. } = fate {
            self.set_aside()?.finish()?;
        }
        Ok(fate)
    }

    pub fn set_aside(&self) -> Result<SetAside> {
        let set_aside = |folder| SetAside {
            worktree: self.clone(),
            folder,
        };
        if self.path.symlink_metadata().is_err() {
            return Ok(set_aside(None));
        }
        let name = self.path.file_name().context("it has no name")?;
        let aside = (1..)
            .map(|number| {
                let mut hidden = std::ffi::OsString::from(format!("{SET_ASIDE}{number}-"));
                hidden.push(name);
                self.path.with_file_name(hidden)
            })
            .find(|aside| aside.symlink_metadata().is_err())
            .context("no name is free")?;
        fs::rename(&self.path, &aside)?;
        Ok(set_aside(Some(aside)))
    }

    pub(super) fn unregister(&self, git: &Git, aside: Option<&Path>) -> Result<()> {
        if self.registration(git)?.is_none() {
            return Ok(());
        }
        let removed = git.run([
            OsStr::new("worktree"),
            OsStr::new("remove"),
            OsStr::new("--"),
            self.path.as_os_str(),
        ]);
        if let (Err(_), Some(aside)) = (&removed, aside) {
            fs::rename(aside, &self.path)
                .with_context(|| format!("The worktree is now at {}", aside.display()))?;
        }
        removed.map(drop)
    }

    fn remove_merged_branch(&self, git: &Git) -> Result<()> {
        let Some(tip) = self.tip(git)? else {
            return Ok(());
        };
        let name = format!("refs/heads/{}", self.branch);
        let in_use = registrations(git)?
            .iter()
            .any(|other| other.branch.as_ref() == Some(&name));
        if in_use || self.unmerged(git, &tip)? > 0 {
            return Ok(());
        }
        delete_branch(git, &self.branch, &tip)
    }

    pub(super) fn registration(&self, git: &Git) -> Result<Option<Registered>> {
        Ok(registrations(git)?.into_iter().skip(1).find(|registered| {
            registered.path == self.path || same_file(&registered.path, &self.path)
        }))
    }

    fn examine(&self) -> Result<Fate> {
        let git = Git::at(&self.source);
        let exists = self.path.symlink_metadata().is_ok();
        let registered = self.registration(&git)?;
        if let Some(registered) = &registered {
            if registered.locked {
                return Ok(Fate::stays("it is locked"));
            }
            if registered.branch.is_none()
                && let Some(head) = &registered.head
                && commits_elsewhere_excluded(&git, head, None)? > 0
            {
                return Ok(Fate::stays("it has commits that are on no branch"));
            }
        }
        if exists {
            if registered.is_none() || !self.is_its_own_checkout(&git)? {
                return Ok(Fate::stays("git does not know it as a worktree any more"));
            }
            if let Some(because) = self.unsaved_work()? {
                return Ok(Fate::stays(because));
            }
        }
        let unmerged_commits = match self.tip(&git)? {
            Some(tip) => self.unmerged(&git, &tip)?,
            None => 0,
        };
        Ok(Fate::Goes { unmerged_commits })
    }

    fn is_its_own_checkout(&self, source: &Git) -> Result<bool> {
        const COMMON: [&str; 3] = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
        let here = Git::at(&self.path);
        let top = PathBuf::from(here.line(["rev-parse", "--show-toplevel"])?);
        let ours = PathBuf::from(here.line(COMMON)?);
        let theirs = PathBuf::from(source.line(COMMON)?);
        Ok(same_file(&top, &self.path) && same_file(&ours, &theirs))
    }

    fn unsaved_work(&self) -> Result<Option<String>> {
        let git = Git::at(&self.path);
        let changed = changed_files(&git)?;
        if changed > 0 {
            return Ok(Some(match changed {
                1 => "it has a file that is not committed".to_owned(),
                _ => format!("it has {changed} files that are not committed"),
            }));
        }
        let mut pins: HashSet<String> = submodules(&git, &self.base)?
            .into_iter()
            .map(|submodule| submodule.commit)
            .collect();
        if has_submodule_work(&git, &self.path, &self.source, &mut pins)? {
            return Ok(Some("a submodule in it has work of its own".to_owned()));
        }
        let stored = git.line(["rev-parse", "--absolute-git-dir"])?;
        for repository in repositories_in(&Path::new(&stored).join("modules"))? {
            if has_unpushed_commits(&repository, &pins)? {
                return Ok(Some("a submodule in it has commits of its own".to_owned()));
            }
        }
        let only_here = files_only_here(&git, &self.path, &self.source)?;
        Ok((!only_here.is_empty()).then(|| {
            let named = only_here
                .iter()
                .take(FILES_NAMED)
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(", ");
            let more = match only_here.len().saturating_sub(FILES_NAMED) {
                0 => String::new(),
                more => format!(" and {more} more"),
            };
            format!("git ignores these, and they are nowhere else: {named}{more}")
        }))
    }

    fn tip(&self, git: &Git) -> Result<Option<String>> {
        let name = format!("refs/heads/{}", self.branch);
        if !git.succeeds(["show-ref", "--verify", "--quiet", "--", &name])? {
            return Ok(None);
        }
        git.line([
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{name}^{{commit}}"),
        ])
        .map(Some)
    }

    fn unmerged(&self, git: &Git, tip: &str) -> Result<usize> {
        commits_elsewhere_excluded(git, tip, Some(&self.branch))
    }
}

fn commits_elsewhere_excluded(git: &Git, tip: &str, own: Option<&str>) -> Result<usize> {
    let mut args = vec![
        "rev-list".to_owned(),
        "--count".into(),
        tip.into(),
        "--not".into(),
    ];
    args.extend(own.map(|own| format!("--exclude={own}")));
    args.push("--branches".into());
    args.extend(own.map(|own| format!("--exclude=*/{own}")));
    args.extend(["--remotes".into(), "--tags".into()]);
    git.line(args)?.parse().context("git counted nothing")
}

pub(super) fn registrations(git: &Git) -> Result<Vec<Registered>> {
    let list = git.run(["worktree", "list", "--porcelain", "-z"])?;
    let mut found: Vec<Registered> = Vec::new();
    for line in list.split(|byte| *byte == 0) {
        let (key, value) = match line.iter().position(|byte| *byte == b' ') {
            Some(space) => (&line[..space], &line[space + 1..]),
            None => (line, &[][..]),
        };
        if key == b"worktree" {
            found.push(Registered {
                path: PathBuf::from(OsStr::from_bytes(value)),
                branch: None,
                head: None,
                locked: false,
            });
        }
        let Some(current) = found.last_mut() else {
            continue;
        };
        let text = || String::from_utf8_lossy(value).into_owned();
        match key {
            b"HEAD" => current.head = Some(text()),
            b"branch" => current.branch = Some(text()),
            b"locked" => current.locked = true,
            _ => {}
        }
    }
    Ok(found)
}

fn changed_files(git: &Git) -> Result<usize> {
    let status = git.run([
        "status",
        "--porcelain",
        "-z",
        "--no-renames",
        "--untracked-files=all",
        "--ignore-submodules=none",
    ])?;
    Ok(nul_paths(&status).count())
}

fn has_submodule_work(
    git: &Git,
    checkout: &Path,
    original: &Path,
    pins: &mut HashSet<String>,
) -> Result<bool> {
    for submodule in submodules(git, "HEAD")? {
        let here = checkout.join(&submodule.path);
        let there = original.join(&submodule.path);
        if here.join(".git").symlink_metadata().is_err() {
            let holds_files = fs::read_dir(&here).is_ok_and(|mut files| files.next().is_some());
            if holds_files {
                return Ok(true);
            }
            continue;
        }
        let inner = Git::at(&here);
        if changed_files(&inner)? > 0 || !files_only_here(&inner, &here, &there)?.is_empty() {
            return Ok(true);
        }
        let stored = PathBuf::from(inner.line(["rev-parse", "--absolute-git-dir"])?);
        if has_unpushed_commits(&stored, pins)? {
            return Ok(true);
        }
        pins.extend(
            submodules(&inner, "HEAD")?
                .into_iter()
                .map(|pin| pin.commit),
        );
        if has_submodule_work(&inner, &here, &there, pins)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn has_unpushed_commits(repository: &Path, pins: &HashSet<String>) -> Result<bool> {
    let mut stored = std::ffi::OsString::from("--git-dir=");
    stored.push(repository);
    let mut args = vec![stored];
    args.extend(
        [
            "--work-tree=.",
            "rev-list",
            "--ignore-missing",
            "--max-count=1",
            "--exclude=refs/tags/*",
            "--all",
            "--not",
            "--remotes",
        ]
        .map(Into::into),
    );
    args.extend(pins.iter().map(Into::into));
    Ok(!Git::at(repository).run(args)?.is_empty())
}

fn repositories_in(folder: &Path) -> Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let path = entry.path();
        let is_repository = path.join("HEAD").is_file() && path.join("objects").is_dir();
        found.extend(repositories_in(&match is_repository {
            true => path.join("modules"),
            false => path.clone(),
        })?);
        if is_repository {
            found.push(path);
        }
    }
    Ok(found)
}

fn files_only_here(git: &Git, checkout: &Path, original: &Path) -> Result<Vec<String>> {
    let ignored = git.run([
        "ls-files",
        "-z",
        "--others",
        "--ignored",
        "--exclude-standard",
        "--directory",
        "--no-empty-directory",
    ])?;
    let mut comparison = Comparison {
        checkout: fs::canonicalize(checkout)?,
        files: MOST_FILES_COMPARED,
        bytes: MOST_BYTES_COMPARED,
    };
    let mut only_here = Vec::new();
    for path in nul_paths(&ignored) {
        if is_made_again(path) {
            continue;
        }
        if !comparison.is_copied(&checkout.join(path), &original.join(path))? {
            only_here.push(path.display().to_string());
        }
    }
    only_here.sort_by_key(|path| {
        let is_environment = path.rsplit('/').next().unwrap_or(path).starts_with(".env");
        (!is_environment, path.matches('/').count(), path.clone())
    });
    Ok(only_here)
}

fn is_made_again(path: &Path) -> bool {
    let is_folder = path.as_os_str().as_bytes().ends_with(b"/");
    let mut folders = path.iter().map(OsStr::to_string_lossy).collect::<Vec<_>>();
    let file = match is_folder {
        true => None,
        false => folders.pop(),
    };
    folders
        .iter()
        .any(|folder| MADE_AGAIN_FOLDERS.contains(&&**folder))
        || file.is_some_and(|file| {
            MADE_AGAIN_FILES.contains(&&*file)
                || MADE_AGAIN_ENDINGS
                    .iter()
                    .any(|ending| file.ends_with(ending))
        })
}

struct Comparison {
    checkout: PathBuf,
    files: usize,
    bytes: u64,
}

impl Comparison {
    fn is_copied(&mut self, here: &Path, there: &Path) -> Result<bool> {
        self.files = match self.files.checked_sub(1) {
            Some(left) => left,
            None => bail!("it has too many ignored files to compare"),
        };
        let found = here.symlink_metadata()?;
        if found.is_symlink() {
            return Ok(true);
        }
        if found.is_dir() {
            for entry in fs::read_dir(here)? {
                let entry = entry?;
                let mut name = PathBuf::from(entry.file_name());
                if entry.file_type()?.is_dir() {
                    name.push("");
                }
                if !is_made_again(&name)
                    && !self.is_copied(&entry.path(), &there.join(entry.file_name()))?
                {
                    return Ok(false);
                }
            }
            return Ok(true);
        }
        let original = match fs::canonicalize(there) {
            Ok(original) => original,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        if original.starts_with(&self.checkout) {
            return Ok(false);
        }
        let other = original.metadata()?;
        if !other.is_file() || other.len() != found.len() {
            return Ok(false);
        }
        self.bytes = match self.bytes.checked_sub(found.len()) {
            Some(left) => left,
            None => bail!("its ignored files are too large to compare"),
        };
        have_the_same_bytes(here, &original)
    }
}

fn have_the_same_bytes(one: &Path, other: &Path) -> Result<bool> {
    let read = |path: &Path| -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        fs::File::open(path)?.read_to_end(&mut bytes)?;
        Ok(bytes)
    };
    Ok(read(one)? == read(other)?)
}

fn same_file(one: &Path, other: &Path) -> bool {
    let identity = |path: &Path| path.metadata().map(|found| (found.dev(), found.ino())).ok();
    identity(one).is_some_and(|found| Some(found) == identity(other))
}
