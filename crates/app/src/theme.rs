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
    selection: u32,
    button: u32,
    button_hover: u32,
    user_bubble: u32,
    accent: u32,
    aurora: u32,
    success: u32,
    danger: u32,
    added: u32,
    removed: u32,
    ansi: [u32; 16],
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
    selection: 0x1f3a57,
    button: 0x1f2c3c,
    button_hover: 0x293a4f,
    user_bubble: 0x1b3450,
    accent: 0x7cc7f8,
    aurora: 0xa9b8ff,
    success: 0x6fcf97,
    danger: 0xf2777a,
    added: 0x12291f,
    removed: 0x2e1a1f,
    ansi: [
        0x1f2c3c, 0xf58a87, 0x6fcf97, 0xe5c07b, 0x82aaff, 0xc3a6ff, 0x7cd5e6, 0xc5d1dd, 0x96a7ba,
        0xff9c9e, 0x93e0b2, 0xf2d699, 0xa8c4ff, 0xd8c5ff, 0xa4e6f0, 0xe4edf6,
    ],
};

const LIGHT: Palette = Palette {
    background: 0xf7fafd,
    sidebar: 0xedf3f8,
    surface: 0xffffff,
    border: 0xd3dfea,
    text: 0x15202b,
    muted: 0x556779,
    hover: 0xe3ecf4,
    selected: 0xd6e5f2,
    selection: 0xcfe2f5,
    button: 0xe3ecf4,
    button_hover: 0xd3e0ec,
    user_bubble: 0xd9ebf9,
    accent: 0x10659f,
    aurora: 0x4a5bbf,
    success: 0x197840,
    danger: 0xc0392b,
    added: 0xe2f4e8,
    removed: 0xfbe5e5,
    ansi: [
        0x15202b, 0xae3326, 0x176e3c, 0x7f5600, 0x1f5fbf, 0x8a3fb8, 0x0a6873, 0xc9d5e1, 0x4d5e70,
        0xa12f23, 0x14633a, 0x744e00, 0x184f9f, 0x73339a, 0x095c66, 0xe3ecf4,
    ],
};

fn palette() -> &'static Palette {
    match scheme() {
        Scheme::Dark => &DARK,
        Scheme::Light => &LIGHT,
    }
}

pub const TEXT_SIZE: f32 = 14.;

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

pub fn selection() -> Rgba {
    rgb(palette().selection)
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

pub fn ansi() -> [Rgba; 16] {
    palette().ansi.map(rgb)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(color: u32) -> f32 {
        let channel = |shift: u32| {
            let value = ((color >> shift) & 0xff) as f32 / 255.;
            match value <= 0.03928 {
                true => value / 12.92,
                false => ((value + 0.055) / 1.055).powf(2.4),
            }
        };
        0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
    }

    fn contrast(ink: u32, ground: u32) -> f32 {
        let (ink, ground) = (luminance(ink), luminance(ground));
        (ink.max(ground) + 0.05) / (ink.min(ground) + 0.05)
    }

    #[test]
    fn text_meets_the_contrast_floor_on_everything_it_is_drawn_on() {
        for (name, palette) in [("dark", &DARK), ("light", &LIGHT)] {
            let Palette {
                background,
                sidebar,
                surface,
                hover,
                selected,
                button,
                button_hover,
                user_bubble,
                added,
                removed,
                ..
            } = *palette;
            let resting = [background, sidebar, surface, hover, selected, button];
            let pairings: [(&str, u32, &[u32]); 6] = [
                (
                    "text",
                    palette.text,
                    &[
                        background,
                        sidebar,
                        surface,
                        hover,
                        selected,
                        button,
                        button_hover,
                        user_bubble,
                        added,
                        removed,
                        palette.selection,
                    ],
                ),
                ("muted", palette.muted, &resting),
                ("accent", palette.accent, &resting),
                ("aurora", palette.aurora, &[surface, button]),
                (
                    "success",
                    palette.success,
                    &[surface, added, sidebar, hover],
                ),
                (
                    "danger",
                    palette.danger,
                    &[background, surface, button, removed, sidebar, hover],
                ),
            ];
            for (role, ink, grounds) in pairings {
                for ground in grounds {
                    let ratio = contrast(ink, *ground);
                    assert!(
                        ratio >= 4.5,
                        "{name} {role} on #{ground:06x} is {ratio:.2}:1"
                    );
                }
            }
        }
    }

    #[test]
    fn terminal_colors_are_readable_on_the_terminal_and_its_selection() {
        let grounds_not_inks: [(&str, &Palette, &[usize]); 2] =
            [("dark", &DARK, &[0]), ("light", &LIGHT, &[7, 15])];
        for (name, palette, backdrops) in grounds_not_inks {
            for (index, ink) in palette.ansi.iter().enumerate() {
                if backdrops.contains(&index) {
                    continue;
                }
                for ground in [palette.background, palette.selection] {
                    let ratio = contrast(*ink, ground);
                    assert!(
                        ratio >= 4.5,
                        "{name} terminal color {index} on #{ground:06x} is {ratio:.2}:1"
                    );
                }
            }
        }
    }
}
