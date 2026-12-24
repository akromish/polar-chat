use std::ffi::c_void;
use std::mem;
use std::ptr;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Result, bail};
use polar_ghostty_sys::*;

use crate::keys::{self, Key};
use crate::screen::{Cursor, CursorShape, Line, LineBuilder, Palette, Rgb, Screen, Style};

const SCROLLBACK_LINES: usize = 10_000;
const SCROLLBACK_BYTES: usize = 16_000_000;
const GRAPHEME_CLUSTERS: GhosttyMode = 2027;
const BRACKETED_PASTE: GhosttyMode = 2004;
const SUBPIXEL: f32 = 64.;
const REPEAT_CLICK_NS: u64 = 500_000_000;
const REPEAT_CLICK_DISTANCE: f64 = 4. * SUBPIXEL as f64;
const FAINT: f32 = 0.5;
const STYLE_BOLD: u32 = 1 << 0;
const STYLE_ITALIC: u32 = 1 << 1;
const STYLE_FAINT: u32 = 1 << 2;
const STYLE_INVERSE: u32 = 1 << 4;
const STYLE_INVISIBLE: u32 = 1 << 5;
const STYLE_STRIKETHROUGH: u32 = 1 << 6;
const STYLE_UNDERLINE_MASK: u32 = 0x7 << GHOSTTY_STYLE_UNDERLINE_SHIFT;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gesture {
    Press,
    Drag,
    Release,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pointer {
    pub column: u16,
    pub line: u16,
    pub x: f32,
    pub y: f32,
    pub cell_width: f32,
    pub height: f32,
}

struct Callbacks {
    replies: Vec<u8>,
    title_changed: bool,
    size: GhosttySizeReportSize,
}

unsafe extern "C" fn on_write_pty(
    _: GhosttyTerminal,
    userdata: *mut c_void,
    data: *const u8,
    len: usize,
) {
    let callbacks = unsafe { &mut *userdata.cast::<Callbacks>() };
    if !data.is_null() && len > 0 {
        callbacks
            .replies
            .extend_from_slice(unsafe { std::slice::from_raw_parts(data, len) });
    }
}

unsafe extern "C" fn on_title_changed(_: GhosttyTerminal, userdata: *mut c_void) {
    let callbacks = unsafe { &mut *userdata.cast::<Callbacks>() };
    callbacks.title_changed = true;
}

unsafe extern "C" fn on_size(
    _: GhosttyTerminal,
    userdata: *mut c_void,
    out: *mut GhosttySizeReportSize,
) -> bool {
    let callbacks = unsafe { &*userdata.cast::<Callbacks>() };
    if callbacks.size.cell_width == 0 || callbacks.size.cell_height == 0 {
        return false;
    }
    unsafe { *out = callbacks.size };
    true
}

fn check(result: GhosttyResult, what: &str) -> Result<()> {
    if result != GHOSTTY_SUCCESS {
        bail!("libghostty-vt could not {what} (error {result})");
    }
    Ok(())
}

fn rgb(color: GhosttyColorRgb) -> Rgb {
    Rgb::new(color.r, color.g, color.b)
}

fn ghostty_rgb(color: Rgb) -> GhosttyColorRgb {
    GhosttyColorRgb {
        r: color.r,
        g: color.g,
        b: color.b,
    }
}

fn now_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos() as u64)
}

pub(crate) struct Vt {
    term: GhosttyTerminal,
    render: GhosttyRenderState,
    rows: GhosttyRenderStateRowIterator,
    cells: GhosttyRenderStateRowCells,
    keys: GhosttyKeyEncoder,
    key_event: GhosttyKeyEvent,
    gesture: GhosttySelectionGesture,
    press: GhosttySelectionGestureEvent,
    drag: GhosttySelectionGestureEvent,
    release: GhosttySelectionGestureEvent,
    callbacks: Box<Callbacks>,
    columns: u16,
    lines: u16,
    default_palette: [GhosttyColorRgb; 256],
    palette: Palette,
}

unsafe impl Send for Vt {}

