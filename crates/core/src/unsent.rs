use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::draft::Choices;
use crate::event::Attachment;
use crate::message::{Message, Upload};
use crate::store::{ThreadStore, write_atomically};
use crate::thread::{ThreadId, now_millis};

const UNSENT_VERSION: u32 = 1;

const FOLDER: &str = "drafts";

const FILE: &str = "draft.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Kept {
    #[serde(flatten)]
    attachment: Attachment,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    original: Option<PathBuf>,
}

impl Kept {
    fn image(&self) -> Option<&str> {
        match &self.attachment {
            Attachment::Image { file, .. } => Some(file),
            Attachment::File { .. } | Attachment::Chat(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Unsent {
    version: u32,
    pub id: ThreadId,
    pub created_at: u64,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    attached: Vec<Kept>,
    pub choices: Choices,
    #[serde(skip)]
    uploads: Vec<Upload>,
}

impl Unsent {
    pub fn title(&self) -> String {
        let first_line = self.text.lines().find(|line| !line.trim().is_empty());
        match (first_line, self.attached.as_slice()) {
            (Some(line), _) => line.trim().to_owned(),
            (None, [only]) => only.attachment.name(),
            (None, several) => format!("{} attachments", several.len()),
        }
    }

    pub fn attachments(&self) -> usize {
        self.attached.len()
    }
}

#[derive(Debug)]
pub struct Reopened {
    pub message: Message,
    pub choices: Choices,
    pub problem: Option<String>,
}

#[derive(Debug)]
pub struct Drafts {
    files: ThreadStore,
    newest_first: Vec<Unsent>,
}

impl Drafts {
    pub fn open(data_dir: &Path) -> Result<Self> {
        let folder = data_dir.join(FOLDER);
        let files = ThreadStore::in_folder(folder.clone())?;
        let mut newest_first = Vec::new();
        for entry in fs::read_dir(&folder)
            .with_context(|| format!("reading {}", folder.display()))?
            .flatten()
        {
            if let Ok(bytes) = fs::read(entry.path().join(FILE))
                && let Ok(unsent) = serde_json::from_slice::<Unsent>(&bytes)
                && unsent.version <= UNSENT_VERSION
                && entry.file_name() == unsent.id.as_str()
            {
                newest_first.push(unsent);
            }
        }
        newest_first.sort_by_key(|unsent| std::cmp::Reverse(unsent.created_at));
        Ok(Self {
            files,
            newest_first,
        })
    }

    pub fn iter(&self) -> impl Iterator<Item = &Unsent> {
        self.newest_first.iter()
    }

    pub fn get(&self, id: &ThreadId) -> Option<&Unsent> {
        self.iter().find(|unsent| unsent.id == *id)
    }

    pub fn keep(&mut self, id: &ThreadId, message: &Message, choices: Choices) -> Result<bool> {
        if message.is_blank() {
            return self.discard(id);
        }
        let earlier = self.get(id);
        if earlier.is_some_and(|earlier| {
            earlier.text == message.text
                && earlier.uploads == message.uploads
                && earlier.uploads.len() == earlier.attached.len()
                && earlier.choices == choices
        }) {
            return Ok(false);
        }
        let mut added = Vec::new();
        let kept = self.keep_uploads(id, earlier, &message.uploads, &mut added);
        let saved = kept.and_then(|attached| {
            let unsent = Unsent {
                version: UNSENT_VERSION,
                id: id.clone(),
                created_at: earlier.map_or_else(now_millis, |earlier| earlier.created_at),
                text: message.text.clone(),
                attached,
                choices,
                uploads: message.uploads.clone(),
            };
            write_atomically(&self.file_of(id), &serde_json::to_vec_pretty(&unsent)?)?;
            Ok(unsent)
        });
        let unsent = match saved {
            Ok(unsent) => unsent,
            Err(error) => {
                self.files
                    .discard_images(id, added.iter().map(String::as_str));
                return Err(error);
            }
        };
        match self.newest_first.iter_mut().find(|other| other.id == *id) {
            Some(earlier) => {
                let earlier = std::mem::replace(earlier, unsent.clone());
                let is_unused = |file: &&str| {
                    !unsent
                        .attached
                        .iter()
                        .any(|kept| kept.image() == Some(*file))
                };
                let unused = earlier.attached.iter().filter_map(Kept::image);
                self.files.discard_images(id, unused.filter(is_unused));
            }
            None => self.newest_first.insert(0, unsent),
        }
        Ok(true)
    }

    fn keep_uploads(
        &self,
        id: &ThreadId,
        earlier: Option<&Unsent>,
        uploads: &[Upload],
        added: &mut Vec<String>,
    ) -> Result<Vec<Kept>> {
        let known = |upload: &Upload| {
            let earlier = earlier?;
            let index = earlier.uploads.iter().position(|other| other == upload)?;
            earlier.attached.get(index).cloned()
        };
        uploads
            .iter()
            .map(|upload| {
                if let Some(kept) = known(upload) {
                    return Ok(kept);
                }
                let (attachment, original) = match upload {
                    Upload::Image(image) => {
                        let file = self.files.save_image(id, image.media_type, &image.bytes)?;
                        added.push(file.clone());
                        let attachment = Attachment::Image {
                            name: image.name.clone(),
                            media_type: image.media_type.to_owned(),
                            file,
                        };
                        (attachment, image.original.clone())
                    }
                    Upload::File { path } => (Attachment::File { path: path.clone() }, None),
                    Upload::Chat(chat) => (Attachment::Chat(chat.clone()), None),
                };
                Ok(Kept {
                    attachment,
                    original,
                })
            })
            .collect()
    }

    pub fn reopen(&mut self, id: &ThreadId) -> Option<Reopened> {
        let files = &self.files;
        let unsent = self
            .newest_first
            .iter_mut()
            .find(|unsent| unsent.id == *id)?;
        let mut lost = Vec::new();
        if unsent.uploads.len() != unsent.attached.len() {
            unsent.uploads.clear();
            unsent.attached.retain(|kept| {
                let read =
                    Upload::from_attachment(&kept.attachment, |file| files.image_path(id, file));
                match read {
                    Ok(mut upload) => {
                        if let Upload::Image(image) = &mut upload {
                            image.original = kept.original.clone();
                        }
                        unsent.uploads.push(upload);
                        true
                    }
                    Err(_) => {
                        lost.push(kept.attachment.name());
                        false
                    }
                }
            });
        }
        Some(Reopened {
            message: Message {
                text: unsent.text.clone(),
                uploads: unsent.uploads.clone(),
                ..Message::default()
            },
            choices: unsent.choices.clone(),
            problem: (!lost.is_empty())
                .then(|| format!("Could not read {} again.", lost.join(", "))),
        })
    }

    pub fn discard(&mut self, id: &ThreadId) -> Result<bool> {
        if self.get(id).is_none() {
            return Ok(false);
        }
        self.files.delete(id)?;
        self.newest_first.retain(|unsent| unsent.id != *id);
        Ok(true)
    }

    fn file_of(&self, id: &ThreadId) -> PathBuf {
        self.files.thread_dir(id).join(FILE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::PermissionMode;
    use crate::harness::HarnessId;
    use crate::model::ModelPick;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n and the rest";

    fn choices() -> Choices {
        Choices {
            harness: Some(HarnessId::new("claude")),
            pick: ModelPick::new(Some("opus".into()), None, ["fast".to_owned()]),
            permission_mode: PermissionMode::Plan,
            folder: Some("/work/polar-code".into()),
            repo: None,
            new_worktree: true,
            machine: Some("tower".into()),
            brings: Some("radio".into()),
            any_machine: true,
        }
    }

    fn picture(name: &str) -> Upload {
        let mut upload = Upload::from_image(name, PNG.to_vec()).unwrap();
        if let Upload::Image(image) = &mut upload {
            image.original = Some(format!("/work/{name}").into());
        }
        upload
    }

    fn images(data: &Path, id: &ThreadId) -> usize {
        let folder = data.join("drafts").join(id.as_str()).join("images");
        fs::read_dir(folder).map_or(0, |files| files.count())
    }

    #[test]
    fn a_draft_comes_back_whole_after_a_restart() {
        let data = tempfile::tempdir().unwrap();
        let mut drafts = Drafts::open(data.path()).unwrap();
        let id = ThreadId::generate();
        let message = Message {
            text: "\n  Fix the log\nand the tests".into(),
            uploads: vec![
                picture("a.png"),
                Upload::File {
                    path: "/work/build.log".into(),
                },
            ],
            ..Message::default()
        };
        assert!(drafts.keep(&id, &message, choices()).unwrap());
        assert!(!drafts.keep(&id, &message, choices()).unwrap(), "no change");

        let mut drafts = Drafts::open(data.path()).unwrap();
        let titles: Vec<String> = drafts.iter().map(Unsent::title).collect();
        assert_eq!(titles, ["Fix the log"]);
        let reopened = drafts.reopen(&id).unwrap();
        assert_eq!(reopened.message, message);
        assert_eq!(reopened.choices, choices());
        assert_eq!(reopened.problem, None);
        assert!(!drafts.keep(&id, &message, choices()).unwrap());
    }

    #[test]
    fn a_draft_is_written_over_and_drops_the_images_it_lost() {
        let data = tempfile::tempdir().unwrap();
        let mut drafts = Drafts::open(data.path()).unwrap();
        let id = ThreadId::generate();
        let mut message = Message::from("Compare these");
        message.uploads = vec![picture("a.png"), picture("b.png")];
        drafts.keep(&id, &message, choices()).unwrap();
        let created_at = drafts.get(&id).unwrap().created_at;
        assert_eq!(images(data.path(), &id), 2);

        message.uploads.remove(0);
        message.text = " ".into();
        drafts.keep(&id, &message, choices()).unwrap();
        assert_eq!(images(data.path(), &id), 1);
        let unsent = drafts.get(&id).unwrap();
        assert_eq!((unsent.created_at, unsent.attachments()), (created_at, 1));
        assert_eq!(unsent.title(), "b.png");
        assert_eq!(drafts.reopen(&id).unwrap().message, message);
    }

    #[test]
    fn nothing_is_left_of_a_draft_that_is_emptied_or_discarded() {
        let data = tempfile::tempdir().unwrap();
        let mut drafts = Drafts::open(data.path()).unwrap();
        let [emptied, discarded, blank] = [(); 3].map(|()| ThreadId::generate());
        for id in [&emptied, &discarded] {
            let mut message = Message::from("Something");
            message.uploads = vec![picture("a.png")];
            drafts.keep(id, &message, choices()).unwrap();
        }
        assert!(!drafts.keep(&blank, &" \n".into(), choices()).unwrap());
        assert!(drafts.keep(&emptied, &"".into(), choices()).unwrap());
        assert!(drafts.discard(&discarded).unwrap());
        assert!(!drafts.discard(&discarded).unwrap());
        assert_eq!(drafts.iter().count(), 0);
        assert_eq!(fs::read_dir(data.path().join("drafts")).unwrap().count(), 0);
    }

    #[test]
    fn an_image_that_is_gone_is_told_and_the_rest_comes_back() {
        let data = tempfile::tempdir().unwrap();
        let mut drafts = Drafts::open(data.path()).unwrap();
        let id = ThreadId::generate();
        let mut message = Message::from("Look");
        message.uploads = vec![picture("a.png")];
        drafts.keep(&id, &message, choices()).unwrap();
        fs::remove_dir_all(data.path().join("drafts").join(id.as_str()).join("images")).unwrap();

        let mut drafts = Drafts::open(data.path()).unwrap();
        let reopened = drafts.reopen(&id).unwrap();
        assert_eq!(reopened.message, Message::from("Look"));
        let problem = reopened.problem.unwrap();
        assert!(problem.contains("a.png"), "{problem}");
    }
}
