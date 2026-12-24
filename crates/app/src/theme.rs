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

struct GlassInks {
    muted: u32,
    accent: u32,
    success: u32,
    danger: u32,
}

struct Scene {
    glow: u32,
    range: u32,
    water: u32,
    ice: u32,
    shade: u32,
}

const GLASS_TINT: f32 = 0.55;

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
    bubble_selection: u32,
    accent: u32,
    aurora: u32,
    link: u32,
    success: u32,
    danger: u32,
    added: u32,
    removed: u32,
    ansi: [u32; 16],
    on_glass: GlassInks,
    scene: Scene,
}

const DARK: Palette = Palette {
    background: 0x161617,
    sidebar: 0x0f0f10,
    surface: 0x1e1e20,
    border: 0x333336,
    text: 0xeeeef0,
    muted: 0x9c9ca1,
    hover: 0x1b1b1d,
    selected: 0x28282b,
    selection: 0x3f3524,
    button: 0x2a2a2d,
    button_hover: 0x353539,
    user_bubble: 0x2e2e32,
    bubble_selection: 0x6e5526,
    accent: 0xf2b84b,
    aurora: 0xb4b8f0,
    link: 0x6cb2ff,
    success: 0x8ccb86,
    danger: 0xf47f75,
    added: 0x1c2a1a,
    removed: 0x331d1a,
    ansi: [
        0x2a2a2d, 0xf58a80, 0x8fcf8a, 0xe5c07b, 0x8fb4f5, 0xd0a6f0, 0x7fd0cc, 0xcbcbd0, 0xa4a4aa,
        0xff9f96, 0xacdfa6, 0xf2d699, 0xb0caff, 0xe0c5fa, 0xa6e3df, 0xeeeef0,
    ],
    on_glass: GlassInks {
        muted: 0xb6b6bc,
        accent: 0xf2b84b,
        success: 0x8ccb86,
        danger: 0xf89a91,
    },
    scene: Scene {
        glow: 0x2f2f31,
        range: 0x1b1b1c,
        water: 0x111112,
        ice: 0x2a2a2c,
        shade: 0x222224,
    },
};

const LIGHT: Palette = Palette {
    background: 0xfcfcfd,
    sidebar: 0xf5f5f6,
    surface: 0xffffff,
    border: 0xe0e0e3,
    text: 0x1c1c1f,
    muted: 0x626267,
    hover: 0xededef,
    selected: 0xe3e3e6,
    selection: 0xf0dfb8,
    button: 0xededef,
    button_hover: 0xdedee1,
    user_bubble: 0xf0f0f2,
    bubble_selection: 0xe2c27c,
    accent: 0x865400,
    aurora: 0x5556b0,
    link: 0x0a5fce,
    success: 0x2b6e2f,
    danger: 0xb83227,
    added: 0xe6f2df,
    removed: 0xfae4df,
    ansi: [
        0x1c1c1f, 0xae3326, 0x2f6b2c, 0x7a5200, 0x2a5bb0, 0x863f9e, 0x0b6668, 0xd2d2d6, 0x55555a,
        0xa12f23, 0x2a5f27, 0x704b00, 0x24509c, 0x743688, 0x0a5a5c, 0xededef,
    ],
    on_glass: GlassInks {
        muted: 0x47474c,
        accent: 0x6b4300,
        success: 0x205524,
        danger: 0x8f241b,
    },
    scene: Scene {
        glow: 0xf5ecdb,
        range: 0xf3f3f4,
        water: 0xf7f7f8,
        ice: 0xe9e9eb,
        shade: 0xe0e0e3,
    },
};

fn palette() -> &'static Palette {
    match scheme() {
        Scheme::Dark => &DARK,
        Scheme::Light => &LIGHT,
    }
}

pub const PROSE_SIZE: f32 = 15.;

pub const PROSE_LINE_HEIGHT: f32 = 21.;

pub const TEXT_SIZE: f32 = 14.;

pub const LABEL_SIZE: f32 = 13.;

pub const SMALL_SIZE: f32 = 12.;

pub const ICON_SIZE: f32 = 20.;

pub const COMPACT_ICON_SIZE: f32 = 16.;

pub const SMALL_ICON_SIZE: f32 = 14.;

