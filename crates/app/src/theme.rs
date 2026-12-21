use std::cell::Cell;

use gpui::{Rgba, WindowAppearance, rgb};
use polar_core::ThemeChoice;

pub const MONO_FONT: &str = "Menlo";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    Dark,
    Light,
}

impl Scheme {
    pub fn resolve(choice: ThemeChoice, system: WindowAppearance) -> Scheme {
        match choice {
            ThemeChoice::Light => Scheme::Light,
            ThemeChoice::Dark => Scheme::Dark,
            ThemeChoice::System => match system {
                WindowAppearance::Dark | WindowAppearance::VibrantDark => Scheme::Dark,
                WindowAppearance::Light | WindowAppearance::VibrantLight => Scheme::Light,
            },
        }
    }
}

thread_local! {
    static SCHEME: Cell<Scheme> = const { Cell::new(Scheme::Dark) };
}

pub fn set_scheme(scheme: Scheme) {
    SCHEME.with(|current| current.set(scheme));
}

pub fn scheme() -> Scheme {
    SCHEME.with(Cell::get)
}

struct Palette {
    background: u32,
    sidebar: u32,
    surface: u32,
    border: u32,
    text: u32,
    muted: u32,
    hover: u32,
    selected: u32,
    button: u32,
    button_hover: u32,
    user_bubble: u32,
    accent: u32,
    aurora: u32,
    success: u32,
    danger: u32,
    added: u32,
    removed: u32,
}

const DARK: Palette = Palette {
    background: 0x0f151d,
    sidebar: 0x0a1017,
    surface: 0x161f2b,
    border: 0x233041,
    text: 0xe4edf6,
    muted: 0x8496aa,
    hover: 0x131c27,
    selected: 0x1a2838,
    button: 0x1f2c3c,
    button_hover: 0x293a4f,
    user_bubble: 0x1b3450,
    accent: 0x7cc7f8,
    aurora: 0xa9b8ff,
    success: 0x6fcf97,
    danger: 0xf2777a,
    added: 0x12291f,
    removed: 0x2e1a1f,
};

const LIGHT: Palette = Palette {
    background: 0xf7fafd,
    sidebar: 0xedf3f8,
    surface: 0xffffff,
    border: 0xd3dfea,
    text: 0x15202b,
    muted: 0x5c6f82,
    hover: 0xe3ecf4,
    selected: 0xd6e5f2,
    button: 0xe3ecf4,
    button_hover: 0xd3e0ec,
    user_bubble: 0xd9ebf9,
    accent: 0x1675b8,
    aurora: 0x4a5bbf,
    success: 0x1d8348,
    danger: 0xc0392b,
    added: 0xe2f4e8,
    removed: 0xfbe5e5,
};

fn palette() -> &'static Palette {
    match scheme() {
        Scheme::Dark => &DARK,
        Scheme::Light => &LIGHT,
    }
}

pub fn background() -> Rgba {
    rgb(palette().background)
}

pub fn sidebar() -> Rgba {
    rgb(palette().sidebar)
}

pub fn surface() -> Rgba {
    rgb(palette().surface)
}

pub fn border() -> Rgba {
    rgb(palette().border)
}

pub fn text() -> Rgba {
    rgb(palette().text)
}

pub fn muted() -> Rgba {
    rgb(palette().muted)
}

pub fn hover() -> Rgba {
    rgb(palette().hover)
}

pub fn selected() -> Rgba {
    rgb(palette().selected)
}

pub fn button() -> Rgba {
    rgb(palette().button)
}

pub fn button_hover() -> Rgba {
    rgb(palette().button_hover)
}

pub fn user_bubble() -> Rgba {
    rgb(palette().user_bubble)
}

pub fn accent() -> Rgba {
    rgb(palette().accent)
}

pub fn aurora() -> Rgba {
    rgb(palette().aurora)
}

pub fn aurora_on_text() -> Rgba {
    rgb(match scheme() {
        Scheme::Dark => LIGHT.aurora,
        Scheme::Light => DARK.aurora,
    })
}

pub fn success() -> Rgba {
    rgb(palette().success)
}

pub fn added() -> Rgba {
    rgb(palette().added)
}

pub fn removed() -> Rgba {
    rgb(palette().removed)
}

pub fn danger() -> Rgba {
    rgb(palette().danger)
}

pub fn scrim() -> Rgba {
    Rgba {
        r: 0.,
        g: 0.,
        b: 0.,
        a: match scheme() {
            Scheme::Dark => 0.55,
            Scheme::Light => 0.25,
        },
    }
}
