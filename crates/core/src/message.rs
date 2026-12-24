use std::env;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, Error, Result};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize};

use crate::chats::{ChatRef, Origin};
use crate::event::Attachment;
use crate::image_marks::{MARKS_EXPLAINED, image_marks};
use crate::paths::file_name;

pub const MAX_IMAGE_BYTES: u64 = 30 * 1024 * 1024;

const IMAGE_HEAD_BYTES: u64 = 12;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uploads: Vec<Upload>,
    #[serde(skip)]
    pub history: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Upload {
    Image(ImageUpload),
    File { path: PathBuf },
    Chat(ChatRef),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(into = "EncodedImage")]
pub struct ImageUpload {
    pub name: String,
    pub media_type: &'static str,
    pub bytes: Arc<[u8]>,
    pub original: Option<PathBuf>,
}

#[derive(Serialize, Deserialize)]
struct EncodedImage {
    name: String,
    data: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    original: Option<PathBuf>,
}

pub fn encoded(bytes: &[u8]) -> String {
    BASE64.encode(bytes)
}

pub fn decoded(data: &str) -> Result<Vec<u8>> {
    Ok(BASE64.decode(data)?)
}

pub mod as_base64 {
    use serde::de::Error as _;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&super::encoded(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let data = String::deserialize(deserializer)?;
        super::decoded(&data).map_err(D::Error::custom)
    }
}

impl From<ImageUpload> for EncodedImage {
    fn from(image: ImageUpload) -> Self {
        Self {
            name: image.name,
            data: encoded(&image.bytes),
            original: image.original,
        }
    }
}

impl<'de> Deserialize<'de> for ImageUpload {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let encoded = EncodedImage::deserialize(deserializer)?;
        encoded.try_into().map_err(D::Error::custom)
    }
}

impl TryFrom<EncodedImage> for ImageUpload {
    type Error = Error;

    fn try_from(encoded: EncodedImage) -> Result<Self> {
        let bytes = decoded(&encoded.data)?;
        Ok(Self {
            name: encoded.name,
            media_type: image_media_type(&bytes).context("this is not an image")?,
            bytes: bytes.into(),
            original: encoded.original,
        })
    }
}

impl From<&str> for Message {
    fn from(text: &str) -> Self {
        Self {
            text: text.to_owned(),
            ..Self::default()
        }
    }
}

impl Message {
    pub fn is_blank(&self) -> bool {
        self.text.trim().is_empty() && self.uploads.is_empty()
    }

    pub fn images(&self) -> impl Iterator<Item = &ImageUpload> {
        self.uploads.iter().filter_map(|upload| match upload {
            Upload::Image(image) => Some(image),
            Upload::File { .. } | Upload::Chat(_) => None,
        })
    }

    pub fn image_marks_explained(&self) -> Option<&'static str> {
        let marks = image_marks(&self.text, self.images().count());
        (!marks.is_empty()).then_some(MARKS_EXPLAINED)
    }

    pub fn image_notes(&self) -> Vec<String> {
        let explained = self.image_marks_explained().map(str::to_owned);
        let originals = self.images().enumerate().filter_map(|(index, image)| {
            let path = image.original.as_ref()?;
            Some(format!(
                "Attached image {} is {}",
                index + 1,
                path.display()
            ))
        });
        explained.into_iter().chain(originals).collect()
    }

    pub fn files(&self) -> impl Iterator<Item = &Path> {
        self.uploads.iter().filter_map(|upload| match upload {
            Upload::Image(_) | Upload::Chat(_) => None,
            Upload::File { path } => Some(path.as_path()),
        })
    }

    pub fn chats(&self) -> impl Iterator<Item = &ChatRef> {
        self.uploads.iter().filter_map(|upload| match upload {
            Upload::Chat(chat) => Some(chat),
            Upload::Image(_) | Upload::File { .. } => None,
        })
    }

    pub fn headline(&self) -> String {
        match (self.text.trim().is_empty(), self.uploads.first()) {
            (true, Some(upload)) => upload.name(),
            _ => self.text.clone(),
        }
    }

    pub fn described(&self) -> String {
        if self.uploads.is_empty() {
            return self.text.clone();
        }
        let names: Vec<String> = self.uploads.iter().map(Upload::name).collect();
        format!("{}\n\nAttached: {}", self.text, names.join(", "))
            .trim()
            .to_owned()
    }
}

