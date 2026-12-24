use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::files::{self, Contents, Unreadable};
use crate::git::Git;

const MOST_FILES: usize = 500;
const MOST_LINES_OF_A_FILE: usize = 4_000;
const MOST_BYTES_OF_A_FILE: usize = 400 * 1024;
const MOST_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Look {
    Same,
    Gone,
    NotARepository,
    Changes(Changes),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Changes {
    pub root: PathBuf,
    pub files: Vec<ChangedFile>,
    pub left_out: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ChangedFile {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub was: Option<String>,
    pub how: How,
    pub added: usize,
    pub removed: usize,
    pub shown: Shown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum How {
    Added,
    Changed,
    Deleted,
    Renamed,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shown {
    Diff(String),
    NotText,
    TooLong,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Same,
    Added,
    Removed,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    pub number: Option<u32>,
    pub text: String,
}

impl Changes {
    pub fn mark(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        self.hash(&mut hasher);
        hasher.finish()
    }

    pub fn added(&self) -> usize {
        self.files.iter().map(|file| file.added).sum()
    }

    pub fn removed(&self) -> usize {
        self.files.iter().map(|file| file.removed).sum()
    }
}

pub fn look(folder: &Path, since: Option<&str>, seen: Option<u64>) -> Result<Look> {
    if !folder.is_dir() {
        return Ok(Look::Gone);
    }
    let git = Git::at(folder);
    if !git.succeeds(["rev-parse", "--is-inside-work-tree"])? {
        return Ok(Look::NotARepository);
    }
    let root = git.run(["rev-parse", "--show-toplevel"])?;
    let root = PathBuf::from(as_text(root.strip_suffix(b"\n").unwrap_or(&root)));
    let changes = changes_in(root, since)?;
    Ok(match seen == Some(changes.mark()) {
        true => Look::Same,
        false => Look::Changes(changes),
    })
}

fn changes_in(root: PathBuf, since: Option<&str>) -> Result<Changes> {
    let git = Git::at(&root);
    let base = base(&git, since)?;
    let compared = git.run([
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--no-relative",
        "--find-renames",
        "--submodule=short",
        "--unified=3",
        "--raw",
        "-z",
        "--patch",
        &base,
        "--",
    ])?;
    let mut files = tracked(&compared).context("git's list of changes was not understood")?;
    let untracked = git.run(["ls-files", "--others", "--exclude-standard", "-z"])?;
    let new = untracked.split(|byte| *byte == 0);
    let new: Vec<String> = new
        .filter(|path| !path.is_empty())
        .map(as_text)
        .filter(|path| !path.ends_with('/'))
        .collect();
    let total = files.len() + new.len();
    let room = MOST_FILES.saturating_sub(files.len());
    files.extend(new.into_iter().take(room).map(|path| untold(&root, path)));
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files.truncate(MOST_FILES);
    let mut room = MOST_BYTES;
    for file in &mut files {
        let Shown::Diff(diff) = &file.shown else {
            continue;
        };
        match room.checked_sub(diff.len()) {
            Some(left) => room = left,
            None => file.shown = Shown::TooLong,
        }
    }
    Ok(Changes {
        left_out: total - files.len(),
        root,
        files,
    })
}

fn base(git: &Git, since: Option<&str>) -> Result<String> {
    let exists = |commit: &str| {
        let commit = format!("{commit}^{{commit}}");
        git.succeeds([
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            &commit,
        ])
    };
    if let Some(since) = since
        && exists(since)?
    {
        return Ok(since.to_owned());
    }
    match exists("HEAD")? {
        true => Ok("HEAD".to_owned()),
        false => git.line(["hash-object", "-t", "tree", "--stdin"]),
    }
}

fn tracked(compared: &[u8]) -> Option<Vec<ChangedFile>> {
    let mut rest = compared;
    let mut listed = Vec::new();
    while let Some(entry) = rest.strip_prefix(b":") {
        let (details, after) = until_nul(entry)?;
        let status = as_text(details.rsplit(|byte| *byte == b' ').next()?);
        let (path, after) = until_nul(after)?;
        let (was, path, after) = match status.starts_with(['R', 'C']) {
            true => {
                let (new, after) = until_nul(after)?;
                (Some(as_text(path)), as_text(new), after)
            }
            false => (None, as_text(path), after),
        };
        listed.push((status, was, path));
        rest = after;
    }
    let patch = as_text(rest.strip_prefix(b"\0").unwrap_or(rest));
    let mut sections = sections(&patch).into_iter();
    let mut files: Vec<ChangedFile> = Vec::with_capacity(listed.len());
    for (status, was, path) in listed {
        let how = match status.chars().next()? {
            'U' if files.iter().any(|file| file.path == path) => continue,
            'A' => How::Added,
            'D' => How::Deleted,
            'R' => How::Renamed,
            'C' => How::Added,
            _ => How::Changed,
        };
        let count = match status.chars().next()? {
            'U' => 0,
            'T' => 2,
            _ => 1,
        };
        let mut file = ChangedFile {
            path,
            was: was.filter(|_| how == How::Renamed),
            how,
            added: 0,
            removed: 0,
            shown: Shown::Diff(String::new()),
        };
        for section in sections.by_ref().take(count) {
            file.take(section);
        }
        if let Some(known) = files.iter_mut().find(|known| known.path == file.path) {
            *known = file;
            continue;
        }
        files.push(file);
    }
    Some(files)
}

fn until_nul(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let end = bytes.iter().position(|byte| *byte == 0)?;
    Some((&bytes[..end], &bytes[end + 1..]))
}

fn as_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn sections(patch: &str) -> Vec<Vec<&str>> {
    let mut sections: Vec<Vec<&str>> = Vec::new();
    for line in patch.split('\n') {
        if line.starts_with("diff --git ") {
            sections.push(Vec::new());
        }
        if let Some(section) = sections.last_mut() {
            section.push(line);
        }
    }
    sections
}

impl ChangedFile {
    fn take(&mut self, section: Vec<&str>) {
        let start = section.iter().position(|line| line.starts_with("@@"));
        let Some(start) = start else {
            if section.iter().any(|line| line.starts_with("Binary files ")) {
                self.shown = Shown::NotText;
            }
            return;
        };
        let lines: Vec<&str> = section[start..]
            .iter()
            .copied()
            .filter(|line| line.starts_with([' ', '+', '-', '@']))
            .collect();
        self.added += count(&lines, '+');
        self.removed += count(&lines, '-');
        let diff = lines.join("\n");
        let Shown::Diff(known) = &mut self.shown else {
            return;
        };
        if !known.is_empty() {
            known.push('\n');
        }
        known.push_str(&diff);
        if lines.len() > MOST_LINES_OF_A_FILE || known.len() > MOST_BYTES_OF_A_FILE {
            self.shown = Shown::TooLong;
        }
    }
}

fn count(lines: &[&str], sign: char) -> usize {
    lines.iter().filter(|line| line.starts_with(sign)).count()
}

fn untold(root: &Path, path: String) -> ChangedFile {
    let whole = root.join(&path);
    let is_link = whole.is_symlink();
    let text = match is_link {
        true => fs::read_link(&whole)
            .map(|target| target.display().to_string())
            .map_err(Unreadable::from),
        false => match files::read(&whole) {
            Ok(Contents::Text(text) | Contents::Markdown(text)) => Ok(text),
            Ok(Contents::Image { .. }) => Err(Unreadable::NotText),
            Err(problem) => Err(problem),
        },
    };
    let mut file = ChangedFile {
        path,
        was: None,
        how: How::Added,
        added: 0,
        removed: 0,
        shown: Shown::Diff(String::new()),
    };
    match text {
        Ok(text) if text.is_empty() => {}
        Ok(text) => {
            let lines: Vec<String> = text.lines().map(|line| format!("+{line}")).collect();
            let hunk = format!("@@ -0,0 +1,{} @@", lines.len());
            let section = [hunk.as_str()].into_iter();
            file.take(section.chain(lines.iter().map(String::as_str)).collect());
        }
        Err(Unreadable::TooLarge) => file.shown = Shown::TooLong,
        Err(_) => file.shown = Shown::NotText,
    }
    file
}

pub fn lines_of(diff: &str) -> Vec<DiffLine> {
    let (mut old, mut new) = (0, 0);
    let mut lines = Vec::new();
    for line in diff.lines() {
        if let Some(hunk) = line.strip_prefix("@@ ") {
            let (places, about) = hunk.split_once(" @@").unwrap_or((hunk, ""));
            let start = |sign| {
                let place = places
                    .split(' ')
                    .find_map(|place| place.strip_prefix(sign))?;
                place.split(',').next()?.parse::<u32>().ok()
            };
            (old, new) = (start('-').unwrap_or(1), start('+').unwrap_or(1));
            if new > 1 || !lines.is_empty() {
                lines.push(DiffLine {
                    kind: LineKind::Skipped,
                    number: None,
                    text: about.trim().to_owned(),
                });
            }
            continue;
        }
        let Some(sign) = line.chars().next() else {
            continue;
        };
        let (kind, number) = match sign {
            '+' => (LineKind::Added, new),
            '-' => (LineKind::Removed, old),
            _ => (LineKind::Same, new),
        };
        if kind != LineKind::Added {
            old += 1;
        }
        if kind != LineKind::Removed {
            new += 1;
        }
        lines.push(DiffLine {
            kind,
            number: Some(number),
            text: line[sign.len_utf8()..].to_owned(),
        });
    }
    lines
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use tempfile::TempDir;

    use super::*;

    fn git(folder: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(folder)
            .args(["-c", "user.name=A", "-c", "user.email=a@example.com"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}");
        as_text(&output.stdout).trim().to_owned()
    }

    fn repository(files: &[(&str, &str)]) -> TempDir {
        let folder = tempfile::tempdir().unwrap();
        git(folder.path(), &["init", "-q"]);
        write(folder.path(), files);
        git(folder.path(), &["add", "."]);
        git(folder.path(), &["commit", "-qm", "First"]);
        folder
    }

    fn write(folder: &Path, files: &[(&str, &str)]) {
        for (name, text) in files {
            let path = folder.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
    }

    fn changes(folder: &Path, since: Option<&str>) -> Changes {
        match look(folder, since, None).unwrap() {
            Look::Changes(changes) => changes,
            other => panic!("{other:?}"),
        }
    }

    fn told(changes: &Changes) -> Vec<(&str, How, usize, usize)> {
        let files = changes.files.iter();
        files
            .map(|file| (file.path.as_str(), file.how, file.added, file.removed))
            .collect()
    }

    #[test]
    fn every_kind_of_change_is_listed_by_path_with_its_lines() {
        let folder = repository(&[
            ("a.txt", "one\ntwo\nthree\n"),
            ("gone.txt", "bye\n"),
            ("old name.txt", "1\n2\n3\n4\n5\n"),
            ("picture", "\0one"),
            (".gitignore", "ignored\n"),
        ]);
        let root = folder.path();
        write(
            root,
            &[
                ("a.txt", "one\nTWO\nthree"),
                ("picture", "\0two"),
                ("ignored", "secret\n"),
                ("sub/née.txt", "hello\nthere\n"),
                ("empty", ""),
            ],
        );
        fs::remove_file(root.join("gone.txt")).unwrap();
        git(root, &["mv", "old name.txt", "new name.txt"]);

        let changes = changes(&root.join("sub"), None);
        assert_eq!(
            told(&changes),
            [
                ("a.txt", How::Changed, 2, 2),
                ("empty", How::Added, 0, 0),
                ("gone.txt", How::Deleted, 0, 1),
                ("new name.txt", How::Renamed, 0, 0),
                ("picture", How::Changed, 0, 0),
                ("sub/née.txt", How::Added, 2, 0),
            ]
        );
        assert_eq!(changes.root, root.canonicalize().unwrap());
        assert_eq!(changes.files[3].was.as_deref(), Some("old name.txt"));
        assert_eq!(changes.files[4].shown, Shown::NotText);
        assert_eq!((changes.added(), changes.removed()), (4, 3));
        let new = Shown::Diff("@@ -0,0 +1,2 @@\n+hello\n+there".into());
        assert_eq!(changes.files[5].shown, new);
    }

    #[test]
    fn a_file_that_became_a_link_is_one_change() {
        let folder = repository(&[("a", "text\n"), ("b", "text b\n")]);
        let root = folder.path();
        fs::remove_file(root.join("a")).unwrap();
        std::os::unix::fs::symlink("/etc/hosts", root.join("a")).unwrap();
        std::os::unix::fs::symlink("/etc/hosts", root.join("new")).unwrap();
        write(root, &[("b", "text c\n")]);
        let changes = changes(root, None);
        assert_eq!(
            told(&changes),
            [
                ("a", How::Changed, 1, 1),
                ("b", How::Changed, 1, 1),
                ("new", How::Added, 1, 0),
            ]
        );
        let target = Shown::Diff("@@ -0,0 +1,1 @@\n+/etc/hosts".into());
        assert_eq!(changes.files[2].shown, target, "a link is not followed");
    }

    #[test]
    fn a_conflict_is_listed_once() {
        let folder = repository(&[("a.txt", "one\n"), ("b.txt", "same\n")]);
        let root = folder.path();
        let first = git(root, &["branch", "--show-current"]);
        git(root, &["checkout", "-qb", "other"]);
        write(root, &[("a.txt", "theirs\n")]);
        git(root, &["commit", "-qam", "Theirs"]);
        git(root, &["checkout", "-q", &first]);
        fs::remove_file(root.join("a.txt")).unwrap();
        write(root, &[("b.txt", "ours\n")]);
        git(root, &["commit", "-qam", "Ours"]);
        let merged = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["-c", "user.name=A", "-c", "user.email=a@example.com"])
            .args(["merge", "-q", "other"])
            .output()
            .unwrap();
        assert!(!merged.status.success());
        write(root, &[("b.txt", "more\n")]);
        let changes = changes(root, None);
        let paths: Vec<&str> = changes.files.iter().map(|file| &*file.path).collect();
        assert_eq!(paths, ["a.txt", "b.txt"]);
        assert_eq!(changes.files[1].added, 1, "each file has its own lines");
    }

    #[test]
    fn a_worktree_can_be_compared_with_where_it_started() {
        let folder = repository(&[("a.txt", "one\n")]);
        let root = folder.path();
        let start = git(root, &["rev-parse", "HEAD"]);
        write(root, &[("a.txt", "two\n")]);
        git(root, &["commit", "-qam", "Second"]);
        assert_eq!(told(&changes(root, None)), []);
        let since = changes(root, Some(&start));
        assert_eq!(told(&since), [("a.txt", How::Changed, 1, 1)]);
        let unknown = "1".repeat(40);
        assert_eq!(told(&changes(root, Some(&unknown))), []);
        assert_eq!(told(&changes(root, Some("--output=/tmp/x"))), []);
    }

    #[test]
    fn a_repository_without_a_commit_shows_everything() {
        let folder = tempfile::tempdir().unwrap();
        git(folder.path(), &["init", "-q"]);
        write(folder.path(), &[("a.txt", "one\n"), ("b.txt", "two\n")]);
        git(folder.path(), &["add", "a.txt"]);
        let changes = changes(folder.path(), None);
        assert_eq!(
            told(&changes),
            [("a.txt", How::Added, 1, 0), ("b.txt", How::Added, 1, 0)]
        );
    }

    #[test]
    fn what_was_already_seen_is_not_sent_again() {
        let folder = repository(&[("a.txt", "one\n")]);
        write(folder.path(), &[("a.txt", "two\n")]);
        let mark = changes(folder.path(), None).mark();
        let look_again = || look(folder.path(), None, Some(mark)).unwrap();
        assert_eq!(look_again(), Look::Same);
        write(folder.path(), &[("a.txt", "three\n")]);
        assert!(matches!(look_again(), Look::Changes(_)));
    }

    #[test]
    fn a_folder_outside_git_and_one_that_is_gone_are_not_errors() {
        let folder = tempfile::tempdir().unwrap();
        let look = |path: &Path| look(path, None, None).unwrap();
        assert_eq!(look(folder.path()), Look::NotARepository);
        assert_eq!(look(&folder.path().join("gone")), Look::Gone);
    }

    #[test]
    fn a_very_long_change_keeps_its_counts_but_not_its_lines() {
        let folder = repository(&[("a.txt", "one\n")]);
        let long = "line\n".repeat(MOST_LINES_OF_A_FILE + 1);
        write(folder.path(), &[("a.txt", &long), ("b.txt", &long)]);
        let changes = changes(folder.path(), None);
        for file in &changes.files {
            assert_eq!(file.shown, Shown::TooLong, "{}", file.path);
            assert_eq!(file.added, MOST_LINES_OF_A_FILE + 1);
        }
    }

    #[test]
    fn lines_carry_the_numbers_they_have_in_the_file() {
        let diff = "@@ -1,2 +1,2 @@\n a\n-b\n+B\n@@ -9,2 +9,3 @@ fn main() {\n x\n+y\n z";
        let lines: Vec<(LineKind, Option<u32>, String)> = lines_of(diff)
            .into_iter()
            .map(|line| (line.kind, line.number, line.text))
            .collect();
        let expected = [
            (LineKind::Same, Some(1), "a"),
            (LineKind::Removed, Some(2), "b"),
            (LineKind::Added, Some(2), "B"),
            (LineKind::Skipped, None, "fn main() {"),
            (LineKind::Same, Some(9), "x"),
            (LineKind::Added, Some(10), "y"),
            (LineKind::Same, Some(11), "z"),
        ];
        let expected = expected.map(|(kind, number, text)| (kind, number, text.to_owned()));
        assert_eq!(lines, expected);
    }
}
