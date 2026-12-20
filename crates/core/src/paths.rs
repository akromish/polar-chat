//! Where Polar Chat keeps its files.

use std::env;
use std::path::PathBuf;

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

pub fn settings_file(data_dir: &std::path::Path) -> PathBuf {
    data_dir.join("settings.json")
}