impl Vt {
    pub(crate) fn new(columns: u16, lines: u16, palette: &Palette) -> Result<Self> {
        let columns = columns.max(1);
        let lines = lines.max(1);
        let mut vt = Vt {
            term: ptr::null_mut(),
            render: ptr::null_mut(),
            rows: ptr::null_mut(),
            cells: ptr::null_mut(),
            keys: ptr::null_mut(),
            key_event: ptr::null_mut(),
            gesture: ptr::null_mut(),
            press: ptr::null_mut(),
            drag: ptr::null_mut(),
            release: ptr::null_mut(),
            callbacks: Box::new(Callbacks {
                replies: Vec::new(),
                title_changed: false,
                size: GhosttySizeReportSize {
                    rows: lines,
                    columns,
                    cell_width: 0,
                    cell_height: 0,
                },
            }),
            columns,
            lines,
            default_palette: [GhosttyColorRgb::default(); 256],
            palette: palette.clone(),
        };
        unsafe {
            let allocator = ptr::null();
            check(
                ghostty_terminal_new(allocator, &mut vt.term, columns, lines),
                "create a terminal",
            )?;
            check(
                ghostty_render_state_new(allocator, &mut vt.render),
                "create a render state",
            )?;
            check(
                ghostty_render_state_row_iterator_new(allocator, &mut vt.rows),
                "create a row iterator",
            )?;
            check(
                ghostty_render_state_row_cells_new(allocator, &mut vt.cells),
                "create a cell iterator",
            )?;
            check(
                ghostty_key_encoder_new(allocator, &mut vt.keys),
                "create a key encoder",
            )?;
            check(
                ghostty_key_event_new(allocator, &mut vt.key_event),
                "create a key event",
            )?;
            check(
                ghostty_selection_gesture_new(allocator, &mut vt.gesture),
                "create a selection gesture",
            )?;
            for (event, kind) in [
                (&mut vt.press, GHOSTTY_SELECTION_GESTURE_EVENT_TYPE_PRESS),
                (&mut vt.drag, GHOSTTY_SELECTION_GESTURE_EVENT_TYPE_DRAG),
                (
                    &mut vt.release,
                    GHOSTTY_SELECTION_GESTURE_EVENT_TYPE_RELEASE,
                ),
            ] {
                check(
                    ghostty_selection_gesture_event_new(allocator, event, kind),
                    "create a selection event",
                )?;
            }
        }
        vt.configure()?;
        Ok(vt)
    }

    fn set(&self, option: GhosttyTerminalOption, value: *const c_void) -> Result<()> {
        check(
            unsafe { ghostty_terminal_set(self.term, option, value) },
            "configure the terminal",
        )
    }

    fn configure(&mut self) -> Result<()> {
        let userdata = ptr::from_mut::<Callbacks>(&mut self.callbacks).cast::<c_void>();
        let write: GhosttyTerminalWritePtyFn = Some(on_write_pty);
        let title: GhosttyTerminalTitleChangedFn = Some(on_title_changed);
        let size: GhosttyTerminalSizeFn = Some(on_size);
        let grapheme_clusters = GhosttyTerminalModeConfig {
            mode: GRAPHEME_CLUSTERS,
            value: true,
        };
        unsafe {
            self.set(GHOSTTY_TERMINAL_OPT_USERDATA, userdata)?;
            self.set(
                GHOSTTY_TERMINAL_OPT_WRITE_PTY,
                mem::transmute::<GhosttyTerminalWritePtyFn, *const c_void>(write),
            )?;
            self.set(
                GHOSTTY_TERMINAL_OPT_TITLE_CHANGED,
                mem::transmute::<GhosttyTerminalTitleChangedFn, *const c_void>(title),
            )?;
            self.set(
                GHOSTTY_TERMINAL_OPT_SIZE,
                mem::transmute::<GhosttyTerminalSizeFn, *const c_void>(size),
            )?;
        }
        self.set(
            GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_LINES,
            ptr::from_ref(&SCROLLBACK_LINES).cast(),
        )?;
        self.set(
            GHOSTTY_TERMINAL_OPT_SCROLLBACK_MAX_BYTES,
            ptr::from_ref(&SCROLLBACK_BYTES).cast(),
        )?;
        self.set(
            GHOSTTY_TERMINAL_OPT_MODE_DEFAULT,
            ptr::from_ref(&grapheme_clusters).cast(),
        )?;
        check(
            unsafe {
                ghostty_terminal_get(
                    self.term,
                    GHOSTTY_TERMINAL_DATA_COLOR_PALETTE_DEFAULT,
                    ptr::from_mut(&mut self.default_palette).cast(),
                )
            },
            "read its default palette",
        )?;
        self.apply_palette()
    }