impl Upload {
    pub fn from_path(path: &Path) -> Result<Self> {
        let path = std::path::absolute(path)?;
        let details = fs::metadata(&path)?;
        if !details.is_file() {
            return Ok(Self::File { path });
        }
        let mut file = File::open(&path)?;
        let mut bytes = Vec::new();
        file.by_ref()
            .take(IMAGE_HEAD_BYTES)
            .read_to_end(&mut bytes)?;
        match image_media_type(&bytes) {
            Some(media_type) if details.len() <= MAX_IMAGE_BYTES => {
                file.read_to_end(&mut bytes)?;
                Ok(Self::Image(ImageUpload {
                    name: file_name(&path),
                    media_type,
                    bytes: bytes.into(),
                    original: lasting(&path, &env::temp_dir()),
                }))
            }
            _ => Ok(Self::File { path }),
        }
    }

    pub fn from_image(name: impl Into<String>, bytes: Vec<u8>) -> Option<Self> {
        Some(Self::Image(ImageUpload {
            name: name.into(),
            media_type: image_media_type(&bytes)?,
            bytes: bytes.into(),
            original: None,
        }))
    }

    pub fn from_attachment(
        attachment: &Attachment,
        image_path: impl FnOnce(&str) -> Option<PathBuf>,
    ) -> Result<Self> {
        match attachment {
            Attachment::File { path } => Ok(Self::File { path: path.clone() }),
            Attachment::Chat(chat) => Ok(Self::Chat(chat.clone())),
            Attachment::Image { name, file, .. } => {
                let path = image_path(file).context("its name is not a file name")?;
                Self::from_image(name, fs::read(path)?).context("it is not an image any more")
            }
        }
    }

    pub fn name(&self) -> String {
        match self {
            Self::Image(image) => image.name.clone(),
            Self::File { path } => file_name(path),
            Self::Chat(chat) => chat.title.clone(),
        }
    }

    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::Image(image) => image.original.as_deref(),
            Self::File { path } => Some(path),
            Self::Chat(_) => None,
        }
    }
}

impl Attachment {
    pub fn name(&self) -> String {
        match self {
            Self::Image { name, .. } => name.clone(),
            Self::File { path } => file_name(path),
            Self::Chat(chat) => chat.title.clone(),
        }
    }
}

fn lasting(path: &Path, temp_dir: &Path) -> Option<PathBuf> {
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_owned());
    (!real(path).starts_with(real(temp_dir))).then(|| path.to_owned())
}

