//! The app's colors and fonts. One dark palette for now.

use gpui::{Rgba, rgb};

pub const MONO_FONT: &str = "Menlo";

pub fn background() -> Rgba {
    rgb(0x15171c)
}

pub fn sidebar() -> Rgba {
    rgb(0x101216)
}

pub fn surface() -> Rgba {
    rgb(0x1c1f26)
}

pub fn border() -> Rgba {
    rgb(0x2a2e37)
}

pub fn text() -> Rgba {
    rgb(0xe6e8ec)
}

pub fn muted() -> Rgba {
    rgb(0x8b93a1)
}

pub fn hover() -> Rgba {
    rgb(0x191d25)
}

pub fn selected() -> Rgba {
    rgb(0x1f2530)
}

pub fn button() -> Rgba {
    rgb(0x262b35)
}

pub fn button_hover() -> Rgba {
    rgb(0x303644)
}

pub fn user_bubble() -> Rgba {
    rgb(0x243244)
}

pub fn accent() -> Rgba {
    rgb(0x5aa2f7)
}

pub fn success() -> Rgba {
    rgb(0x6cc48a)
}

/// Behind an added line of a diff.
pub fn added() -> Rgba {
    rgb(0x15271d)
}

/// Behind a removed line of a diff.
pub fn removed() -> Rgba {
    rgb(0x2c1a1d)
}

pub fn danger() -> Rgba {
    rgb(0xf26d6d)
}