    fn apply_palette(&self) -> Result<()> {
        let mut palette = self.default_palette;
        for (slot, color) in palette.iter_mut().zip(self.palette.ansi) {
            *slot = ghostty_rgb(color);
        }
        let foreground = ghostty_rgb(self.palette.foreground);
        let background = ghostty_rgb(self.palette.background);
        let cursor = ghostty_rgb(self.palette.cursor);
        self.set(
            GHOSTTY_TERMINAL_OPT_COLOR_FOREGROUND,
            ptr::from_ref(&foreground).cast(),
        )?;
        self.set(
            GHOSTTY_TERMINAL_OPT_COLOR_BACKGROUND,
            ptr::from_ref(&background).cast(),
        )?;
        self.set(
            GHOSTTY_TERMINAL_OPT_COLOR_CURSOR,
            ptr::from_ref(&cursor).cast(),
        )?;
        self.set(
            GHOSTTY_TERMINAL_OPT_COLOR_PALETTE,
            ptr::from_ref(&palette).cast(),
        )
    }

    pub(crate) fn set_palette(&mut self, palette: &Palette) {
        if self.palette != *palette {
            self.palette = palette.clone();
            self.apply_palette().ok();
        }
    }

    pub(crate) fn size(&self) -> (u16, u16) {
        (self.columns, self.lines)
    }

    pub(crate) fn write(&mut self, bytes: &[u8]) {
        unsafe { ghostty_terminal_vt_write(self.term, bytes.as_ptr(), bytes.len()) };
    }

    pub(crate) fn take_replies(&mut self) -> Vec<u8> {
        mem::take(&mut self.callbacks.replies)
    }

    pub(crate) fn take_title(&mut self) -> Option<String> {
        if !mem::take(&mut self.callbacks.title_changed) {
            return None;
        }
        let mut title = GhosttyString::default();
        let read = unsafe {
            ghostty_terminal_get(
                self.term,
                GHOSTTY_TERMINAL_DATA_TITLE,
                ptr::from_mut(&mut title).cast(),
            )
        };
        if read != GHOSTTY_SUCCESS || title.ptr.is_null() {
            return Some(String::new());
        }
        let bytes = unsafe { std::slice::from_raw_parts(title.ptr, title.len) };
        Some(String::from_utf8_lossy(bytes).into_owned())
    }

    pub(crate) fn resize(&mut self, columns: u16, lines: u16, cell_width: u32, cell_height: u32) {
        let columns = columns.max(1);
        let lines = lines.max(1);
        self.callbacks.size = GhosttySizeReportSize {
            rows: lines,
            columns,
            cell_width,
            cell_height,
        };
        if (columns, lines) == (self.columns, self.lines) {
            return;
        }
        let resized =
            unsafe { ghostty_terminal_resize(self.term, columns, lines, cell_width, cell_height) };
        if resized == GHOSTTY_SUCCESS {
            self.columns = columns;
            self.lines = lines;
        }
    }

    fn mode(&self, mode: GhosttyMode) -> bool {
        let mut config = GhosttyTerminalModeConfig { mode, value: false };
        let read = unsafe {
            ghostty_terminal_get(
                self.term,
                GHOSTTY_TERMINAL_DATA_MODE,
                ptr::from_mut(&mut config).cast(),
            )
        };
        read == GHOSTTY_SUCCESS && config.value
    }

    fn data_bool(&self, data: GhosttyTerminalData) -> bool {
        let mut value = false;
        unsafe { ghostty_terminal_get(self.term, data, ptr::from_mut(&mut value).cast()) };
        value
    }

    pub(crate) fn alternate_screen(&self) -> bool {
        let mut screen: GhosttyTerminalScreen = GHOSTTY_TERMINAL_SCREEN_PRIMARY;
        unsafe {
            ghostty_terminal_get(
                self.term,
                GHOSTTY_TERMINAL_DATA_ACTIVE_SCREEN,
                ptr::from_mut(&mut screen).cast(),
            )
        };
        screen == GHOSTTY_TERMINAL_SCREEN_ALTERNATE
    }

