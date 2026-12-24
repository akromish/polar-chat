use std::borrow::Cow;

use gpui::{AssetSource, SharedString};

macro_rules! svgs {
    ($($path:literal),* $(,)?) => {
        &[$((
            concat!($path, ".svg"),
            include_bytes!(concat!("../../assets/", $path, ".svg")).as_slice(),
        )),*]
    };
}

const FILES: &[(&str, &[u8])] = svgs![
    "brand/mark",
    "brand/mark-lines",
    "brand/mark-tip",
    "icons/arrow-down",
    "icons/arrow-left",
    "icons/arrow-right",
    "icons/arrow-up",
    "icons/arrow-up-right",
    "icons/book",
    "icons/changes",
    "icons/chat",
    "icons/check",
    "icons/chevron-down",
    "icons/chevron-right",
    "icons/chevron-up",
    "icons/clock",
    "icons/close",
    "icons/code",
    "icons/copy",
    "icons/download",
    "icons/expand",
    "icons/eye",
    "icons/file",
    "icons/folder",
    "icons/gauge",
    "icons/globe",
    "icons/harness-claude",
    "icons/layers",
    "icons/microphone",
    "icons/more",
    "icons/outline",
    "icons/panel",
    "icons/paperclip",
    "icons/pencil",
    "icons/play",
    "icons/plus",
    "icons/question",
    "icons/reload",
    "icons/search",
    "icons/settings",
    "icons/shield",
    "icons/shrink",
    "icons/side-chat",
    "icons/sidebar",
    "icons/steps",
    "icons/stop",
    "icons/subagents",
    "icons/terminal",
    "icons/unlock",
];

pub struct Assets;

impl Assets {
    pub fn has(path: &str) -> bool {
        FILES.iter().any(|(name, _)| *name == path)
    }
}

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(FILES
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(FILES
            .iter()
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| (*name).into())
            .collect())
    }
}
