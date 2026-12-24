use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

pub const DATA_DIR_ENV: &str = "POLAR_CODE_DATA_DIR";

const APP_DIR_NAME: &str = "Polar Code";

const CHAT_FOLDERS: &str = "polar-code";

fn data_dir_override() -> Option<PathBuf> {
    env::var_os(DATA_DIR_ENV)
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
}

pub fn data_dir_is_overridden() -> bool {
    data_dir_override().is_some()
}

pub fn data_dir() -> Result<PathBuf> {
    if let Some(dir) = data_dir_override() {
        return Ok(dir);
    }
    let base = dirs::data_dir().context("this system has no user data folder")?;
    Ok(base.join(APP_DIR_NAME))
}

pub fn host_dir() -> Result<PathBuf> {
    Ok(data_dir()?.join("host"))
}

pub fn settings_file(data_dir: &Path) -> PathBuf {
    data_dir.join("settings.json")
}

pub fn models_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("models")
}

pub fn quran_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("quran")
}

pub fn chat_folders_in(home: &Path) -> PathBuf {
    home.join(CHAT_FOLDERS)
}

pub fn default_chat_folders(data_dir: &Path) -> PathBuf {
    match dirs::home_dir() {
        Some(home) => chat_folders_in(&home),
        None => data_dir.join(CHAT_FOLDERS),
    }
}

pub fn expand_home(path: &Path) -> PathBuf {
    match dirs::home_dir() {
        Some(home) => expand(path, &home),
        None => path.to_owned(),
    }
}

pub fn expand(path: &Path, home: &Path) -> PathBuf {
    match path.strip_prefix("~") {
        Ok(rest) if rest.as_os_str().is_empty() => home.to_owned(),
        Ok(rest) => home.join(rest),
        Err(_) => path.to_owned(),
    }
}

pub fn visible_folders(inside: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(inside)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.'))
        .collect();
    names.sort();
    names
}

pub fn file_name(path: &Path) -> String {
    match path.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => path.display().to_string(),
    }
}

pub fn machines_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("machines")
}

pub fn abbreviate_home(path: &Path) -> String {
    abbreviate(path, dirs::home_dir().as_deref())
}

pub fn abbreviate(path: &Path, home: Option<&Path>) -> String {
    let inside_home = home.and_then(|home| {
        let rest = path.strip_prefix(home).ok()?;
        Some(match rest.as_os_str().is_empty() {
            true => PathBuf::from("~"),
            false => Path::new("~").join(rest),
        })
    });
    match inside_home {
        Some(short) => short.display().to_string(),
        None => path.display().to_string(),
    }
}

pub fn brief(shown: &str, most: usize) -> String {
    if shown.chars().count() <= most {
        return shown.to_owned();
    }
    let mut kept = String::new();
    for part in shown.rsplit('/') {
        if !kept.is_empty() && kept.chars().count() + part.chars().count() + 3 > most {
            break;
        }
        kept = match kept.is_empty() {
            true => part.to_owned(),
            false => format!("{part}/{kept}"),
        };
    }
    format!("\u{2026}/{kept}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_path_keeps_its_end() {
        assert_eq!(brief("~/code", 12), "~/code");
        assert_eq!(brief("~/work/clients/acme", 16), "\u{2026}/clients/acme");
        assert_eq!(brief("~/work/clients/acme", 8), "\u{2026}/acme");
        assert_eq!(
            brief("/srv/a-very-long-name", 8),
            "\u{2026}/a-very-long-name",
            "the last name is never cut"
        );
    }

    #[test]
    fn a_leading_tilde_becomes_the_home_folder() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(expand_home(Path::new("~/git")), home.join("git"));
        assert_eq!(expand_home(Path::new("~")), home);
    }

    #[test]
    fn paths_inside_the_home_folder_are_shown_with_a_tilde() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(abbreviate_home(&home.join("git")), "~/git");
        assert_eq!(abbreviate_home(&home), "~");
        assert_eq!(abbreviate_home(Path::new("/srv/code")), "/srv/code");
    }

    #[test]
    fn visible_folders_leave_out_files_and_hidden_ones() {
        let folder = tempfile::tempdir().unwrap();
        for name in ["polar-code", "arc2zen", ".git"] {
            fs::create_dir(folder.path().join(name)).unwrap();
        }
        fs::write(folder.path().join("AGENTS.md"), "").unwrap();
        assert_eq!(visible_folders(folder.path()), ["arc2zen", "polar-code"]);
        assert!(visible_folders(&folder.path().join("missing")).is_empty());
    }

    #[test]
    fn a_tilde_is_the_home_that_was_given() {
        let expanded = |path: &str| expand(path.as_ref(), "/home/me".as_ref());
        assert_eq!(expanded("~").as_os_str(), "/home/me");
        assert_eq!(expanded("~/git").as_os_str(), "/home/me/git");
        assert_eq!(expanded("/srv/git").as_os_str(), "/srv/git");
    }

    #[test]
    fn other_paths_are_left_alone() {
        assert_eq!(expand_home(Path::new("/srv/code")), Path::new("/srv/code"));
        assert_eq!(
            expand_home(Path::new("relative/~")),
            Path::new("relative/~")
        );
        assert_eq!(expand_home(Path::new("~other/x")), Path::new("~other/x"));
    }
}