pub(crate) fn image_media_type(head: &[u8]) -> Option<&'static str> {
    match head {
        [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Some("image/gif"),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => Some("image/webp"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n and the rest";

    fn write(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> PathBuf {
        let path = dir.path().join(name);
        fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn an_image_is_known_by_its_bytes_and_not_by_its_name() {
        let dir = tempfile::tempdir().unwrap();
        let Upload::Image(image) = Upload::from_path(&write(&dir, "photo.jpg", PNG)).unwrap()
        else {
            panic!("a PNG is an image whatever it is called");
        };
        assert_eq!(image.name, "photo.jpg");
        assert_eq!(image.media_type, "image/png");
        assert_eq!(&image.bytes[..], PNG);

        let named_like_one = write(&dir, "notes.png", b"just text");
        assert_eq!(
            Upload::from_path(&named_like_one).unwrap(),
            Upload::File {
                path: named_like_one
            }
        );
    }

    #[test]
    fn the_image_types_harnesses_take_are_recognized() {
        assert_eq!(image_media_type(PNG), Some("image/png"));
        assert_eq!(image_media_type(b"\xff\xd8\xff\xe0"), Some("image/jpeg"));
        assert_eq!(image_media_type(b"GIF89a"), Some("image/gif"));
        assert_eq!(image_media_type(b"GIF87a"), Some("image/gif"));
        assert_eq!(
            image_media_type(b"RIFF\0\0\0\0WEBPVP8 "),
            Some("image/webp")
        );
        assert_eq!(image_media_type(b"RIFF\0\0\0\0WAVEfmt "), None);
        assert_eq!(image_media_type(b"II*\0"), None, "TIFF is not one");
        assert_eq!(image_media_type(b""), None);
    }

    #[test]
    fn folders_and_oversized_images_are_attached_by_path() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            Upload::from_path(dir.path()).unwrap(),
            Upload::File {
                path: dir.path().to_owned()
            }
        );

        let huge = write(&dir, "huge.png", PNG);
        File::options()
            .write(true)
            .open(&huge)
            .unwrap()
            .set_len(MAX_IMAGE_BYTES + 1)
            .unwrap();
        assert_eq!(
            Upload::from_path(&huge).unwrap(),
            Upload::File { path: huge }
        );
        assert!(Upload::from_path(&dir.path().join("missing")).is_err());
    }

    #[test]
    fn only_a_path_outside_the_temporary_folder_is_worth_keeping() {
        let dir = tempfile::tempdir().unwrap();
        let temp = dir.path().join("temp");
        fs::create_dir(&temp).unwrap();
        let kept = write(&dir, "kept.png", PNG);
        let passing = temp.join("screenshot.png");
        fs::write(&passing, PNG).unwrap();

        assert_eq!(lasting(&kept, &temp), Some(kept.clone()));
        assert_eq!(lasting(&passing, &temp), None);
    }

    #[test]
    fn a_message_with_no_words_is_known_by_what_is_attached() {
        let file = |path: &str| Upload::File { path: path.into() };
        let mut message = Message::from("  ");
        assert!(message.is_blank());

        message.uploads = vec![file("/work/build.log"), file("/work/src")];
        assert!(!message.is_blank());
        assert_eq!(message.headline(), "build.log");
        assert_eq!(message.described(), "Attached: build.log, src");

        message.text = "Why does this fail?".into();
        assert_eq!(message.headline(), "Why does this fail?");
        assert_eq!(
            message.described(),
            "Why does this fail?\n\nAttached: build.log, src"
        );
        assert_eq!(Message::from("hi").described(), "hi");
    }

    #[test]
    fn a_mark_in_the_text_is_explained_to_the_model() {
        let mut message = Message::from("Make [Image 1] look like this");
        assert!(message.image_notes().is_empty(), "nothing is attached");

        message.uploads = vec![Upload::from_image("Pasted image", PNG.to_vec()).unwrap()];
        assert_eq!(message.image_notes(), [MARKS_EXPLAINED]);
        message.text = "Make it look like this".into();
        assert!(message.image_notes().is_empty());
    }

    #[test]
    fn a_message_survives_being_written_out_and_read_back() {
        let mut message = Message::from("Look at this");
        message.uploads = vec![
            Upload::from_image("shot.png", PNG.to_vec()).unwrap(),
            Upload::File {
                path: "/work/build.log".into(),
            },
        ];
        let written = serde_json::to_string(&message).unwrap();
        assert_eq!(serde_json::from_str::<Message>(&written).unwrap(), message);

        let forged = written.replace(&BASE64.encode(PNG), &BASE64.encode("not an image"));
        assert!(serde_json::from_str::<Message>(&forged).is_err());
    }

    #[test]
    fn a_pasted_image_must_be_one_a_harness_takes() {
        assert!(Upload::from_image("Pasted image", PNG.to_vec()).is_some());
        assert!(Upload::from_image("Pasted image", b"II*\0".to_vec()).is_none());
    }
}
