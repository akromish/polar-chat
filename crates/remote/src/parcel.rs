use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use polar_core::{Message, ThreadId, Upload, paths};

use crate::link::Link;
use crate::wire::{Ask, KeptFile};

const MOST_BYTES: u64 = 30 * 1024 * 1024;
const MOST_FILES: usize = 2000;

pub async fn deliver(
    link: &Link,
    chat: &ThreadId,
    mut message: Message,
    already_there: &HashSet<PathBuf>,
) -> Result<Message> {
    for upload in &mut message.uploads {
        match upload {
            Upload::File { path } if !already_there.contains(path) => {
                let files = packed(path)?;
                let ask = Ask::Keep {
                    chat: chat.clone(),
                    files,
                };
                *path = link.ask(ask).get().await?;
            }
            Upload::Image(image) => image.original = None,
            Upload::File { .. } | Upload::Chat(_) => {}
        }
    }
    Ok(message)
}

fn packed(path: &Path) -> Result<Vec<KeptFile>> {
    let name = PathBuf::from(paths::file_name(path));
    let mut files = Vec::new();
    let mut room = MOST_BYTES;
    pack(path, &name, &mut files, &mut room)
        .with_context(|| format!("{} could not be sent", name.display()))?;
    if files.is_empty() {
        bail!("{} is empty, so there is nothing to send", name.display());
    }
    Ok(files)
}

fn pack(path: &Path, name: &Path, files: &mut Vec<KeptFile>, room: &mut u64) -> Result<()> {
    let details = fs::metadata(path)?;
    if details.is_dir() {
        let mut entries = fs::read_dir(path)?.collect::<Result<Vec<_>, _>>()?;
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            if !entry.file_type()?.is_symlink() {
                pack(&entry.path(), &name.join(entry.file_name()), files, room)?;
            }
        }
        return Ok(());
    }
    if !details.is_file() {
        bail!("it is neither a file nor a folder");
    }
    if details.len() > *room || files.len() == MOST_FILES {
        bail!(
            "an attachment for another machine can hold at most {} MB and {MOST_FILES} files",
            MOST_BYTES / 1024 / 1024
        );
    }
    let bytes = fs::read(path)?;
    *room = room.saturating_sub(bytes.len() as u64);
    files.push(KeptFile {
        path: name.to_owned(),
        bytes,
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_goes_whole_but_without_what_it_only_points_at() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("notes");
        fs::create_dir_all(folder.join("old")).unwrap();
        fs::write(folder.join("a.md"), "a").unwrap();
        fs::write(folder.join("old/b.md"), "b").unwrap();
        std::os::unix::fs::symlink("/etc", folder.join("etc")).unwrap();

        let files = packed(&folder).unwrap();
        let names: Vec<_> = files.iter().map(|file| file.path.as_path()).collect();
        assert_eq!(
            names,
            [Path::new("notes/a.md"), Path::new("notes/old/b.md")]
        );
        assert_eq!(files[1].bytes, b"b");
    }

    #[test]
    fn what_is_too_large_or_missing_is_refused_by_name() {
        let dir = tempfile::tempdir().unwrap();
        let large = dir.path().join("video.mov");
        fs::File::create(&large)
            .unwrap()
            .set_len(MOST_BYTES + 1)
            .unwrap();
        for refused in [large, dir.path().join("gone.txt")] {
            let name = paths::file_name(&refused);
            let problem = format!("{:#}", packed(&refused).unwrap_err());
            assert!(problem.contains(&name), "{problem}");
        }
    }
}