    pub(crate) fn scroll(&mut self, delta: isize) {
        let mut scroll = GhosttyTerminalScrollViewport {
            tag: GHOSTTY_TERMINAL_SCROLL_VIEWPORT_DELTA,
            ..Default::default()
        };
        scroll.value.delta = delta;
        unsafe { ghostty_terminal_scroll_viewport(self.term, scroll) };
    }

    pub(crate) fn scroll_to_bottom(&mut self) {
        if self.data_bool(GHOSTTY_TERMINAL_DATA_VIEWPORT_ACTIVE) {
            return;
        }
        let scroll = GhosttyTerminalScrollViewport {
            tag: GHOSTTY_TERMINAL_SCROLL_VIEWPORT_BOTTOM,
            ..Default::default()
        };
        unsafe { ghostty_terminal_scroll_viewport(self.term, scroll) };
    }

    pub(crate) fn encode_key(&mut self, key: &Key) -> Vec<u8> {
        let Some(mapped) = keys::map(key.name) else {
            return key
                .text
                .map(|text| text.as_bytes().to_vec())
                .unwrap_or_default();
        };
        let mods = keys::mods(key, mapped.shifted);
        let text = match key.name {
            "space" => Some(" "),
            _ => key.text,
        };
        let printable = text.filter(|text| !text.is_empty() && !text.chars().any(char::is_control));
        let mut consumed = mods & GHOSTTY_MODS_SHIFT as GhosttyMods;
        if key.alt && printable.is_some() {
            consumed |= GHOSTTY_MODS_ALT as GhosttyMods;
        }
        let option_as_alt = GHOSTTY_OPTION_AS_ALT_FALSE;
        let utf8 = match printable {
            Some(text) => GhosttyString {
                ptr: text.as_ptr(),
                len: text.len(),
            },
            None => GhosttyString::default(),
        };
        let mut buffer = [0u8; 128];
        let mut written = 0usize;
        let encoded = unsafe {
            ghostty_key_encoder_set_from_terminal(self.keys, self.term);
            ghostty_key_encoder_set(
                self.keys,
                GHOSTTY_KEY_ENCODER_OPT_MACOS_OPTION_AS_ALT,
                ptr::from_ref(&option_as_alt).cast(),
            );
            let event = self.key_event;
            ghostty_key_event_set_action(event, GHOSTTY_KEY_ACTION_PRESS);
            ghostty_key_event_set_key(event, mapped.key);
            ghostty_key_event_set_mods(event, mods);
            ghostty_key_event_set_consumed_mods(
                event,
                if printable.is_some() { consumed } else { 0 },
            );
            ghostty_key_event_set_utf8(event, utf8);
            ghostty_key_event_set_unshifted_codepoint(event, mapped.unshifted.map_or(0, u32::from));
            ghostty_key_encoder_encode(
                self.keys,
                event,
                buffer.as_mut_ptr(),
                buffer.len(),
                &mut written,
            )
        };
        if encoded != GHOSTTY_SUCCESS {
            return Vec::new();
        }
        buffer[..written].to_vec()
    }

    pub(crate) fn takes_whole_pastes(&self) -> bool {
        self.mode(BRACKETED_PASTE)
    }

    pub(crate) fn encode_paste(&self, text: &str) -> Vec<u8> {
        let bracketed = self.mode(BRACKETED_PASTE);
        let mut data = text.as_bytes().to_vec();
        let mut needed = 0usize;
        unsafe {
            ghostty_paste_encode(
                data.as_mut_ptr().cast(),
                data.len(),
                bracketed,
                ptr::null_mut(),
                0,
                &mut needed,
            )
        };
        let mut buffer = vec![0u8; needed];
        let mut written = 0usize;
        let encoded = unsafe {
            ghostty_paste_encode(
                data.as_mut_ptr().cast(),
                data.len(),
                bracketed,
                buffer.as_mut_ptr(),
                buffer.len(),
                &mut written,
            )
        };
        if encoded != GHOSTTY_SUCCESS {
            return Vec::new();
        }
        buffer.truncate(written);
        buffer
    }

