use polar_ghostty_sys::*;

#[derive(Debug, Clone, Copy, Default)]
pub struct Key<'a> {
    pub name: &'a str,
    pub text: Option<&'a str>,
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
    pub command: bool,
}

pub(crate) struct Mapped {
    pub key: GhosttyKey,
    pub shifted: bool,
    pub unshifted: Option<char>,
}

const SHIFTED: &[(char, char)] = &[
    ('~', '`'),
    ('!', '1'),
    ('@', '2'),
    ('#', '3'),
    ('$', '4'),
    ('%', '5'),
    ('^', '6'),
    ('&', '7'),
    ('*', '8'),
    ('(', '9'),
    (')', '0'),
    ('_', '-'),
    ('+', '='),
    ('{', '['),
    ('}', ']'),
    ('|', '\\'),
    (':', ';'),
    ('"', '\''),
    ('<', ','),
    ('>', '.'),
    ('?', '/'),
];

fn named(name: &str) -> Option<GhosttyKey> {
    Some(match name {
        "enter" => GHOSTTY_KEY_ENTER,
        "tab" => GHOSTTY_KEY_TAB,
        "escape" => GHOSTTY_KEY_ESCAPE,
        "backspace" => GHOSTTY_KEY_BACKSPACE,
        "delete" => GHOSTTY_KEY_DELETE,
        "insert" => GHOSTTY_KEY_INSERT,
        "home" => GHOSTTY_KEY_HOME,
        "end" => GHOSTTY_KEY_END,
        "pageup" => GHOSTTY_KEY_PAGE_UP,
        "pagedown" => GHOSTTY_KEY_PAGE_DOWN,
        "up" => GHOSTTY_KEY_ARROW_UP,
        "down" => GHOSTTY_KEY_ARROW_DOWN,
        "left" => GHOSTTY_KEY_ARROW_LEFT,
        "right" => GHOSTTY_KEY_ARROW_RIGHT,
        _ => {
            let number: GhosttyKey = name.strip_prefix('f')?.parse().ok()?;
            if !(1..=12).contains(&number) {
                return None;
            }
            GHOSTTY_KEY_F1 + number - 1
        }
    })
}

fn printable(base: char) -> Option<GhosttyKey> {
    Some(match base {
        'a'..='z' => GHOSTTY_KEY_A + (base as GhosttyKey - 'a' as GhosttyKey),
        '0'..='9' => GHOSTTY_KEY_DIGIT_0 + (base as GhosttyKey - '0' as GhosttyKey),
        '`' => GHOSTTY_KEY_BACKQUOTE,
        '\\' => GHOSTTY_KEY_BACKSLASH,
        '[' => GHOSTTY_KEY_BRACKET_LEFT,
        ']' => GHOSTTY_KEY_BRACKET_RIGHT,
        ',' => GHOSTTY_KEY_COMMA,
        '=' => GHOSTTY_KEY_EQUAL,
        '-' => GHOSTTY_KEY_MINUS,
        '.' => GHOSTTY_KEY_PERIOD,
        '\'' => GHOSTTY_KEY_QUOTE,
        ';' => GHOSTTY_KEY_SEMICOLON,
        '/' => GHOSTTY_KEY_SLASH,
        ' ' => GHOSTTY_KEY_SPACE,
        _ => return None,
    })
}

pub(crate) fn map(name: &str) -> Option<Mapped> {
    if name == "space" {
        return Some(Mapped {
            key: GHOSTTY_KEY_SPACE,
            shifted: false,
            unshifted: Some(' '),
        });
    }
    if let Some(key) = named(name) {
        return Some(Mapped {
            key,
            shifted: false,
            unshifted: None,
        });
    }
    let mut chars = name.chars();
    let (Some(character), None) = (chars.next(), chars.next()) else {
        return None;
    };
    let character = character.to_ascii_lowercase();
    let (base, shifted) = match SHIFTED.iter().find(|(shifted, _)| *shifted == character) {
        Some((_, base)) => (*base, true),
        None => (character, false),
    };
    Some(Mapped {
        key: printable(base).unwrap_or(GHOSTTY_KEY_UNIDENTIFIED),
        shifted,
        unshifted: Some(base),
    })
}

pub(crate) fn mods(key: &Key, shifted: bool) -> GhosttyMods {
    let mut mods: GhosttyMods = 0;
    if key.shift || shifted {
        mods |= GHOSTTY_MODS_SHIFT as GhosttyMods;
    }
    if key.control {
        mods |= GHOSTTY_MODS_CTRL as GhosttyMods;
    }
    if key.alt {
        mods |= GHOSTTY_MODS_ALT as GhosttyMods;
    }
    if key.command {
        mods |= GHOSTTY_MODS_SUPER as GhosttyMods;
    }
    mods
}
