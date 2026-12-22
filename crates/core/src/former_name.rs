use std::fs;
use std::path::Path;

use anyhow::{Context, Result};

use crate::paths;

const FORMER_DATA_DIR: &str = "Polar Chat";

const BROWSER_STORES: [[&str; 2]; 2] = [
    ["WebKit/polar-chat", "WebKit/polar-code"],
    [
        "HTTPStorages/polar-chat.binarycookies",
        "HTTPStorages/polar-code.binarycookies",
    ],
];

pub fn move_data(data_dir: &Path) -> Result<()> {
    if paths::data_dir_is_overridden() {
        return Ok(());
    }
    move_and_link(&data_dir.with_file_name(FORMER_DATA_DIR), data_dir)
}

pub fn copy_browser_stores() -> Result<()> {
    if !cfg!(target_os = "macos") {
        return Ok(());
    }
    let home = dirs::home_dir().context("this system has no home folder")?;
    copy_browser_stores_in(&home.join("Library"))
}

fn move_and_link(from: &Path, to: &Path) -> Result<()> {
    if to.exists() || from.is_symlink() || !from.is_dir() {
        return Ok(());
    }
    fs::rename(from, to)
        .with_context(|| format!("moving {} to {}", from.display(), to.display()))?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, from)
        .with_context(|| format!("linking {} to {}", from.display(), to.display()))?;
    Ok(())
}

fn copy_browser_stores_in(library: &Path) -> Result<()> {
    for [from, to] in BROWSER_STORES {
        let (from, to) = (library.join(from), library.join(to));
        if to.exists() || !from.exists() {
            continue;
        }
        let unfinished = to.with_extension("unfinished");
        if unfinished.is_dir() {
            fs::remove_dir_all(&unfinished)?;
        }
        copy_all(&from, &unfinished)
            .and_then(|()| Ok(fs::rename(&unfinished, &to)?))
            .with_context(|| format!("copying {} to {}", from.display(), to.display()))?;
    }
    Ok(())
}

fn copy_all(from: &Path, to: &Path) -> Result<()> {
    if !from.is_dir() {
        fs::copy(from, to)?;
        return Ok(());
    }
    fs::create_dir(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        copy_all(&entry.path(), &to.join(entry.file_name()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_moves_once_and_old_paths_still_reach_it() {
        let folder = tempfile::tempdir().unwrap();
        let (old, new) = (folder.path().join("old"), folder.path().join("new"));
        fs::create_dir(&old).unwrap();
        fs::write(old.join("settings.json"), "kept").unwrap();

        move_and_link(&old, &new).unwrap();
        move_and_link(&old, &new).unwrap();

        assert!(!new.is_symlink());
        for path in [&old, &new] {
            assert_eq!(
                fs::read_to_string(path.join("settings.json")).unwrap(),
                "kept"
            );
        }
    }

    #[test]
    fn data_already_under_the_new_name_is_left_alone() {
        let folder = tempfile::tempdir().unwrap();
        let (old, new) = (folder.path().join("old"), folder.path().join("new"));
        for path in [&old, &new] {
            fs::create_dir(path).unwrap();
        }
        fs::write(old.join("settings.json"), "old").unwrap();

        move_and_link(&old, &new).unwrap();

        assert!(!old.is_symlink());
        assert!(!new.join("settings.json").exists());
    }

    #[test]
    fn a_new_install_has_nothing_to_carry_over() {
        let folder = tempfile::tempdir().unwrap();
        move_and_link(&folder.path().join("old"), &folder.path().join("new")).unwrap();
        copy_browser_stores_in(folder.path()).unwrap();
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);
    }

    #[test]
    fn sign_ins_are_copied_once_and_the_originals_stay() {
        let library = tempfile::tempdir().unwrap();
        let path = |name: &str| library.path().join(name);
        fs::create_dir_all(path("WebKit/polar-chat/WebsiteData")).unwrap();
        fs::create_dir(path("HTTPStorages")).unwrap();
        fs::write(path("WebKit/polar-chat/WebsiteData/salt"), "salt").unwrap();
        fs::write(path("HTTPStorages/polar-chat.binarycookies"), "old").unwrap();

        copy_browser_stores_in(library.path()).unwrap();
        fs::write(path("HTTPStorages/polar-code.binarycookies"), "newer").unwrap();
        copy_browser_stores_in(library.path()).unwrap();

        let read = |name: &str| fs::read_to_string(path(name)).unwrap();
        assert_eq!(read("WebKit/polar-code/WebsiteData/salt"), "salt");
        assert_eq!(read("WebKit/polar-chat/WebsiteData/salt"), "salt");
        assert_eq!(read("HTTPStorages/polar-code.binarycookies"), "newer");
        assert_eq!(read("HTTPStorages/polar-chat.binarycookies"), "old");
    }
}
