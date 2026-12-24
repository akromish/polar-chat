use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use crate::git::{Cancel, Git};
use crate::paths;
use crate::thread::ThreadId;
use crate::worktree::{self, BRANCH_PREFIX};

const INCOMING: &str = ".polar-code/incoming";
const CARRIED: &str = "refs/polar-code/carried";
const BROUGHT: &str = "refs/polar-code/brought";
const HEADS: &str = "refs/heads/";
const REMOTES: &str = "refs/remotes/origin/";
const ROOM_IS_FORGOTTEN_AFTER: Duration = Duration::from_secs(24 * 60 * 60);
const MOST_FILE_BYTES: u64 = 30 * 1024 * 1024;
const MOST_FILES: usize = 2000;
const SHORT_COMMIT: usize = 7;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRoute {
    pub prefix: String,
    pub ssh_command: Option<String>,
}

impl GitRoute {
    pub fn local() -> Self {
        Self {
            prefix: String::new(),
            ssh_command: None,
        }
    }

    fn to(&self, path: &Path) -> Result<OsString> {
        if !path.is_absolute() {
            bail!("{} is not a whole path", path.display());
        }
        let mut address = OsString::from(&self.prefix);
        address.push(path);
        Ok(address)
    }

    fn git(&self, folder: &Path, cancel: &Cancel) -> Git {
        let git = Git::until_cancelled(folder, cancel);
        match &self.ssh_command {
            Some(command) => git
                .with("GIT_SSH_COMMAND", command)
                .with("GIT_SSH_VARIANT", "ssh"),
            None => git,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Identity {
    Origin(String),
    Root(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Carried {
    pub id: ThreadId,
    pub commit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changes: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Luggage {
    pub folder: PathBuf,
    pub name: String,
    pub identity: Identity,
    pub commit: String,
    pub branch: Option<String>,
    pub origin: Option<String>,
    pub changed: Vec<PathBuf>,
    pub included: Vec<PathBuf>,
    pub has_submodules: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackedFile {
    pub path: PathBuf,
    pub mode: u32,
    #[serde(with = "crate::message::as_base64")]
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Room {
    pub path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delivery {
    pub carried: Carried,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<PackedFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outgoing {
    pub path: PathBuf,
    pub name: String,
    pub identity: Identity,
    pub commit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    pub changed: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Brought {
    pub repo: String,
    pub branch: String,
    pub was_there: bool,
}

pub fn origin_key(url: &str) -> Option<String> {
    let url = url.trim();
    let (host, path) = match url.split_once("://") {
        Some((scheme, _)) if scheme.eq_ignore_ascii_case("file") => return None,
        Some((_, rest)) => {
            let (place, path) = rest.split_once('/')?;
            let host = place.rsplit('@').next()?;
            let host = match host.rsplit_once(':') {
                Some((name, port)) if port.bytes().all(|digit| digit.is_ascii_digit()) => name,
                _ => host,
            };
            (host, path)
        }
        None => {
            let (place, path) = url.split_once(':')?;
            if place.contains('/') {
                return None;
            }
            (place.rsplit('@').next()?, path)
        }
    };
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let path = path.trim_end_matches('/');
    (!host.is_empty() && !path.is_empty()).then(|| format!("{host}/{path}").to_lowercase())
}

pub fn without_password(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let place_ends = rest.find('/').unwrap_or(rest.len());
    let Some(at) = rest[..place_ends].rfind('@') else {
        return url.to_owned();
    };
    let (login, place) = (&rest[..at], &rest[at + 1..]);
    match login.split(':').next() {
        Some(user) if scheme.eq_ignore_ascii_case("ssh") => format!("{scheme}://{user}@{place}"),
        _ => format!("{scheme}://{place}"),
    }
}

fn origin_of(git: &Git) -> Option<String> {
    let url = git.line(["config", "--get", "remote.origin.url"]).ok()?;
    (!url.is_empty()).then_some(url)
}

fn commit_at(git: &Git, name: &str) -> Result<String> {
    git.line([
        "rev-parse",
        "--verify",
        "--quiet",
        "--end-of-options",
        &format!("{name}^{{commit}}"),
    ])
}

fn has_commit(git: &Git, commit: &str) -> bool {
    let is_name = commit.len() >= 40 && commit.bytes().all(|letter| letter.is_ascii_hexdigit());
    is_name && commit_at(git, commit).is_ok()
}

fn identity_of(git: &Git) -> Result<Identity> {
    if let Some(key) = origin_of(git).as_deref().and_then(origin_key) {
        return Ok(Identity::Origin(key));
    }
    let roots = git.line(["rev-list", "--max-parents=0", "HEAD"])?;
    let root = roots.lines().last().context("it has no first commit")?;
    Ok(Identity::Root(root.to_owned()))
}

fn head(git: &Git) -> Result<(String, Option<String>)> {
    let commit = commit_at(git, "HEAD").context("it has no commit yet")?;
    let branch = git.line(["symbolic-ref", "--quiet", "HEAD"]).ok();
    let branch = branch.and_then(|name| Some(name.strip_prefix(HEADS)?.to_owned()));
    Ok((commit, branch))
}

fn changed_files(git: &Git) -> Result<Vec<PathBuf>> {
    let status = git.run([
        "status",
        "--porcelain",
        "-z",
        "--no-renames",
        "--untracked-files=all",
    ])?;
    Ok(worktree::nul_paths(&status)
        .filter_map(|entry| {
            let bytes = std::os::unix::ffi::OsStrExt::as_bytes(entry.as_os_str());
            let name: &OsStr = std::os::unix::ffi::OsStrExt::from_bytes(bytes.get(3..)?);
            Some(PathBuf::from(name))
        })
        .collect())
}

pub fn is_repository(folder: &Path) -> bool {
    folder.join(".git").symlink_metadata().is_ok()
}

pub fn find(base: &Path, name: &str, identity: &Identity) -> Option<String> {
    let mut folders = paths::visible_folders(base);
    folders.retain(|folder| is_repository(&base.join(folder)));
    folders.sort_by_key(|folder| folder != name);
    folders.into_iter().find(|folder| {
        let git = Git::at(&base.join(folder));
        match identity {
            Identity::Origin(wanted) => {
                origin_of(&git).as_deref().and_then(origin_key).as_ref() == Some(wanted)
            }
            Identity::Root(commit) => folder == name && has_commit(&git, commit),
        }
    })
}

impl Luggage {
    pub fn of(folder: &Path) -> Result<Self> {
        let git = Git::at(folder);
        let name = paths::file_name(folder);
        if !is_repository(folder) {
            bail!("{name} is not a git repository, so it cannot be copied to another machine.");
        }
        let packed = || -> Result<Self> {
            let (commit, branch) = head(&git)?;
            Ok(Self {
                folder: folder.to_owned(),
                identity: identity_of(&git)?,
                commit,
                branch,
                origin: origin_of(&git)
                    .filter(|url| origin_key(url).is_some())
                    .map(|url| without_password(&url)),
                changed: changed_files(&git)?,
                included: worktree::included(folder, &Cancel::default())?
                    .into_iter()
                    .filter(|file| {
                        let details = folder.join(file).symlink_metadata();
                        details.is_ok_and(|details| details.is_file())
                    })
                    .collect(),
                has_submodules: folder.join(".gitmodules").is_file(),
                name: name.clone(),
            })
        };
        packed().with_context(|| format!("{name} cannot be copied to another machine"))
    }

    pub fn starts_from(&self) -> &str {
        match &self.branch {
            Some(branch) => branch,
            None => self.commit.get(..SHORT_COMMIT).unwrap_or(&self.commit),
        }
    }

    pub fn pack_files(&self) -> Result<Vec<PackedFile>> {
        let mut room = MOST_FILE_BYTES;
        if self.included.len() > MOST_FILES {
            bail!(
                "{} names {} files. At most {MOST_FILES} can go along.",
                worktree::INCLUDE_FILE,
                self.included.len()
            );
        }
        let mut files = Vec::new();
        for path in &self.included {
            let original = self.folder.join(path);
            let details = original.symlink_metadata()?;
            room = room.checked_sub(details.len()).with_context(|| {
                format!(
                    "The files that {} names are larger than {} MB together.",
                    worktree::INCLUDE_FILE,
                    MOST_FILE_BYTES / 1024 / 1024
                )
            })?;
            files.push(PackedFile {
                path: path.clone(),
                mode: details.permissions().mode() & 0o777,
                bytes: fs::read(&original).with_context(|| path.display().to_string())?,
            });
        }
        Ok(files)
    }

    pub fn carry(&self, id: ThreadId, with_changes: bool, cancel: &Cancel) -> Result<Carried> {
        let changes = match with_changes && !self.changed.is_empty() {
            true => Some(snapshot(&self.folder, &self.commit, cancel)?),
            false => None,
        };
        Ok(Carried {
            id,
            commit: self.commit.clone(),
            changes,
        })
    }

    pub fn send(
        &self,
        carried: &Carried,
        room: &Room,
        route: &GitRoute,
        cancel: &Cancel,
    ) -> Result<()> {
        let git = route.git(&self.folder, cancel);
        let address = route.to(&room.path)?;
        let mut wanted = vec![format!("+{}:{}", carried.commit, carried.start_ref())];
        if let Some(changes) = &carried.changes {
            wanted.push(format!("+{changes}:{}", carried.changes_ref()));
        }
        if room.repo.is_none() {
            wanted.extend(self.known_of_origin(&git));
        }
        let is_shallow = git.line(["rev-parse", "--is-shallow-repository"])? == "true";
        let at_once = if is_shallow { 1 } else { wanted.len() };
        for refs in wanted.chunks(at_once) {
            push(&git, &address, refs)
                .with_context(|| format!("{} could not be copied", self.name))?;
        }
        Ok(())
    }

    fn known_of_origin(&self, git: &Git) -> Vec<String> {
        let main = git.line(["symbolic-ref", "--quiet", "refs/remotes/origin/HEAD"]);
        let tracked = self.branch.as_ref().map(|name| format!("{REMOTES}{name}"));
        let mut names: Vec<String> = main.ok().into_iter().chain(tracked).collect();
        names.dedup();
        names.retain(|name| name.starts_with(REMOTES) && commit_at(git, name).is_ok());
        names.iter().map(|name| format!("+{name}:{name}")).collect()
    }
}

fn push(git: &Git, address: &OsStr, refs: &[String]) -> Result<()> {
    let options = [
        "-c",
        "push.followTags=false",
        "-c",
        "push.gpgSign=false",
        "push",
        "--quiet",
        "--no-verify",
        "--recurse-submodules=no",
        "--",
    ];
    let args = options.into_iter().map(OsStr::new);
    git.run(args.chain([address]).chain(refs.iter().map(OsStr::new)))
        .map(drop)
}

fn snapshot(folder: &Path, commit: &str, cancel: &Cancel) -> Result<String> {
    let aside = tempfile::tempdir()?;
    let index = aside.path().join("index");
    let plain = Git::until_cancelled(folder, cancel);
    let current = plain.line(["rev-parse", "--path-format=absolute", "--git-path", "index"])?;
    if Path::new(&current).is_file() {
        fs::copy(&current, &index)?;
    }
    let mut git = Git::until_cancelled(folder, cancel).with("GIT_INDEX_FILE", &index);
    for name in ["GIT_AUTHOR_NAME", "GIT_COMMITTER_NAME"] {
        git = git.with(name, "Polar Code");
    }
    for name in ["GIT_AUTHOR_EMAIL", "GIT_COMMITTER_EMAIL"] {
        git = git.with(name, "polar-code@localhost");
    }
    let made = || -> Result<String> {
        git.run(["add", "--all", "--", "."])?;
        let tree = git.line(["write-tree"])?;
        git.line([
            "commit-tree",
            "-p",
            commit,
            "-m",
            "Uncommitted changes",
            &tree,
        ])
    };
    made().context("The uncommitted changes could not be read")
}

impl Carried {
    fn start_ref(&self) -> String {
        format!("{CARRIED}/{}/start", self.id)
    }

    fn changes_ref(&self) -> String {
        format!("{CARRIED}/{}/changes", self.id)
    }

    pub(crate) fn arrived(&self, git: &Git) -> Result<String> {
        let wanted = [Some(&self.commit), self.changes.as_ref()];
        if !wanted
            .into_iter()
            .flatten()
            .all(|commit| has_commit(git, commit))
        {
            bail!("the commit to start from did not arrive on this machine");
        }
        Ok(self.commit.clone())
    }

    pub(crate) fn forget(&self, folder: &Path) {
        let git = Git::at(folder);
        for name in [self.start_ref(), self.changes_ref()] {
            git.run(["update-ref", "--no-deref", "-d", &name]).ok();
        }
    }
}

pub(crate) fn put_changes(git: &Git, changes: &str) -> Result<()> {
    let put = || -> Result<()> {
        git.run(["read-tree", "-m", "-u", "HEAD", changes])?;
        git.run(["reset", "--quiet", "--mixed"])?;
        Ok(())
    };
    put().context("The uncommitted changes could not be put in place")
}

fn sweep(incoming: &Path) {
    let now = SystemTime::now();
    for entry in fs::read_dir(incoming).into_iter().flatten().flatten() {
        let changed = entry.metadata().and_then(|details| details.modified()).ok();
        let age = changed.and_then(|changed| now.duration_since(changed).ok());
        if age.is_some_and(|age| age > ROOM_IS_FORGOTTEN_AFTER) {
            fs::remove_dir_all(entry.path()).ok();
        }
    }
}

fn room_for(base: &Path, id: &ThreadId) -> Result<PathBuf> {
    let mut parts = Path::new(id.as_str()).components();
    match (parts.next(), parts.next()) {
        (Some(Component::Normal(name)), None) => Ok(base.join(INCOMING).join(name)),
        _ => bail!("this is not the name of a chat"),
    }
}

pub fn make_room(base: &Path, name: &str, identity: &Identity, id: &ThreadId) -> Result<Room> {
    if let Some(repo) = find(base, name, identity) {
        return Ok(Room {
            path: base.join(&repo),
            repo: Some(repo),
        });
    }
    let path = room_for(base, id)?;
    sweep(&base.join(INCOMING));
    if path.symlink_metadata().is_ok() {
        fs::remove_dir_all(&path)?;
    }
    fs::create_dir_all(&path).with_context(|| format!("creating {}", path.display()))?;
    let git = Git::at(&path);
    git.run(["init", "--quiet"])?;
    git.run(["config", "receive.shallowUpdate", "true"])?;
    Ok(Room { path, repo: None })
}

pub fn unpack(base: &Path, delivery: &Delivery) -> Result<String> {
    let path = room_for(base, &delivery.carried.id)?;
    if !is_repository(&path) {
        bail!("nothing has arrived on this machine");
    }
    let unpacked = fill(&path, delivery).and_then(|()| {
        let name = free_name(base, &delivery.name)?;
        fs::rename(&path, base.join(&name))?;
        Ok(name)
    });
    if unpacked.is_err() {
        fs::remove_dir_all(&path).ok();
    }
    for folder in path.ancestors().skip(1).take(2) {
        if fs::remove_dir(folder).is_err() {
            break;
        }
    }
    unpacked.with_context(|| format!("{} could not be unpacked", delivery.name))
}

fn fill(path: &Path, delivery: &Delivery) -> Result<()> {
    let Delivery {
        carried,
        branch,
        origin,
        files,
        ..
    } = delivery;
    let git = Git::until_cancelled(path, &Cancel::default()).with("GIT_LFS_SKIP_SMUDGE", "1");
    let commit = carried.arrived(&git)?;
    match branch {
        Some(branch) => {
            git.run(["check-ref-format", "--branch", branch])?;
            let name = format!("{HEADS}{branch}");
            git.run(["update-ref", &name, &commit])?;
            git.run(["symbolic-ref", "HEAD", &name])?;
        }
        None => {
            git.run(["update-ref", "--no-deref", "HEAD", &commit])?;
        }
    }
    git.run(["reset", "--quiet", "--hard"])?;
    if let Some(changes) = &carried.changes {
        put_changes(&git, changes)?;
    }
    if let Some(origin) = origin {
        git.run(["remote", "add", "--", "origin", origin])?;
        if let Some(branch) = branch
            && commit_at(&git, &format!("{REMOTES}{branch}")).is_ok()
        {
            let upstream = format!("--set-upstream-to=origin/{branch}");
            git.run(["branch", "--quiet", &upstream, "--", branch])?;
        }
    }
    for file in files {
        put_file(path, file)?;
    }
    git.run(["config", "--unset", "receive.shallowUpdate"])?;
    carried.forget(path);
    Ok(())
}

fn put_file(root: &Path, file: &PackedFile) -> Result<()> {
    let mut place = root.to_owned();
    let mut parts = file.path.components().peekable();
    let is_git = |part: &OsStr| part.eq_ignore_ascii_case(".git");
    while let Some(part) = parts.next() {
        let Component::Normal(part) = part else {
            bail!("{} leaves the repository", file.path.display());
        };
        if is_git(part) {
            bail!("{} is part of git's own folder", file.path.display());
        }
        place.push(part);
        if parts.peek().is_none() {
            break;
        }
        match place.symlink_metadata() {
            Ok(found) if found.is_dir() => {}
            Ok(_) => bail!("{} is not a folder", place.display()),
            Err(_) => fs::create_dir(&place)?,
        }
    }
    if place.symlink_metadata().is_ok() {
        return Ok(());
    }
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(file.mode & 0o777)
        .open(&place)
        .and_then(|mut opened| opened.write_all(&file.bytes))
        .with_context(|| format!("writing {}", file.path.display()))
}

fn free_name(base: &Path, name: &str) -> Result<String> {
    let mut parts = Path::new(name).components();
    let is_plain = matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(_)), None)
    );
    if !is_plain || name.starts_with('.') {
        bail!("{name} is not the name of a folder");
    }
    (1..)
        .map(|number| match number {
            1 => name.to_owned(),
            _ => format!("{name}-{number}"),
        })
        .find(|name| base.join(name).symlink_metadata().is_err())
        .context("no name is free")
}

pub fn outgoing(folder: &Path) -> Result<Outgoing> {
    let git = Git::at(folder);
    let look = || -> Result<Outgoing> {
        let path = PathBuf::from(git.line(["rev-parse", "--show-toplevel"])?);
        let (commit, branch) = head(&git)?;
        let common = git.line(["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
        let original = Path::new(&common).parent().unwrap_or(&path);
        Ok(Outgoing {
            name: paths::file_name(original),
            identity: identity_of(&git)?,
            commit,
            branch,
            changed: changed_files(&git)?.len(),
            path,
        })
    };
    look().context("This chat's folder has no git history to bring back")
}

pub fn bring_back(
    base: &Path,
    outgoing: &Outgoing,
    from: &str,
    id: &ThreadId,
    route: &GitRoute,
    cancel: &Cancel,
) -> Result<Brought> {
    let repo = find(base, &outgoing.name, &outgoing.identity).with_context(|| {
        format!(
            "There is no copy of {} in {} to bring it back to",
            outgoing.name,
            paths::abbreviate_home(base)
        )
    })?;
    let git = route.git(&base.join(&repo), cancel);
    let arrival = format!("{BROUGHT}/{id}");
    git.run([
        OsStr::new("fetch"),
        OsStr::new("--quiet"),
        OsStr::new("--no-tags"),
        OsStr::new("--no-write-fetch-head"),
        OsStr::new("--recurse-submodules=no"),
        OsStr::new("--"),
        &route.to(&outgoing.path)?,
        OsStr::new(&format!("+HEAD:{arrival}")),
    ])
    .context("The work could not be fetched")?;
    let placed = commit_at(&git, &arrival).and_then(|commit| {
        let wanted = branch_here(outgoing, from);
        place_branch(&git, &wanted, &commit)
    });
    git.run(["update-ref", "--no-deref", "-d", &arrival]).ok();
    let (branch, was_there) = placed?;
    Ok(Brought {
        repo,
        branch,
        was_there,
    })
}

fn branch_here(outgoing: &Outgoing, from: &str) -> String {
    let own = format!("{BRANCH_PREFIX}/");
    match &outgoing.branch {
        Some(branch) if branch.starts_with(&own) => branch.clone(),
        branch => {
            let from: String = from
                .chars()
                .map(|letter| match letter.is_ascii_alphanumeric() {
                    true => letter,
                    false => '-',
                })
                .collect();
            let from = from.trim_matches('-');
            let from = if from.is_empty() { "machine" } else { from };
            let short = outgoing.commit.get(..SHORT_COMMIT);
            let name = branch.as_deref().or(short).unwrap_or("work");
            format!("{from}/{name}")
        }
    }
}

fn place_branch(git: &Git, wanted: &str, commit: &str) -> Result<(String, bool)> {
    let checkouts = git.line(["worktree", "list", "--porcelain"])?;
    for number in 1..100 {
        let name = match number {
            1 => wanted.to_owned(),
            _ => format!("{wanted}-{number}"),
        };
        git.run(["check-ref-format", "--branch", &name])?;
        let full = format!("{HEADS}{name}");
        let nothing = "0".repeat(commit.len());
        let old = match commit_at(git, &full) {
            Ok(old) if old == commit => return Ok((name, true)),
            Ok(old) => {
                let is_checked_out = checkouts
                    .lines()
                    .any(|line| line.strip_prefix("branch ") == Some(&full));
                let only_adds = git.succeeds(["merge-base", "--is-ancestor", &old, commit])?;
                if is_checked_out || !only_adds {
                    continue;
                }
                old
            }
            Err(_) => nothing,
        };
        git.run(["update-ref", "--no-deref", &full, commit, &old])?;
        return Ok((name, false));
    }
    bail!("no branch name is free for it")
}

#[cfg(test)]
mod tests;
