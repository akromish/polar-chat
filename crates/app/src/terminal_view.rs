use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use async_channel::Receiver;
use gpui::{
    App, BorderStyle, Bounds, ClipboardItem, Context, DispatchPhase, EventEmitter, FocusHandle,
    FontStyle, FontWeight, Hsla, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, Rgba, Role, ScrollEvent, SharedString, StrikethroughStyle, Task,
    TextAlign, TextRun, UnderlineStyle, WeakEntity, Window, actions, canvas, div, fill, font,
    outline, point, prelude::*, px, size,
};
use polar_terminal::{
    CursorShape, Gesture, Key, Palette, Pointer, Rgb, Screen, Size, Style, Terminal, TerminalEvent,
};

use crate::theme;

actions!(terminal, [Copy, Paste]);

pub const CONTEXT: &str = "Terminal";
const FONT_SIZE: f32 = 12.;
const LINE_HEIGHT: f32 = 16.;
const PADDING: f32 = 12.;
const READY_WITHIN: Duration = Duration::from_millis(1500);
const CURSOR_THICKNESS: f32 = 2.;
const DECORATION_THICKNESS: f32 = 1.;

pub enum TerminalViewEvent {
    Exited,
}

fn rgb_of(color: Rgba) -> Rgb {
    let channel = |value: f32| (value.clamp(0., 1.) * 255.).round() as u8;
    Rgb::new(channel(color.r), channel(color.g), channel(color.b))
}

fn color_of(color: Rgb) -> Hsla {
    gpui::rgb(u32::from_be_bytes([0, color.r, color.g, color.b])).into()
}

pub fn palette() -> Palette {
    Palette {
        foreground: rgb_of(theme::text()),
        background: rgb_of(theme::background()),
        cursor: rgb_of(theme::text()),
        selection: rgb_of(theme::selection()),
        ansi: theme::ansi().map(rgb_of),
    }
}

pub fn initial_size() -> Size {
    Size {
        columns: 80,
        lines: 24,
        cell_width: 7,
        cell_height: LINE_HEIGHT as u16,
    }
}

#[derive(Debug, Clone, Copy)]
struct Grid {
    origin: Point<Pixels>,
    cell_width: Pixels,
    columns: u16,
    lines: u16,
}

impl Grid {
    fn line_height() -> Pixels {
        px(LINE_HEIGHT)
    }

    fn cell(&self, line: u16, column: u16, width: u16) -> Bounds<Pixels> {
        Bounds::new(
            point(
                self.origin.x + self.cell_width * f32::from(column),
                self.origin.y + Self::line_height() * f32::from(line),
            ),
            size(self.cell_width * f32::from(width), Self::line_height()),
        )
    }

    fn pointer(&self, position: Point<Pixels>) -> Pointer {
        let cell_width = f32::from(self.cell_width);
        let x = f32::from(position.x - self.origin.x).max(0.);
        let y = f32::from(position.y - self.origin.y).max(0.);
        Pointer {
            column: ((x / cell_width) as u16).min(self.columns.saturating_sub(1)),
            line: ((y / LINE_HEIGHT) as u16).min(self.lines.saturating_sub(1)),
            x,
            y,
            cell_width,
            height: LINE_HEIGHT * f32::from(self.lines),
        }
    }
}

pub struct TerminalView {
    terminal: Rc<Terminal>,
    focus_handle: FocusHandle,
    grid: Rc<Cell<Option<Grid>>>,
    title: Option<SharedString>,
    selecting: bool,
    scrolled: f32,
    waiting: Option<String>,
    _events: Task<()>,
}

impl EventEmitter<TerminalViewEvent> for TerminalView {}