    pub(crate) fn select(&mut self, gesture: Gesture, pointer: Pointer) {
        let mut point = GhosttyPoint {
            tag: GHOSTTY_POINT_TAG_VIEWPORT,
            ..Default::default()
        };
        point.value.coordinate = GhosttyPointCoordinate {
            x: pointer.column.min(self.columns - 1),
            y: u32::from(pointer.line.min(self.lines - 1)),
        };
        let mut reference = GhosttyGridRef::default();
        if unsafe { ghostty_terminal_grid_ref(self.term, point, &mut reference) } != GHOSTTY_SUCCESS
        {
            return;
        }
        let position = GhosttySurfacePosition {
            x: f64::from(pointer.x * SUBPIXEL),
            y: f64::from(pointer.y * SUBPIXEL),
        };
        let event = match gesture {
            Gesture::Press => self.press,
            Gesture::Drag => self.drag,
            Gesture::Release => self.release,
        };
        let set = |option, value: *const c_void| unsafe {
            ghostty_selection_gesture_event_set(event, option, value)
        };
        set(
            GHOSTTY_SELECTION_GESTURE_EVENT_OPT_REF,
            ptr::from_ref(&reference).cast(),
        );
        if gesture != Gesture::Release {
            set(
                GHOSTTY_SELECTION_GESTURE_EVENT_OPT_POSITION,
                ptr::from_ref(&position).cast(),
            );
        }
        match gesture {
            Gesture::Press => {
                let now = now_ns();
                set(
                    GHOSTTY_SELECTION_GESTURE_EVENT_OPT_TIME_NS,
                    ptr::from_ref(&now).cast(),
                );
                set(
                    GHOSTTY_SELECTION_GESTURE_EVENT_OPT_REPEAT_INTERVAL_NS,
                    ptr::from_ref(&REPEAT_CLICK_NS).cast(),
                );
                set(
                    GHOSTTY_SELECTION_GESTURE_EVENT_OPT_REPEAT_DISTANCE,
                    ptr::from_ref(&REPEAT_CLICK_DISTANCE).cast(),
                );
            }
            Gesture::Drag => {
                let geometry = GhosttySelectionGestureGeometry {
                    columns: u32::from(self.columns),
                    cell_width: (pointer.cell_width.max(1.) * SUBPIXEL).round() as u32,
                    padding_left: 0,
                    screen_height: (pointer.height.max(1.) * SUBPIXEL).round() as u32,
                };
                set(
                    GHOSTTY_SELECTION_GESTURE_EVENT_OPT_GEOMETRY,
                    ptr::from_ref(&geometry).cast(),
                );
            }
            Gesture::Release => {}
        }
        let mut selection = GhosttySelection::default();
        let applied = unsafe {
            ghostty_selection_gesture_event(self.gesture, self.term, event, &mut selection)
        };
        if applied == GHOSTTY_SUCCESS {
            self.set(
                GHOSTTY_TERMINAL_OPT_SELECTION,
                ptr::from_ref(&selection).cast(),
            )
            .ok();
        } else if gesture == Gesture::Press {
            self.clear_selection();
        }
    }

    pub(crate) fn clear_selection(&mut self) {
        self.set(GHOSTTY_TERMINAL_OPT_SELECTION, ptr::null()).ok();
    }

    fn selection(&self) -> Option<GhosttySelection> {
        let mut selection = GhosttySelection::default();
        let read = unsafe {
            ghostty_terminal_get(
                self.term,
                GHOSTTY_TERMINAL_DATA_SELECTION,
                ptr::from_mut(&mut selection).cast(),
            )
        };
        (read == GHOSTTY_SUCCESS).then_some(selection)
    }

    pub(crate) fn has_selection(&self) -> bool {
        self.selection().is_some()
    }

    pub(crate) fn selection_text(&self) -> Option<String> {
        let selection = self.selection()?;
        let text = self.format(Some(&selection))?;
        (!text.is_empty()).then_some(text)
    }

    pub(crate) fn text(&self) -> String {
        self.format(None).unwrap_or_default()
    }

