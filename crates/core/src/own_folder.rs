use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::worktree::short_name;

const FINDERS_FILE: &str = ".DS_Store";

pub fn make(parent: &Path, title: &str, named: &[PathBuf]) -> Result<PathBuf> {
    fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    let name = short_name(title);
    let folder = (1..)
        .map(|number| match number {
            1 => name.clone(),
            _ => format!("{name}-{number}"),
        })
        .map(|name| parent.join(name))
        .find(|folder| !named.contains(folder) && folder.symlink_metadata().is_err())
        .context("no name is free")?;
    fs::create_dir(&folder).with_context(|| format!("creating {}", folder.display()))?;
    Ok(folder)
}

pub fn give_up(folder: &Path) -> bool {
    let Ok(mut entries) = fs::read_dir(folder) else {
        return false;
    };
    let holds_nothing =
        entries.all(|entry| entry.is_ok_and(|entry| entry.file_name() == FINDERS_FILE));
    if holds_nothing {
        fs::remove_file(folder.join(FINDERS_FILE)).ok();
    }
    holds_nothing && fs::remove_dir(folder).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_is_named_after_the_chat_and_never_taken_twice() {
        let home = tempfile::tempdir().unwrap();
        let parent = home.path().join("polar-code");

        let first = make(&parent, "Fix the login bug", &[]).unwrap();
        assert_eq!(first, parent.join("fix-the-login-bug"));
        assert!(first.is_dir());

        let second = make(&parent, "Fix the login bug", &[]).unwrap();
        assert_eq!(second, parent.join("fix-the-login-bug-2"));

        fs::remove_dir(&second).unwrap();
        let named = [second.clone()];
        let third = make(&parent, "Fix the login bug", &named).unwrap();
        assert_eq!(
            third,
            parent.join("fix-the-login-bug-3"),
            "a chat still names the second, though it is gone"
        );
    }

    #[test]
    fn only_a_folder_that_holds_nothing_is_given_up() {
        let home = tempfile::tempdir().unwrap();
        let empty = make(home.path(), "Empty", &[]).unwrap();
        assert!(give_up(&empty));
        assert!(!empty.exists());

        let seen_by_finder = make(home.path(), "Seen", &[]).unwrap();
        fs::write(seen_by_finder.join(FINDERS_FILE), "").unwrap();
        assert!(give_up(&seen_by_finder));
        assert!(!seen_by_finder.exists());

        let used = make(home.path(), "Used", &[]).unwrap();
        fs::write(used.join(FINDERS_FILE), "").unwrap();
        fs::write(used.join("report.md"), "work").unwrap();
        assert!(!give_up(&used));
        assert!(used.join("report.md").is_file());
        assert!(used.join(FINDERS_FILE).is_file());

        assert!(!give_up(&home.path().join("missing")));
    }
}
