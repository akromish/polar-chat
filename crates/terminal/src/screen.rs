#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub(crate) fn mix(self, other: Rgb, amount: f32) -> Rgb {
        let channel = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * amount).round() as u8;
        Rgb::new(
            channel(self.r, other.r),
            channel(self.g, other.g),
            channel(self.b, other.b),
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Palette {
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    pub selection: Rgb,
    pub ansi: [Rgb; 16],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Style {
    pub foreground: Rgb,
    pub background: Option<Rgb>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikethrough: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub column: u16,
    pub width: u16,
    pub text: String,
    pub style: Style,
}

impl Run {
    fn is_invisible(&self) -> bool {
        self.style.background.is_none()
            && !self.style.underline
            && !self.style.strikethrough
            && self.text.chars().all(char::is_whitespace)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Line {
    pub runs: Vec<Run>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorShape {
    Block,
    HollowBlock,
    Bar,
    Underline,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cursor {
    pub line: u16,
    pub column: u16,
    pub width: u16,
    pub shape: CursorShape,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screen {
    pub columns: u16,
    pub lines: Vec<Line>,
    pub cursor: Option<Cursor>,
    pub background: Rgb,
    pub foreground: Rgb,
}

impl Screen {
    pub fn text(&self) -> String {
        let mut text = String::new();
        for (index, line) in self.lines.iter().enumerate() {
            if index > 0 {
                text.push('\n');
            }
            let mut column = 0;
            for run in &line.runs {
                while column < run.column {
                    text.push(' ');
                    column += 1;
                }
                text.push_str(&run.text);
                column = run.column + run.width;
            }
        }
        text.lines()
            .map(str::trim_end)
            .collect::<Vec<_>>()
            .join("\n")
            .trim_end()
            .to_owned()
    }
}

#[derive(Default)]
pub(crate) struct LineBuilder {
    runs: Vec<Run>,
    last_wide: bool,
}

impl LineBuilder {
    pub(crate) fn push(&mut self, column: u16, text: &str, wide: bool, style: Style) {
        let width = if wide { 2 } else { 1 };
        if !wide
            && !self.last_wide
            && let Some(last) = self.runs.last_mut()
            && last.style == style
            && last.column + last.width == column
        {
            last.text.push_str(text);
            last.width += width;
            return;
        }
        self.last_wide = wide;
        self.runs.push(Run {
            column,
            width,
            text: text.to_owned(),
            style,
        });
    }

    pub(crate) fn finish(self) -> Line {
        Line {
            runs: self
                .runs
                .into_iter()
                .filter(|run| !run.is_invisible())
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(foreground: Rgb) -> Style {
        Style {
            foreground,
            background: None,
            bold: false,
            italic: false,
            underline: false,
            strikethrough: false,
        }
    }

    #[test]
    fn neighbouring_cells_in_one_style_share_a_run_and_blank_runs_are_dropped() {
        let white = plain(Rgb::new(255, 255, 255));
        let red = plain(Rgb::new(255, 0, 0));
        let mut line = LineBuilder::default();
        for (column, text) in "ab".chars().enumerate() {
            line.push(column as u16, &text.to_string(), false, white);
        }
        line.push(2, "c", false, red);
        line.push(3, " ", false, white);
        line.push(4, " ", false, white);
        let line = line.finish();
        assert_eq!(
            line.runs
                .iter()
                .map(|run| (run.column, run.width, run.text.as_str()))
                .collect::<Vec<_>>(),
            vec![(0, 2, "ab"), (2, 1, "c")]
        );
    }

    #[test]
    fn a_wide_character_stands_alone_and_spans_two_columns() {
        let white = plain(Rgb::new(255, 255, 255));
        let mut line = LineBuilder::default();
        line.push(0, "a", false, white);
        line.push(1, "\u{4e16}", true, white);
        line.push(3, "b", false, white);
        let line = line.finish();
        assert_eq!(
            line.runs
                .iter()
                .map(|run| (run.column, run.width))
                .collect::<Vec<_>>(),
            vec![(0, 1), (1, 2), (3, 1)]
        );
    }
}
