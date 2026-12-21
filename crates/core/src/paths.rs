//! Where Polar Chat keeps its files.

use std::env;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// Set this to run the app against a different folder, e.g. a throwaway one
/// during development, without touching real threads.
pub const DATA_DIR_ENV: &str = "POLAR_CHAT_DATA_DIR";

const APP_DIR_NAME: &str = "Polar Chat";

/// The folder holding threads and settings. On macOS this is
/// `~/Library/Application Support/Polar Chat`.
pub fn data_dir() -> Result<PathBuf> {
    if let Some(dir) = env::var_os(DATA_DIR_ENV).filter(|dir| !dir.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    let base = dirs::data_dir().context("this system has no user data folder")?;
    Ok(base.join(APP_DIR_NAME))
}

pub fn settings_file(data_dir: &Path) -> PathBuf {
    data_dir.join("settings.json")
}

/// Where chats work when no folder has been configured: one empty folder of
/// the app's own, so that out of the box an agent is not let loose on
/// anything of the user's.
pub fn default_working_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("workspace")
}

/// Turns a leading `~` into the user's home folder, as people write paths
/// in a settings file. Anything else is returned unchanged.
pub fn expand_home(path: &Path) -> PathBuf {
    let Ok(rest) = path.strip_prefix("~") else {
        return path.to_owned();
    };
    match dirs::home_dir() {
        Some(home) => home.join(rest),
        None => path.to_owned(),
    }
}

/// The reverse of [`expand_home`], for showing a path to the user: a path
/// inside the home folder is written starting with `~`.
pub fn abbreviate_home(path: &Path) -> String {
    let inside_home = dirs::home_dir().and_then(|home| {
        let rest = path.strip_prefix(home).ok()?;
        // Joining an empty remainder would leave a trailing slash.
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
    fn other_paths_are_left_alone() {
        assert_eq!(expand_home(Path::new("/srv/code")), Path::new("/srv/code"));
        assert_eq!(
            expand_home(Path::new("relative/~")),
            Path::new("relative/~")
        );
        // A tilde that is part of a name, not a component on its own.
        assert_eq!(expand_home(Path::new("~other/x")), Path::new("~other/x"));
    }
}