impl TerminalView {
    pub fn new(
        terminal: Terminal,
        events: Receiver<TerminalEvent>,
        cx: &mut Context<Self>,
    ) -> Self {
        let _events = cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                if this.update(cx, |this, cx| this.handle(event, cx)).is_err() {
                    break;
                }
            }
        });
        Self {
            terminal: Rc::new(terminal),
            focus_handle: cx.focus_handle(),
            grid: Rc::new(Cell::new(None)),
            title: None,
            selecting: false,
            scrolled: 0.,
            waiting: None,
            _events,
        }
    }

    fn handle(&mut self, event: TerminalEvent, cx: &mut Context<Self>) {
        match event {
            TerminalEvent::Changed => {
                if self.terminal.awaits_a_command() {
                    self.run_what_waits();
                }
            }
            TerminalEvent::Title(title) => {
                self.title = (!title.trim().is_empty()).then(|| title.into());
            }
            TerminalEvent::Exited => cx.emit(TerminalViewEvent::Exited),
        }
        cx.notify();
    }

    pub fn run(&mut self, command: String, cx: &mut Context<Self>) {
        self.waiting = Some(command);
        if self.terminal.awaits_a_command() {
            self.run_what_waits();
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(READY_WITHIN).await;
            this.update(cx, |this, _| this.run_what_waits()).ok();
        })
        .detach();
    }

    fn run_what_waits(&mut self) {
        if let Some(command) = self.waiting.take() {
            self.terminal.run(&command);
        }
    }

    pub fn is_free(&self) -> bool {
        self.waiting.is_none() && !self.terminal.is_running_something()
    }

    pub fn text(&self) -> String {
        self.terminal.text()
    }

    pub fn title(&self) -> Option<SharedString> {
        self.title.clone()
    }

    pub fn has_selection(&self) -> bool {
        self.terminal.has_selection()
    }

    pub fn take_selection(&mut self, cx: &mut Context<Self>) -> Option<String> {
        let text = self.terminal.selection_text()?;
        self.terminal.clear_selection();
        cx.notify();
        Some(text)
    }

    pub fn focus_handle(&self) -> FocusHandle {
        self.focus_handle.clone()
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus_handle, cx);
    }

    #[cfg(test)]
    pub(crate) fn terminal(&self) -> &Terminal {
        &self.terminal
    }

    #[cfg(test)]
    pub(crate) fn point_in_cell(&self, column: u16, line: u16, right_half: bool) -> Point<Pixels> {
        let grid = self.grid.get().expect("the terminal has been drawn");
        let cell = grid.cell(line, column, 1);
        let x = match right_half {
            true => cell.origin.x + cell.size.width - px(1.),
            false => cell.origin.x + px(1.),
        };
        point(x, cell.origin.y + cell.size.height / 2.)
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        let key = Key {
            name: &keystroke.key,
            text: keystroke.key_char.as_deref(),
            control: modifiers.control,
            alt: modifiers.alt,
            shift: modifiers.shift,
            command: modifiers.platform,
        };
        if self.terminal.key(&key) {
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.terminal.selection_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.terminal.paste(&text);
        }
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus(window, cx);
        let Some(grid) = self.grid.get() else {
            return;
        };
        self.terminal
            .select(Gesture::Press, grid.pointer(event.position));
        self.selecting = true;
        cx.notify();
    }

    fn drag(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(grid) = self.grid.get() else {
            return;
        };
        self.terminal.select(Gesture::Drag, grid.pointer(position));
        cx.notify();
    }

    fn release(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.selecting = false;
        if let Some(grid) = self.grid.get() {
            self.terminal
                .select(Gesture::Release, grid.pointer(position));
        }
        cx.notify();
    }

    fn scroll_wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(px(LINE_HEIGHT));
        self.scrolled += f32::from(delta.y) / LINE_HEIGHT;
        let lines = self.scrolled.trunc();
        if lines != 0. {
            self.scrolled -= lines;
            self.terminal.scroll(lines as i32);
            cx.notify();
        }
    }
}

fn follow_drag(view: WeakEntity<TerminalView>, window: &mut Window) {
    window.on_mouse_event({
        let view = view.clone();
        move |event: &MouseMoveEvent, phase, _, cx| {
            if phase != DispatchPhase::Capture {
                return;
            }
            view.update(cx, |view, cx| match event.pressed_button {
                Some(MouseButton::Left) => view.drag(event.position, cx),
                _ => view.release(event.position, cx),
            })
            .ok();
        }
    });
    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
        if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
            view.update(cx, |view, cx| view.release(event.position, cx))
                .ok();
        }
    });
}

fn paint_text(
    text: &str,
    style: &Style,
    foreground: Hsla,
    origin: Point<Pixels>,
    grid: &Grid,
    window: &mut Window,
    cx: &mut App,
) {
    let mut face = font(theme::MONO_FONT);
    if style.bold {
        face.weight = FontWeight::BOLD;
    }
    if style.italic {
        face.style = FontStyle::Italic;
    }
    let run = TextRun {
        len: text.len(),
        font: face,
        color: foreground,
        background_color: None,
        underline: style.underline.then_some(UnderlineStyle {
            thickness: px(DECORATION_THICKNESS),
            color: Some(foreground),
            wavy: false,
        }),
        strikethrough: style.strikethrough.then_some(StrikethroughStyle {
            thickness: px(DECORATION_THICKNESS),
            color: Some(foreground),
        }),
    };
    let shaped = window.text_system().shape_line(
        SharedString::from(text.to_owned()),
        px(FONT_SIZE),
        &[run],
        Some(grid.cell_width),
    );
    shaped
        .paint(
            origin,
            Grid::line_height(),
            TextAlign::Left,
            None,
            window,
            cx,
        )
        .ok();
}