    fn format(&self, selection: Option<&GhosttySelection>) -> Option<String> {
        let mut formatter: GhosttyFormatter = ptr::null_mut();
        unsafe {
            if ghostty_formatter_terminal_new(ptr::null(), &mut formatter, self.term)
                != GHOSTTY_SUCCESS
            {
                return None;
            }
            let emit = GHOSTTY_FORMATTER_FORMAT_PLAIN;
            let yes = true;
            ghostty_formatter_set(
                formatter,
                GHOSTTY_FORMATTER_OPT_EMIT,
                ptr::from_ref(&emit).cast(),
            );
            ghostty_formatter_set(
                formatter,
                GHOSTTY_FORMATTER_OPT_UNWRAP,
                ptr::from_ref(&yes).cast(),
            );
            ghostty_formatter_set(
                formatter,
                GHOSTTY_FORMATTER_OPT_TRIM,
                ptr::from_ref(&yes).cast(),
            );
            if let Some(selection) = selection {
                ghostty_formatter_set(
                    formatter,
                    GHOSTTY_FORMATTER_OPT_SELECTION,
                    ptr::from_ref(selection).cast(),
                );
            }
            let mut bytes: *mut u8 = ptr::null_mut();
            let mut len = 0usize;
            let formatted =
                ghostty_formatter_format_alloc(formatter, ptr::null(), &mut bytes, &mut len);
            ghostty_formatter_free(formatter);
            if formatted != GHOSTTY_SUCCESS {
                return None;
            }
            if bytes.is_null() {
                return Some(String::new());
            }
            let text = String::from_utf8_lossy(std::slice::from_raw_parts(bytes, len)).into_owned();
            ghostty_free(ptr::null(), bytes, len);
            Some(text)
        }
    }

    pub(crate) fn screen(&mut self) -> Screen {
        unsafe {
            ghostty_render_state_update(self.render, self.term);
            let mut colors = GhosttyRenderStateColors {
                size: mem::size_of::<GhosttyRenderStateColors>(),
                ..Default::default()
            };
            ghostty_render_state_get(
                self.render,
                GHOSTTY_RENDER_STATE_DATA_COLORS,
                ptr::from_mut(&mut colors).cast(),
            );
            let foreground = rgb(colors.foreground);
            let background = rgb(colors.background);

            let mut lines = Vec::with_capacity(usize::from(self.lines));
            ghostty_render_state_get(
                self.render,
                GHOSTTY_RENDER_STATE_DATA_ROW_ITERATOR,
                ptr::from_mut(&mut self.rows).cast(),
            );
            let mut text = Vec::with_capacity(16);
            while ghostty_render_state_row_iterator_next(self.rows) {
                let mut selected = GhosttyRenderStateRowSelection {
                    size: mem::size_of::<GhosttyRenderStateRowSelection>(),
                    ..Default::default()
                };
                let selection = (ghostty_render_state_row_get(
                    self.rows,
                    GHOSTTY_RENDER_STATE_ROW_DATA_SELECTION,
                    ptr::from_mut(&mut selected).cast(),
                ) == GHOSTTY_SUCCESS)
                    .then_some(selected.start_x..=selected.end_x);
                ghostty_render_state_row_get(
                    self.rows,
                    GHOSTTY_RENDER_STATE_ROW_DATA_CELLS,
                    ptr::from_mut(&mut self.cells).cast(),
                );
                let mut line = LineBuilder::default();
                let mut column: u16 = 0;
                while ghostty_render_state_row_cells_next(self.cells) {
                    let in_selection = selection
                        .as_ref()
                        .is_some_and(|range| range.contains(&column));
                    if let Some((cell_text, wide, style)) =
                        self.read_cell(foreground, background, in_selection, &mut text)
                    {
                        line.push(column, &cell_text, wide, style);
                    }
                    column += 1;
                }
                lines.push(line.finish());
            }

            let mut cursor = GhosttyRenderStateCursor {
                size: mem::size_of::<GhosttyRenderStateCursor>(),
                ..Default::default()
            };
            ghostty_render_state_get(
                self.render,
                GHOSTTY_RENDER_STATE_DATA_CURSOR,
                ptr::from_mut(&mut cursor).cast(),
            );
            let cursor = (cursor.visible && cursor.viewport_has_value).then(|| {
                let column = match cursor.wide_tail {
                    true => cursor.viewport_x.saturating_sub(1),
                    false => cursor.viewport_x,
                };
                self.cursor_cell(column, cursor.viewport_y, cursor.visual_style)
            });
            ghostty_render_state_clean(self.render);
            let cursor = cursor.map(|cursor| place_cursor(cursor, &lines));

            Screen {
                columns: self.columns,
                lines,
                cursor,
                background,
                foreground,
            }
        }
    }

