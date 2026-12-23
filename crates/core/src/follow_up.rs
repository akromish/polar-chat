use serde::{Deserialize, Serialize};

use crate::chats::Origin;
use crate::event::Attachment;
use crate::message::{Message, Upload};
use crate::transcript::new_item_id;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FollowUp {
    #[default]
    Steer,
    Queue,
}

impl FollowUp {
    pub fn opposite(self) -> Self {
        match self {
            FollowUp::Steer => FollowUp::Queue,
            FollowUp::Queue => FollowUp::Steer,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Queued {
    pub id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
    #[serde(skip)]
    pub steering: bool,
    #[serde(skip)]
    uploads: Vec<Upload>,
}

impl Queued {
    pub fn new(message: Message, attachments: Vec<Attachment>) -> Self {
        Self {
            id: new_item_id(),
            text: message.text,
            attachments,
            origin: message.origin,
            steering: false,
            uploads: message.uploads,
        }
    }

    pub fn uploads_in_memory(&self) -> Option<&[Upload]> {
        (self.uploads.len() == self.attachments.len()).then_some(&self.uploads)
    }

    pub fn headline(&self) -> String {
        match (self.text.trim().is_empty(), self.attachments.first()) {
            (true, Some(attachment)) => attachment.name(),
            _ => self.text.trim().to_owned(),
        }
    }
}
