use std::borrow::Cow;
use std::env;
use std::fmt;
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::message::{self, MAX_IMAGE_BYTES, image_media_type};
use crate::paths::expand_home;

const MOST_ENTRIES: usize = 2_000;
const NOT_LISTED: [&str; 2] = [".git", ".DS_Store"];
pub const MAX_TEXT_BYTES: u64 = 2 * 1024 * 1024;

const MAX_MENTION_LENGTH: usize = 200;

const ESCAPE: char = '\u{1b}';

const MARKDOWN_EXTENSIONS: [&str; 2] = ["md", "markdown"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileLink {
    pub path: PathBuf,
    pub line: Option<u32>,
}

impl FileLink {
    pub fn new(path: &Path, folder: &Path) -> Self {
        Self {
            path: without_dots(&folder.join(expand_home(path))),
            line: None,
        }
    }

    pub fn from_url(url: &str, folders: &[PathBuf]) -> Option<Self> {
        let url = url.trim();
        let (place, fragment) = match url.split_once('#') {
            Some((place, fragment)) => (place, Some(fragment)),
            None => (url, None),
        };
        let place = match place.strip_prefix("file://") {
            Some(rest) => {
                let rest = rest.strip_prefix("localhost").unwrap_or(rest);
                rest.starts_with('/').then_some(rest)?
            }
            None if has_scheme(place) => return None,
            None => place,
        };
        let decoded = percent_decoded(place)?;
        let (path, line) = split_line(&decoded);
        if path.is_empty() {
            return None;
        }
        let line = line.or_else(|| fragment.and_then(fragment_line));
        let mut found = folders.iter().map(|folder| Self {
            line,
            ..Self::new(Path::new(path), folder)
        });
        let first = found.next()?;
        if first.path.exists() {
            return Some(first);
        }
        Some(found.find(|link| link.path.exists()).unwrap_or(first))
    }

    pub fn mentioned(text: &str, folders: &[PathBuf]) -> Option<Self> {
        let looks_like_a_path = text.len() <= MAX_MENTION_LENGTH
            && text.contains(['/', '.'])
            && !text.contains(char::is_control)
            && !text.contains("://");
        if !looks_like_a_path {
            return None;
        }
        let (path, line) = split_line(text);
        folders
            .iter()
            .map(|folder| Self {
                line,
                ..Self::new(Path::new(path), folder)
            })
            .find(|link| is_near(&link.path, folders) && link.path.is_file())
    }
}

fn is_near(path: &Path, folders: &[PathBuf]) -> bool {
    folders
        .iter()
        .cloned()
        .chain(dirs::home_dir())
        .chain([env::temp_dir(), "/tmp".into(), "/private/tmp".into()])
        .any(|folder| path.starts_with(folder))
}

fn has_scheme(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once(':') else {
        return false;
    };
    let named_like_one = scheme.starts_with(|first: char| first.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "+-.".contains(character));
    let is_line_of_a_file = scheme.contains('.') && rest.starts_with(|c: char| c.is_ascii_digit());
    named_like_one && !is_line_of_a_file
}

fn split_line(text: &str) -> (&str, Option<u32>) {
    let mut path = text;
    let mut line = None;
    for _ in 0..2 {
        let Some((before, number)) = path.rsplit_once(':') else {
            break;
        };
        let first = number.split('-').next().unwrap_or(number);
        let Some(number) = line_number(first).filter(|_| !before.is_empty()) else {
            break;
        };
        path = before;
        line = Some(number);
    }
    (path, line)
}

fn fragment_line(fragment: &str) -> Option<u32> {
    let digits = fragment.strip_prefix(['L', 'l'])?;
    let end = digits
        .find(|character: char| !character.is_ascii_digit())
        .unwrap_or(digits.len());
    line_number(&digits[..end])
}

fn line_number(digits: &str) -> Option<u32> {
    digits
        .bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| digits.parse().ok())
        .flatten()
        .filter(|line| *line > 0)
}

fn percent_decoded(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let escaped = (bytes[index] == b'%')
            .then(|| bytes.get(index + 1..index + 3))
            .flatten()
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 16).ok());
        decoded.push(escaped.unwrap_or(bytes[index]));
        index += if escaped.is_some() { 3 } else { 1 };
    }
    String::from_utf8(decoded)
        .ok()
        .filter(|text| !text.contains('\0'))
}