fn paint_screen(grid: &Grid, screen: &Screen, focused: bool, window: &mut Window, cx: &mut App) {
    for (index, line) in screen.lines.iter().enumerate() {
        for run in &line.runs {
            if let Some(background) = run.style.background {
                window.paint_quad(fill(
                    grid.cell(index as u16, run.column, run.width),
                    color_of(background),
                ));
            }
        }
    }

    let cursor_color = color_of(screen.foreground);
    let solid_cursor = screen
        .cursor
        .as_ref()
        .filter(|cursor| focused && cursor.shape == CursorShape::Block);
    if let Some(cursor) = &screen.cursor {
        let cell = grid.cell(cursor.line, cursor.column, cursor.width);
        let quad = match (cursor.shape, focused) {
            (CursorShape::Block, true) => fill(cell, cursor_color),
            (CursorShape::Bar, _) => fill(
                Bounds::new(cell.origin, size(px(CURSOR_THICKNESS), cell.size.height)),
                cursor_color,
            ),
            (CursorShape::Underline, _) => fill(
                Bounds::new(
                    point(
                        cell.origin.x,
                        cell.origin.y + cell.size.height - px(CURSOR_THICKNESS),
                    ),
                    size(cell.size.width, px(CURSOR_THICKNESS)),
                ),
                cursor_color,
            ),
            _ => outline(cell, cursor_color, BorderStyle::Solid),
        };
        window.paint_quad(quad);
    }

    for (index, line) in screen.lines.iter().enumerate() {
        for run in &line.runs {
            let origin = grid.cell(index as u16, run.column, run.width).origin;
            paint_text(
                &run.text,
                &run.style,
                color_of(run.style.foreground),
                origin,
                grid,
                window,
                cx,
            );
        }
    }

    if let Some(cursor) = solid_cursor
        && !cursor.text.trim().is_empty()
    {
        let style = screen.lines[usize::from(cursor.line)]
            .runs
            .iter()
            .find(|run| (run.column..run.column + run.width).contains(&cursor.column))
            .map(|run| run.style);
        if let Some(style) = style {
            let origin = grid.cell(cursor.line, cursor.column, cursor.width).origin;
            paint_text(
                &cursor.text,
                &style,
                color_of(screen.background),
                origin,
                grid,
                window,
                cx,
            );
        }
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.terminal.set_palette(&palette());
        let focused = self.focus_handle.is_focused(window);
        let text_system = window.text_system();
        let cell_width = text_system
            .advance(
                text_system.resolve_font(&font(theme::MONO_FONT)),
                px(FONT_SIZE),
                'm',
            )
            .map(|advance| advance.width)
            .unwrap_or(px(FONT_SIZE * 0.6));
        let terminal = self.terminal.clone();
        let grid_slot = self.grid.clone();
        let selecting = self.selecting;
        let view = cx.entity().downgrade();

        div()
            .id("terminal")
            .role(Role::Terminal)
            .aria_label("Terminal")
            .key_context(CONTEXT)
            .track_focus(&self.focus_handle)
            .size_full()
            .p(px(PADDING))
            .bg(theme::background())
            .cursor_text()
            .on_key_down(cx.listener(Self::key_down))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::paste))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_scroll(cx.listener(Self::scroll_wheel))
            .child(
                canvas(
                    move |bounds, _, _| {
                        let columns = (f32::from(bounds.size.width) / f32::from(cell_width))
                            .floor()
                            .max(1.) as u16;
                        let lines = (f32::from(bounds.size.height) / LINE_HEIGHT)
                            .floor()
                            .max(1.) as u16;
                        terminal.resize(Size {
                            columns,
                            lines,
                            cell_width: f32::from(cell_width).round() as u16,
                            cell_height: LINE_HEIGHT as u16,
                        });
                        let grid = Grid {
                            origin: bounds.origin,
                            cell_width,
                            columns,
                            lines,
                        };
                        grid_slot.set(Some(grid));
                        (grid, terminal.screen())
                    },
                    move |_, (grid, screen), window, cx| {
                        paint_screen(&grid, &screen, focused, window, cx);
                        if selecting {
                            follow_drag(view, window);
                        }
                    },
                )
                .size_full(),
            )
    }
}