    fn cursor_cell(&self, column: u16, line: u16, style: GhosttyCursorStyle) -> Cursor {
        let shape = match style {
            GHOSTTY_CURSOR_STYLE_BAR => CursorShape::Bar,
            GHOSTTY_CURSOR_STYLE_UNDERLINE => CursorShape::Underline,
            GHOSTTY_CURSOR_STYLE_BLOCK_HOLLOW => CursorShape::HollowBlock,
            _ => CursorShape::Block,
        };
        Cursor {
            line,
            column,
            width: 1,
            shape,
            text: String::new(),
        }
    }

    unsafe fn read_cell(
        &self,
        default_foreground: Rgb,
        default_background: Rgb,
        selected: bool,
        scratch: &mut Vec<u8>,
    ) -> Option<(String, bool, Style)> {
        let cells = self.cells;
        let mut raw: GhosttyCell = 0;
        unsafe {
            ghostty_render_state_row_cells_get(
                cells,
                GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_RAW,
                ptr::from_mut(&mut raw).cast(),
            );
        }
        let mut wide: GhosttyCellWide = GHOSTTY_CELL_WIDE_NARROW;
        unsafe { ghostty_cell_get(raw, GHOSTTY_CELL_DATA_WIDE, ptr::from_mut(&mut wide).cast()) };
        if wide == GHOSTTY_CELL_WIDE_SPACER_TAIL || wide == GHOSTTY_CELL_WIDE_SPACER_HEAD {
            return None;
        }

        let mut style = GhosttyStyle::default();
        let mut foreground = GhosttyColorRgb::default();
        let mut background = GhosttyColorRgb::default();
        let (has_foreground, has_background) = unsafe {
            ghostty_render_state_row_cells_get(
                cells,
                GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_STYLE,
                ptr::from_mut(&mut style).cast(),
            );
            (
                ghostty_render_state_row_cells_get(
                    cells,
                    GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_FG_COLOR,
                    ptr::from_mut(&mut foreground).cast(),
                ) == GHOSTTY_SUCCESS,
                ghostty_render_state_row_cells_get(
                    cells,
                    GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_BG_COLOR,
                    ptr::from_mut(&mut background).cast(),
                ) == GHOSTTY_SUCCESS,
            )
        };
        let flags = u32::from(style.flags);
        let flag = |bit: u32| flags & bit != 0;
        let mut foreground = match has_foreground {
            true => rgb(foreground),
            false => default_foreground,
        };
        let mut background = has_background.then(|| rgb(background));
        if flag(STYLE_INVERSE) {
            let swapped = background.unwrap_or(default_background);
            background = Some(foreground);
            foreground = swapped;
        }
        if flag(STYLE_FAINT) {
            foreground = foreground.mix(background.unwrap_or(default_background), FAINT);
        }
        if selected {
            background = Some(self.palette.selection);
        }

        let mut text = String::new();
        if !flag(STYLE_INVISIBLE) {
            let mut buffer = GhosttyBuffer {
                ptr: scratch.as_mut_ptr(),
                cap: scratch.capacity(),
                len: 0,
            };
            let mut read = unsafe {
                ghostty_render_state_row_cells_get(
                    cells,
                    GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_GRAPHEMES_UTF8,
                    ptr::from_mut(&mut buffer).cast(),
                )
            };
            if read == GHOSTTY_OUT_OF_SPACE {
                scratch.reserve(buffer.len);
                buffer = GhosttyBuffer {
                    ptr: scratch.as_mut_ptr(),
                    cap: scratch.capacity(),
                    len: 0,
                };
                read = unsafe {
                    ghostty_render_state_row_cells_get(
                        cells,
                        GHOSTTY_RENDER_STATE_ROW_CELLS_DATA_GRAPHEMES_UTF8,
                        ptr::from_mut(&mut buffer).cast(),
                    )
                };
            }
            if read == GHOSTTY_SUCCESS && buffer.len > 0 {
                let bytes = unsafe { std::slice::from_raw_parts(buffer.ptr, buffer.len) };
                text = String::from_utf8_lossy(bytes).into_owned();
            }
        }
        if text.is_empty() {
            text.push(' ');
        }

        let underline = flags & STYLE_UNDERLINE_MASK != 0;
        Some((
            text,
            wide == GHOSTTY_CELL_WIDE_WIDE,
            Style {
                foreground,
                background,
                bold: flag(STYLE_BOLD),
                italic: flag(STYLE_ITALIC),
                underline,
                strikethrough: flag(STYLE_STRIKETHROUGH),
            },
        ))
    }
}

