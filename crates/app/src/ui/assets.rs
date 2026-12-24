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
    "icons/layers",
    "icons/harness-claude",
    "icons/microphone",
    "icons/more",
    "icons/outline",
    "icons/panel",
    "icons/paperclip",
    "icons/pencil",
    "icons/plus",
    "icons/reload",
    "icons/search",
    "icons/settings",
    "icons/shrink",
    "icons/sidebar",
    "icons/stop",
    "icons/subagents",
    "icons/terminal",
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