fn without_dots(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                plain.pop();
            }
            part => plain.push(part),
        }
    }
    plain
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Contents {
    Markdown(String),
    Text(String),
    Image {
        media_type: &'static str,
        bytes: Arc<[u8]>,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum EncodedContents<'a> {
    Markdown(Cow<'a, str>),
    Text(Cow<'a, str>),
    Image(String),
}

impl Serialize for Contents {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Markdown(text) => EncodedContents::Markdown(text.into()),
            Self::Text(text) => EncodedContents::Text(text.into()),
            Self::Image { bytes, .. } => EncodedContents::Image(message::encoded(bytes)),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Contents {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match EncodedContents::deserialize(deserializer)? {
            EncodedContents::Markdown(text) => Self::Markdown(text.into_owned()),
            EncodedContents::Text(text) => Self::Text(text.into_owned()),
            EncodedContents::Image(data) => {
                let bytes = message::decoded(&data).map_err(D::Error::custom)?;
                let media_type = image_media_type(&bytes)
                    .ok_or_else(|| D::Error::custom("this is not an image"))?;
                Self::Image {
                    media_type,
                    bytes: bytes.into(),
                }
            }
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Unreadable {
    Missing,
    Folder,
    TooLarge,
    NotText,
    Failed(String),
}

impl fmt::Display for Unreadable {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Missing => write!(formatter, "There is no file here."),
            Self::Folder => write!(formatter, "This is a folder, not a file."),
            Self::TooLarge => write!(formatter, "This file is too large to show here."),
            Self::NotText => write!(formatter, "This file is neither text nor an image."),
            Self::Failed(reason) => write!(formatter, "This file could not be read: {reason}"),
        }
    }
}

impl From<std::io::Error> for Unreadable {
    fn from(error: std::io::Error) -> Self {
        match error.kind() {
            ErrorKind::NotFound | ErrorKind::NotADirectory => Self::Missing,
            _ => Self::Failed(error.to_string()),
        }
    }
}

pub fn read(path: &Path) -> Result<Contents, Unreadable> {
    let details = fs::metadata(path)?;
    if details.is_dir() {
        return Err(Unreadable::Folder);
    }
    if !details.is_file() {
        return Err(Unreadable::NotText);
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_IMAGE_BYTES + 1)
        .read_to_end(&mut bytes)?;
    let size = bytes.len() as u64;
    if let Some(media_type) = image_media_type(&bytes) {
        return match size > MAX_IMAGE_BYTES {
            true => Err(Unreadable::TooLarge),
            false => Ok(Contents::Image {
                media_type,
                bytes: bytes.into(),
            }),
        };
    }
    if bytes.contains(&0) {
        return Err(Unreadable::NotText);
    }
    if size > MAX_TEXT_BYTES {
        return Err(Unreadable::TooLarge);
    }
    let text = String::from_utf8(bytes).map_err(|_| Unreadable::NotText)?;
    let text = match text.strip_prefix('\u{feff}') {
        Some(rest) => rest.to_owned(),
        None => text,
    };
    let text = match text.contains(ESCAPE) {
        true => as_printed(&text),
        false => text,
    };
    Ok(match is_markdown(path) {
        true => Contents::Markdown(text),
        false => Contents::Text(text),
    })
}

fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            MARKDOWN_EXTENSIONS
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Entry {
    pub is_file: bool,
    pub name: String,
}

pub fn list(folder: &Path) -> Result<Vec<Entry>, Unreadable> {
    let mut entries: Vec<Entry> = fs::read_dir(folder)?
        .flatten()
        .map(|entry| Entry {
            is_file: !entry.path().is_dir(),
            name: entry.file_name().to_string_lossy().into_owned(),
        })
        .filter(|entry| !NOT_LISTED.contains(&entry.name.as_str()))
        .collect();
    entries.sort_by_cached_key(|entry| {
        let name = entry.name.to_lowercase();
        (entry.is_file, name, entry.name.clone())
    });
    entries.truncate(MOST_ENTRIES);
    Ok(entries)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    changed: Option<SystemTime>,
    size: u64,
}

pub fn stamp(path: &Path) -> Option<Stamp> {
    let details = fs::metadata(path).ok()?;
    Some(Stamp {
        changed: details.modified().ok(),
        size: details.len(),
    })
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tail {
    pub text: String,
    pub cut: bool,
}

pub fn tail(path: &Path, most_bytes: u64, most_lines: usize) -> Result<Tail, Unreadable> {
    let details = fs::metadata(path)?;
    if !details.is_file() {
        return Err(Unreadable::NotText);
    }
    let skipped = details.len().saturating_sub(most_bytes);
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(skipped))?;
    let mut bytes = Vec::new();
    file.take(most_bytes).read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    let whole_lines = match text.split_once('\n') {
        Some((_, rest)) if skipped > 0 => rest,
        _ => &text,
    };
    let plain = as_printed(whole_lines);
    let lines: Vec<&str> = plain.trim_end().lines().collect();
    let hidden = lines.len().saturating_sub(most_lines);
    Ok(Tail {
        text: lines[hidden..].join("\n"),
        cut: skipped > 0 || hidden > 0,
    })
}

pub fn end_of(text: &str, most_chars: usize, most_lines: usize) -> Tail {
    let text = text.trim_end();
    let lines: Vec<&str> = text.lines().collect();
    let last = lines[lines.len().saturating_sub(most_lines)..].join("\n");
    let skipped = last.chars().count().saturating_sub(most_chars);
    let kept: String = last.chars().skip(skipped).collect();
    Tail {
        cut: kept.len() < text.len(),
        text: kept,
    }
}

fn as_printed(text: &str) -> String {
    let plain = without_escapes(text);
    let lines = plain.split('\n').map(|line| {
        let line = line.trim_end_matches('\r');
        line.rsplit('\r').next().unwrap_or(line)
    });
    lines.collect::<Vec<_>>().join("\n")
}

fn without_escapes(text: &str) -> String {
    const BELL: char = '\u{7}';
    let mut plain = String::with_capacity(text.len());
    let mut characters = text.chars().peekable();
    while let Some(character) = characters.next() {
        if character != ESCAPE {
            if !character.is_control() || "\n\r\t".contains(character) {
                plain.push(character);
            }
            continue;
        }
        match characters.next() {
            Some('[') => {
                characters.find(|character| ('@'..='~').contains(character));
            }
            Some(']') => {
                while let Some(character) = characters.next() {
                    if character == BELL {
                        break;
                    }
                    if character == ESCAPE {
                        characters.next_if_eq(&'\\');
                        break;
                    }
                }
            }
            Some(' '..='/') => {
                characters.next();
            }
            _ => {}
        }
    }
    plain
}

pub fn quoted(path: &str, selection: &str, markdown: bool) -> String {
    let selection = selection.trim_matches('\n').trim_end();
    if selection.trim().is_empty() {
        return format!("`{path}`");
    }
    if !markdown {
        return format!("From `{path}`:\n\n{}", fenced(selection));
    }
    let quote: Vec<String> = selection
        .lines()
        .map(|line| match line.trim_end() {
            "" => ">".to_owned(),
            line => format!("> {line}"),
        })
        .collect();
    format!("From `{path}`:\n\n{}", quote.join("\n"))
}

pub fn fenced(text: &str) -> String {
    let longest_run = text
        .split(|character| character != '`')
        .map(str::len)
        .max()
        .unwrap_or(0);
    let fence = "`".repeat((longest_run + 1).max(3));
    format!("{fence}\n{}\n{fence}", text.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_text_is_cut_to_its_end() {
        let end = |text: &str, chars: usize, lines: usize| {
            let Tail { text, cut } = end_of(text, chars, lines);
            (text, cut)
        };
        assert_eq!(end("one\ntwo\n\n", 100, 10), ("one\ntwo".into(), false));
        assert_eq!(end("one\ntwo\nthree", 100, 2), ("two\nthree".into(), true));
        assert_eq!(end("one\nzwölf", 3, 10), ("ölf".into(), true));
        assert_eq!(end("", 3, 10), (String::new(), false));
    }

    #[test]
    fn a_folder_is_listed_with_its_folders_first() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        for name in [".git", "src", "Assets"] {
            fs::create_dir(root.join(name)).unwrap();
        }
        for name in ["zebra.txt", "Apple.txt", ".env", ".DS_Store"] {
            fs::write(root.join(name), "").unwrap();
        }
        std::os::unix::fs::symlink(root.join("src"), root.join("linked")).unwrap();
        std::os::unix::fs::symlink("nowhere", root.join("broken")).unwrap();
        let listed: Vec<(bool, String)> = list(root)
            .unwrap()
            .into_iter()
            .map(|entry| (entry.is_file, entry.name))
            .collect();
        let expected = [
            (false, "Assets"),
            (false, "linked"),
            (false, "src"),
            (true, ".env"),
            (true, "Apple.txt"),
            (true, "broken"),
            (true, "zebra.txt"),
        ];
        let expected = expected.map(|(is_file, name)| (is_file, name.to_owned()));
        assert_eq!(listed, expected);
        assert_eq!(list(&root.join("gone")), Err(Unreadable::Missing));
    }

    #[test]
    fn the_end_of_an_output_reads_as_a_terminal_would_show_it() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("run.output");
        let end = |text: &str, bytes: u64, lines: usize| {
            fs::write(&path, text).unwrap();
            let Tail { text, cut } = tail(&path, bytes, lines).unwrap();
            (text, cut)
        };
        let whole = |text: &str| end(text, 1_000, 100).0;
        assert_eq!(whole("one\ntwo\n"), "one\ntwo");
        assert_eq!(whole("\u{1b}[1;32mok\u{1b}[0m done"), "ok done");
        assert_eq!(whole("10%\r50%\r100%\r\nready\r\n"), "100%\nready");
        assert_eq!(whole("\u{1b}]0;title\u{7}a\u{1b}]8;;x\u{1b}\\b"), "ab");
        assert_eq!(whole("\u{1b}(Btext\u{1b}[2K\u{1b}"), "text");
        assert_eq!(whole(""), "");
        fs::write(&path, "\u{1b}[32mok\u{1b}[0m\n").unwrap();
        assert_eq!(read(&path), Ok(Contents::Text("ok\n".into())));

        assert_eq!(end("1\n2\n3\n4\n", 1_000, 2), ("3\n4".into(), true));
        assert_eq!(
            end("first\nsecond\nthird\n", 10, 100),
            ("third".into(), true)
        );
        assert_eq!(end("one\ntwo", 7, 2), ("one\ntwo".into(), false));
        assert_eq!(tail(folder.path(), 10, 10), Err(Unreadable::NotText));
        assert_eq!(
            tail(&folder.path().join("none"), 10, 10),
            Err(Unreadable::Missing)
        );
    }

    fn link(url: &str) -> Option<(String, Option<u32>)> {
        FileLink::from_url(url, &["/work/app".into()])
            .map(|link| (link.path.display().to_string(), link.line))
    }

    fn at(path: &str, line: Option<u32>) -> Option<(String, Option<u32>)> {
        Some((path.to_owned(), line))
    }

    #[test]
    fn a_link_to_a_file_is_told_from_a_link_to_the_web() {
        assert_eq!(link("docs/report.md"), at("/work/app/docs/report.md", None));
        assert_eq!(link("./a/../b.md"), at("/work/app/b.md", None));
        assert_eq!(link("../notes.md"), at("/work/notes.md", None));
        assert_eq!(link("/tmp/report.md"), at("/tmp/report.md", None));
        assert_eq!(link("file:///tmp/a.md"), at("/tmp/a.md", None));
        assert_eq!(link("file://localhost/tmp/a.md"), at("/tmp/a.md", None));
        assert_eq!(link("My%20Report.md"), at("/work/app/My Report.md", None));
        assert_eq!(link("50%.md"), at("/work/app/50%.md", None));

        for elsewhere in [
            "https://example.com/report.md",
            "http://localhost:3000",
            "localhost:3000",
            "mailto:someone@example.com",
            "vscode://file/tmp/a.md",
            "file://server/share/a.md",
            "data:text/plain,hi",
            "#findings",
            "",
        ] {
            assert_eq!(link(elsewhere), None, "{elsewhere}");
        }
    }

    #[test]
    fn a_link_can_name_a_line() {
        for url in [
            "src/main.rs:42",
            "src/main.rs:42:7",
            "src/main.rs:42-50",
            "src/main.rs#L42",
            "src/main.rs#L42-L50",
            "src/main.rs#L42C5",
        ] {
            assert_eq!(link(url), at("/work/app/src/main.rs", Some(42)), "{url}");
        }
        assert_eq!(link("main.rs:42"), at("/work/app/main.rs", Some(42)));
        assert_eq!(link("report.md#findings"), at("/work/app/report.md", None));
        assert_eq!(link("report.md:0"), at("/work/app/report.md:0", None));
    }

    #[test]
    fn a_link_is_looked_for_in_each_folder() {
        let root = tempfile::tempdir().unwrap();
        let docs = root.path().join("docs");
        fs::create_dir(&docs).unwrap();
        fs::write(root.path().join("main.rs"), "").unwrap();
        let folders = [docs.clone(), root.path().to_owned()];
        let found = |url| FileLink::from_url(url, &folders).unwrap().path;
        assert_eq!(found("main.rs"), root.path().join("main.rs"));
        assert_eq!(
            found("gone.rs"),
            docs.join("gone.rs"),
            "a file in neither is named beside the document"
        );
    }

    #[test]
    fn only_a_file_that_exists_counts_as_mentioned() {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("docs")).unwrap();
        fs::write(folder.path().join("docs/report.md"), "# Hi").unwrap();
        fs::write(folder.path().join("Makefile"), "").unwrap();
        let folders = [folder.path().to_owned()];
        let mentioned = |text: &str| FileLink::mentioned(text, &folders);

        let report = folder.path().join("docs/report.md");
        assert_eq!(mentioned("docs/report.md").unwrap().path, report);
        assert_eq!(mentioned("docs/report.md:12").unwrap().line, Some(12));
        assert_eq!(mentioned(report.to_str().unwrap()).unwrap().path, report);

        for other in ["docs/missing.md", "docs", "docs/", "Makefile", "a.b()", "."] {
            assert_eq!(mentioned(other), None, "{other}");
        }
    }

    #[test]
    fn a_mention_far_from_the_chat_is_not_looked_for() {
        let folders = [PathBuf::from("/work/app")];
        assert!(is_near(Path::new("/work/app/a.md"), &folders));
        assert!(is_near(Path::new("/tmp/a.md"), &folders));
        assert!(!is_near(Path::new("/net/server/a.md"), &folders));
        assert_eq!(FileLink::mentioned("/etc/hosts", &folders), None);
    }

    #[test]
    fn a_file_is_read_as_what_it_holds() {
        let folder = tempfile::tempdir().unwrap();
        let write = |name: &str, bytes: &[u8]| {
            let path = folder.path().join(name);
            fs::write(&path, bytes).unwrap();
            read(&path)
        };
        assert_eq!(
            write("report.MD", b"\xef\xbb\xbf# Report"),
            Ok(Contents::Markdown("# Report".into()))
        );
        assert_eq!(
            write("main.rs", b"fn main() {}"),
            Ok(Contents::Text("fn main() {}".into()))
        );
        assert!(matches!(
            write("picture.md", b"\x89PNG\r\n\x1a\n0000"),
            Ok(Contents::Image {
                media_type: "image/png",
                ..
            })
        ));
        assert_eq!(write("program", b"a\0b"), Err(Unreadable::NotText));
        assert_eq!(write("latin.txt", b"caf\xe9"), Err(Unreadable::NotText));
        let long = vec![b'a'; MAX_TEXT_BYTES as usize + 1];
        assert_eq!(write("long.txt", &long), Err(Unreadable::TooLarge));
        assert_eq!(read(folder.path()), Err(Unreadable::Folder));
        assert_eq!(
            read(&folder.path().join("gone.md")),
            Err(Unreadable::Missing)
        );
        assert_eq!(read(Path::new("/dev/null")), Err(Unreadable::NotText));
    }

    #[test]
    fn a_change_to_a_file_changes_its_stamp() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("report.md");
        assert_eq!(stamp(&path), None);
        fs::write(&path, "one").unwrap();
        let first = stamp(&path);
        assert!(first.is_some());
        assert_eq!(stamp(&path), first);
        fs::write(&path, "one two").unwrap();
        assert_ne!(stamp(&path), first);
    }

    #[test]
    fn a_selection_is_quoted_with_the_file_it_came_from() {
        assert_eq!(quoted("docs/a.md", " \n", true), "`docs/a.md`");
        assert_eq!(
            quoted("docs/a.md", "First\n\nSecond\n", true),
            "From `docs/a.md`:\n\n> First\n>\n> Second"
        );
        assert_eq!(
            quoted("a.rs", "\n    let x = 1;\n", false),
            "From `a.rs`:\n\n```\n    let x = 1;\n```"
        );
    }

    #[test]
    fn a_fence_is_longer_than_any_in_the_text() {
        assert_eq!(fenced("a"), "```\na\n```");
        assert_eq!(fenced("```\na\n```"), "````\n```\na\n```\n````");
    }
}