pub const GREETING_SIZE: f32 = 28.;

pub const SMALL_RADIUS: f32 = 5.;

pub const CONTROL_RADIUS: f32 = 8.;

pub const CARD_RADIUS: f32 = 10.;

pub const PANEL_RADIUS: f32 = 14.;

pub fn background() -> Rgba {
    rgb(palette().background)
}

pub fn sidebar() -> Rgba {
    rgb(palette().sidebar)
}

const IMAGE_SCRIM: f32 = 0.8;
const ON_IMAGE_SCRIM: u32 = 0xffffff;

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

pub fn bubble_selection() -> Rgba {
    rgb(palette().bubble_selection)
}

pub fn accent() -> Rgba {
    rgb(palette().accent)
}

pub fn aurora() -> Rgba {
    rgb(palette().aurora)
}

pub fn link() -> Rgba {
    rgb(palette().link)
}

pub fn aurora_on_text() -> Rgba {
    rgb(match scheme() {
        Scheme::Dark => LIGHT.aurora,
        Scheme::Light => DARK.aurora,
    })
}

pub fn muted_on_text() -> Rgba {
    rgb(match scheme() {
        Scheme::Dark => LIGHT.muted,
        Scheme::Light => DARK.muted,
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

pub fn scene_glow() -> Rgba {
    rgb(palette().scene.glow)
}

pub fn scene_range() -> Rgba {
    rgb(palette().scene.range)
}

pub fn scene_water() -> Rgba {
    rgb(palette().scene.water)
}

pub fn scene_ice() -> Rgba {
    rgb(palette().scene.ice)
}

pub fn scene_shade() -> Rgba {
    rgb(palette().scene.shade)
}

pub const TAJWEED: [Rule; 8] = [
    rule("Lengthened 2 counts", 0xffc1e0, 0xce9e00),
    rule("Lengthened 2, 4 or 6 counts", 0xff8e3b, 0xff7b00),
    rule("Lengthened 4 or 5 counts", 0xff5e8e, 0xf40000),
    rule("Lengthened 6 counts", 0xe30000, 0xb50000),
    rule("Nasal sound (ghunnah)", 0x26b55d, 0x09b000),
    rule("Echoing sound (qalqalah)", 0x00deff, 0x2fadff),
    rule("Heavy sound (tafkhim)", 0x3c84d5, 0x3f48e6),
    rule("Not pronounced", 0x999999, 0xa5a5a5),
];

pub struct Rule {
    pub name: &'static str,
    dark: u32,
    light: u32,
}

const fn rule(name: &'static str, dark: u32, light: u32) -> Rule {
    Rule { name, dark, light }
}

impl Rule {
    pub fn color(&self) -> Rgba {
        rgb(match scheme() {
            Scheme::Dark => self.dark,
            Scheme::Light => self.light,
        })
    }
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

pub fn image_scrim() -> Rgba {
    Rgba {
        a: IMAGE_SCRIM,
        ..rgb(0x000000)
    }
}

pub fn on_image_scrim() -> Rgba {
    rgb(ON_IMAGE_SCRIM)
}

pub fn on_image_scrim_hover() -> Rgba {
    Rgba {
        a: 0.15,
        ..on_image_scrim()
    }
}

pub fn image_highlight() -> Rgba {
    Rgba { a: 0.08, ..text() }
}

thread_local! {
    static SIDEBAR_ON_GLASS: Cell<bool> = const { Cell::new(false) };
}

pub fn set_sidebar_on_glass(on_glass: bool) {
    SIDEBAR_ON_GLASS.with(|current| current.set(on_glass));
}

pub fn sidebar_on_glass() -> bool {
    SIDEBAR_ON_GLASS.with(Cell::get)
}

pub fn glass_tint() -> Rgba {
    Rgba {
        a: GLASS_TINT,
        ..sidebar()
    }
}

pub fn sidebar_muted() -> Rgba {
    match sidebar_on_glass() {
        true => rgb(palette().on_glass.muted),
        false => muted(),
    }
}

pub fn sidebar_accent() -> Rgba {
    match sidebar_on_glass() {
        true => rgb(palette().on_glass.accent),
        false => accent(),
    }
}

pub fn sidebar_success() -> Rgba {
    match sidebar_on_glass() {
        true => rgb(palette().on_glass.success),
        false => success(),
    }
}

pub fn sidebar_danger() -> Rgba {
    match sidebar_on_glass() {
        true => rgb(palette().on_glass.danger),
        false => danger(),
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
            let pairings: [(&str, u32, &[u32]); 7] = [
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
                        palette.bubble_selection,
                    ],
                ),
                ("muted", palette.muted, &resting),
                ("accent", palette.accent, &resting),
                ("aurora", palette.aurora, &[surface, button]),
                (
                    "link",
                    palette.link,
                    &[background, surface, hover, button, palette.selection],
                ),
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
    fn the_focus_border_stands_out_from_everything_it_is_drawn_on() {
        for (name, palette) in [("dark", &DARK), ("light", &LIGHT)] {
            let grounds = [
                palette.background,
                palette.sidebar,
                palette.surface,
                palette.hover,
                palette.selected,
                palette.button,
                palette.button_hover,
                palette.user_bubble,
                palette.added,
                palette.removed,
            ];
            for ground in grounds {
                let ratio = contrast(palette.accent, ground);
                assert!(
                    ratio >= 3.,
                    "{name} focus border on #{ground:06x} is {ratio:.2}:1"
                );
            }
        }
    }

    #[test]
    fn what_stands_on_the_image_scrim_meets_the_contrast_floor_over_any_page() {
        let lightest = (255. * (1. - IMAGE_SCRIM)).round() as u32;
        let ground = lightest << 16 | lightest << 8 | lightest;
        assert!(contrast(ON_IMAGE_SCRIM, ground) >= 4.5);
    }

    #[test]
    fn tooltip_text_meets_the_contrast_floor() {
        for (name, palette, opposite) in [("dark", &DARK, &LIGHT), ("light", &LIGHT, &DARK)] {
            for ink in [palette.background, opposite.muted] {
                let ratio = contrast(ink, palette.text);
                assert!(ratio >= 4.5, "{name} #{ink:06x} is {ratio:.2}:1");
            }
        }
    }

    #[test]
    fn home_screen_text_meets_the_contrast_floor_over_the_scene() {
        for (name, palette) in [("dark", &DARK), ("light", &LIGHT)] {
            let Scene {
                glow,
                range,
                water,
                ice,
                shade,
            } = palette.scene;
            for ground in [glow, range, water, ice, shade] {
                for ink in [palette.text, palette.muted, palette.accent, palette.danger] {
                    let ratio = contrast(ink, ground);
                    assert!(
                        ratio >= 4.5,
                        "{name} #{ink:06x} on #{ground:06x} is {ratio:.2}:1"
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

    fn tinted(tint: u32, glass: u32) -> u32 {
        [16, 8, 0].into_iter().fold(0, |color, shift| {
            let channel = |of: u32| ((of >> shift) & 0xff) as f32;
            let mixed = channel(tint) * GLASS_TINT + channel(glass) * (1. - GLASS_TINT);
            color | (mixed.round() as u32) << shift
        })
    }

    #[test]
    fn sidebar_text_meets_the_contrast_floor_on_glass_over_any_desktop() {
        const DARK_GLASS_OVER_WHITE_AND_YELLOW: [u32; 2] = [0x727272, 0x7c7c18];
        const LIGHT_GLASS_OVER_BLACK_AND_BLUE: [u32; 2] = [0x858585, 0x7c7cff];
        for (name, palette, glasses) in [
            ("dark", &DARK, DARK_GLASS_OVER_WHITE_AND_YELLOW),
            ("light", &LIGHT, LIGHT_GLASS_OVER_BLACK_AND_BLUE),
        ] {
            let GlassInks {
                muted,
                accent,
                success,
                danger,
            } = palette.on_glass;
            let grounds = glasses
                .map(|glass| tinted(palette.sidebar, glass))
                .into_iter()
                .chain([palette.sidebar, palette.hover, palette.selected]);
            for ground in grounds {
                for ink in [palette.text, muted, accent, success, danger] {
                    let ratio = contrast(ink, ground);
                    assert!(
                        ratio >= 4.5,
                        "{name} #{ink:06x} on #{ground:06x} is {ratio:.2}:1"
                    );
                }
            }
        }
    }
}