fn place_cursor(mut cursor: Cursor, lines: &[Line]) -> Cursor {
    let run = lines.get(usize::from(cursor.line)).and_then(|line| {
        line.runs
            .iter()
            .find(|run| (run.column..run.column + run.width).contains(&cursor.column))
    });
    if let Some(run) = run {
        let offset = usize::from(cursor.column - run.column);
        if run.width == 2 && run.text.chars().count() == 1 {
            cursor.column = run.column;
            cursor.width = 2;
            cursor.text = run.text.clone();
        } else if let Some(character) = run.text.chars().nth(offset) {
            cursor.text = character.to_string();
        }
    }
    cursor
}

impl Drop for Vt {
    fn drop(&mut self) {
        unsafe {
            for event in [self.press, self.drag, self.release] {
                ghostty_selection_gesture_event_free(event);
            }
            if !self.gesture.is_null() {
                ghostty_selection_gesture_free(self.gesture, self.term);
            }
            if !self.key_event.is_null() {
                ghostty_key_event_free(self.key_event);
            }
            if !self.keys.is_null() {
                ghostty_key_encoder_free(self.keys);
            }
            if !self.cells.is_null() {
                ghostty_render_state_row_cells_free(self.cells);
            }
            if !self.rows.is_null() {
                ghostty_render_state_row_iterator_free(self.rows);
            }
            if !self.render.is_null() {
                ghostty_render_state_free(self.render);
            }
            if !self.term.is_null() {
                ghostty_terminal_free(self.term);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vt() -> Vt {
        let palette = Palette {
            foreground: Rgb::new(255, 255, 255),
            background: Rgb::new(0, 0, 0),
            cursor: Rgb::new(255, 255, 255),
            selection: Rgb::new(50, 50, 50),
            ansi: [Rgb::default(); 16],
        };
        Vt::new(20, 4, &palette).unwrap()
    }

    fn press(
        vt: &mut Vt,
        name: &str,
        text: Option<&str>,
        change: impl FnOnce(&mut Key),
    ) -> Vec<u8> {
        let mut key = Key {
            name,
            text,
            ..Key::default()
        };
        change(&mut key);
        vt.encode_key(&key)
    }

    #[test]
    fn keys_are_encoded_the_way_programs_expect() {
        let mut vt = vt();
        assert_eq!(press(&mut vt, "a", Some("a"), |_| {}), b"a");
        assert_eq!(press(&mut vt, "?", Some("?"), |_| {}), b"?");
        assert_eq!(press(&mut vt, "enter", Some("\n"), |_| {}), b"\r");
        assert_eq!(press(&mut vt, "backspace", None, |_| {}), b"\x7f");
        assert_eq!(press(&mut vt, "escape", None, |_| {}), b"\x1b");
        assert_eq!(press(&mut vt, "c", None, |key| key.control = true), b"\x03");
        assert_eq!(
            press(&mut vt, "tab", Some("\t"), |key| key.shift = true),
            b"\x1b[Z"
        );
        assert_eq!(press(&mut vt, "up", None, |_| {}), b"\x1b[A");
        assert_eq!(
            press(&mut vt, "left", None, |key| key.alt = true),
            b"\x1b[1;3D"
        );

        vt.write(b"\x1b[?1h");
        assert_eq!(
            press(&mut vt, "up", None, |_| {}),
            b"\x1bOA",
            "a full-screen program asks for application cursor keys"
        );
    }

    #[test]
    fn a_paste_is_bracketed_only_when_the_program_asks() {
        let mut vt = vt();
        assert_eq!(vt.encode_paste("one\ntwo"), b"one\rtwo");
        vt.write(b"\x1b[?2004h");
        assert_eq!(vt.encode_paste("one\ntwo"), b"\x1b[200~one\ntwo\x1b[201~");
    }

    #[test]
    fn the_terminal_answers_a_cursor_position_query() {
        let mut vt = vt();
        vt.write(b"abc\x1b[6n");
        assert_eq!(vt.take_replies(), b"\x1b[1;4R");
    }
}
