use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

pub const DATA_DIR_ENV: &str = "POLAR_CODE_DATA_DIR";

const APP_DIR_NAME: &str = "Polar Code";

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

pub fn settings_file(data_dir: &Path) -> PathBuf {
    data_dir.join("settings.json")
}

pub fn models_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("models")
}

pub fn quran_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("quran")
}

pub fn default_working_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("workspace")
}

pub fn expand_home(path: &Path) -> PathBuf {
    let Ok(rest) = path.strip_prefix("~") else {
        return path.to_owned();
    };
    match dirs::home_dir() {
        Some(home) => home.join(rest),
        None => path.to_owned(),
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

pub fn abbreviate_home(path: &Path) -> String {
    let inside_home = dirs::home_dir().and_then(|home| {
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

#[cfg(test)]
mod tests {
    use super::*;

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
    fn other_paths_are_left_alone() {
        assert_eq!(expand_home(Path::new("/srv/code")), Path::new("/srv/code"));
        assert_eq!(
            expand_home(Path::new("relative/~")),
            Path::new("relative/~")
        );
        assert_eq!(expand_home(Path::new("~other/x")), Path::new("~other/x"));
    }
}
