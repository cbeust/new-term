use std::cell::RefCell;
use std::rc::Rc;

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Grid, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionRange, SelectionType};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Processor};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RgbColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollViewport {
    #[cfg(test)]
    Top,
    Bottom,
    Delta(isize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorVisualStyle {
    Bar,
    Block,
    Underline,
    BlockHollow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaletteColors {
    pub foreground: RgbColor,
    pub background: RgbColor,
    pub cursor: RgbColor,
}

struct TermSize {
    columns: usize,
    screen_lines: usize,
}

impl Dimensions for TermSize {
    fn total_lines(&self) -> usize {
        self.screen_lines
    }

    fn screen_lines(&self) -> usize {
        self.screen_lines
    }

    fn columns(&self) -> usize {
        self.columns
    }
}

type PtyWriteCallback = Box<dyn FnMut(&[u8])>;

#[derive(Default)]
struct VtSharedState {
    title: String,
    pty_writer: Option<PtyWriteCallback>,
}

#[derive(Clone)]
struct VtEventListener {
    shared: Rc<RefCell<VtSharedState>>,
}

impl EventListener for VtEventListener {
    fn send_event(&self, event: Event) {
        match event {
            Event::Title(title) => {
                self.shared.borrow_mut().title = title;
            }
            Event::ResetTitle => {
                self.shared.borrow_mut().title.clear();
            }
            Event::PtyWrite(text) => {
                if let Some(writer) = self.shared.borrow_mut().pty_writer.as_mut() {
                    writer(text.as_bytes());
                }
            }
            _ => {}
        }
    }
}

#[derive(Default)]
struct Osc7Scanner {
    state: Osc7State,
    buf: Vec<u8>,
    pwd: String,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Osc7State {
    #[default]
    Ground,
    Esc,
    Osc,
    OscSaw7,
    Osc7Body,
    Osc7Esc,
}

impl Osc7Scanner {
    fn feed(&mut self, bytes: &[u8]) {
        const MAX_OSC7_LEN: usize = 4096;
        for &b in bytes {
            match self.state {
                Osc7State::Ground => {
                    if b == 0x1b {
                        self.state = Osc7State::Esc;
                    }
                }
                Osc7State::Esc => {
                    if b == b']' {
                        self.state = Osc7State::Osc;
                    } else if b == 0x1b {
                        self.state = Osc7State::Esc;
                    } else {
                        self.state = Osc7State::Ground;
                    }
                }
                Osc7State::Osc => {
                    if b == b'7' {
                        self.state = Osc7State::OscSaw7;
                    } else if b == 0x1b {
                        self.state = Osc7State::Esc;
                    } else {
                        self.state = Osc7State::Ground;
                    }
                }
                Osc7State::OscSaw7 => {
                    if b == b';' {
                        self.buf.clear();
                        self.state = Osc7State::Osc7Body;
                    } else if b == 0x1b {
                        self.state = Osc7State::Esc;
                    } else {
                        self.state = Osc7State::Ground;
                    }
                }
                Osc7State::Osc7Body => {
                    if b == 0x07 {
                        self.commit();
                        self.state = Osc7State::Ground;
                    } else if b == 0x1b {
                        self.state = Osc7State::Osc7Esc;
                    } else if self.buf.len() < MAX_OSC7_LEN {
                        self.buf.push(b);
                    }
                }
                Osc7State::Osc7Esc => {
                    if b == b'\\' {
                        self.commit();
                        self.state = Osc7State::Ground;
                    } else if b == 0x1b {
                        self.buf.clear();
                        self.state = Osc7State::Esc;
                    } else {
                        if self.buf.len() + 2 <= MAX_OSC7_LEN {
                            self.buf.push(0x1b);
                            self.buf.push(b);
                        }
                        self.state = Osc7State::Osc7Body;
                    }
                }
            }
        }
    }

    fn commit(&mut self) {
        if let Ok(s) = std::str::from_utf8(&self.buf) {
            self.pwd = s.to_owned();
        }
        self.buf.clear();
    }
}

/// Pure-Rust terminal state wrapper around `alacritty_terminal`.
pub struct VtTerminal {
    term: Term<VtEventListener>,
    processor: Processor,
    shared: Rc<RefCell<VtSharedState>>,
    osc7: Osc7Scanner,
    default_fg: RgbColor,
    default_bg: RgbColor,
    default_cursor: RgbColor,
    palette_16: [RgbColor; 16],
}

impl VtTerminal {
    pub fn new(cols: u16, rows: u16, max_scrollback: usize) -> Self {
        let shared = Rc::new(RefCell::new(VtSharedState::default()));
        let listener = VtEventListener {
            shared: Rc::clone(&shared),
        };
        let config = Config {
            scrolling_history: max_scrollback,
            ..Config::default()
        };
        let size = TermSize {
            columns: usize::from(cols.max(2)),
            screen_lines: usize::from(rows.max(1)),
        };
        let term = Term::new(config, &size, listener);

        Self {
            term,
            processor: Processor::new(),
            shared,
            osc7: Osc7Scanner::default(),
            default_fg: RgbColor {
                r: 0xCD,
                g: 0xD6,
                b: 0xF4,
            },
            default_bg: RgbColor {
                r: 0x1E,
                g: 0x1E,
                b: 0x2E,
            },
            default_cursor: RgbColor {
                r: 0xF5,
                g: 0xE0,
                b: 0xDC,
            },
            palette_16: default_ansi_palette(),
        }
    }

    pub fn set_theme(
        &mut self,
        fg: RgbColor,
        bg: RgbColor,
        cursor: RgbColor,
        palette_16: [RgbColor; 16],
    ) {
        self.default_fg = fg;
        self.default_bg = bg;
        self.default_cursor = cursor;
        self.palette_16 = palette_16;
    }

    pub fn colors(&self) -> PaletteColors {
        PaletteColors {
            foreground: self.default_fg,
            background: self.default_bg,
            cursor: self.default_cursor,
        }
    }

    pub fn on_pty_write<F: FnMut(&[u8]) + 'static>(&mut self, cb: F) {
        self.shared.borrow_mut().pty_writer = Some(Box::new(cb));
    }

    pub fn vt_write(&mut self, bytes: &[u8]) {
        self.osc7.feed(bytes);
        self.processor.advance(&mut self.term, bytes);
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let size = TermSize {
            columns: usize::from(cols.max(2)),
            screen_lines: usize::from(rows.max(1)),
        };
        self.term.resize(size);
    }

    pub fn cols(&self) -> u16 {
        self.term.columns() as u16
    }

    pub fn rows(&self) -> u16 {
        self.term.screen_lines() as u16
    }

    pub fn scrollback_rows(&self) -> usize {
        self.term.grid().history_size()
    }

    pub fn display_offset(&self) -> usize {
        self.term.grid().display_offset()
    }

    pub fn viewport_top_y(&self) -> u64 {
        self.scrollback_rows().saturating_sub(self.display_offset()) as u64
    }

    pub fn cursor_x(&self) -> u16 {
        self.term.grid().cursor.point.column.0 as u16
    }

    pub fn cursor_y(&self) -> u16 {
        self.term.grid().cursor.point.line.0.max(0) as u16
    }

    pub fn is_primary_screen(&self) -> bool {
        !self.term.mode().contains(TermMode::ALT_SCREEN)
    }

    pub fn bracketed_paste(&self) -> bool {
        self.term.mode().contains(TermMode::BRACKETED_PASTE)
    }

    pub fn app_cursor(&self) -> bool {
        self.term.mode().contains(TermMode::APP_CURSOR)
    }

    pub fn title(&self) -> String {
        self.shared.borrow().title.clone()
    }

    pub fn pwd(&self) -> &str {
        &self.osc7.pwd
    }

    pub fn scroll_viewport(&mut self, scroll: ScrollViewport) {
        let mapped = match scroll {
            #[cfg(test)]
            ScrollViewport::Top => Scroll::Top,
            ScrollViewport::Bottom => Scroll::Bottom,
            // Existing codebase convention: negative = older scrollback (up), positive = down.
            ScrollViewport::Delta(lines) => Scroll::Delta(-(lines as i32)),
        };
        self.term.scroll_display(mapped);
    }

    pub fn scroll_to_screen_y(&mut self, target_y: u64) {
        let history = self.scrollback_rows() as u64;
        let clamped_top = target_y.min(history);
        let desired_offset = (history - clamped_top) as usize;
        let cur_offset = self.display_offset();
        if desired_offset == cur_offset {
            return;
        }
        let delta = desired_offset as i32 - cur_offset as i32;
        self.term.scroll_display(Scroll::Delta(delta));
    }

    pub fn start_selection(
        &mut self,
        col: usize,
        viewport_row: usize,
        side_right: bool,
        click_count: u8,
    ) {
        let point = self.viewport_to_point(col, viewport_row);
        let side = if side_right { Side::Right } else { Side::Left };
        let ty = match click_count {
            2 => SelectionType::Semantic,
            3.. => SelectionType::Lines,
            _ => SelectionType::Simple,
        };
        self.term.selection = Some(Selection::new(ty, point, side));
    }

    pub fn update_selection(&mut self, col: usize, viewport_row: usize, side_right: bool) {
        let point = self.viewport_to_point(col, viewport_row);
        let side = if side_right { Side::Right } else { Side::Left };
        if let Some(sel) = self.term.selection.as_mut() {
            sel.update(point, side);
        }
    }

    pub fn clear_selection(&mut self) {
        self.term.selection = None;
    }

    pub fn select_all(&mut self) {
        let top_line = Line(-(self.scrollback_rows() as i32));
        let bottom_line = Line(self.term.screen_lines().saturating_sub(1) as i32);
        let max_col = Column(self.term.columns().saturating_sub(1));
        let mut sel = Selection::new(SelectionType::Simple, Point::new(top_line, Column(0)), Side::Left);
        sel.update(Point::new(bottom_line, max_col), Side::Right);
        self.term.selection = Some(sel);
    }

    pub fn selected_text(&self) -> Option<String> {
        self.term.selection_to_string().filter(|s| !s.is_empty())
    }

    pub fn selection_range(&self) -> Option<SelectionRange> {
        let range = self.term.renderable_content().selection?;
        Some(range)
    }

    pub fn cursor_viewport(&self) -> Option<(u16, u16, CursorVisualStyle)> {
        if !self.term.mode().contains(TermMode::SHOW_CURSOR) {
            return None;
        }
        let content = self.term.renderable_content();
        let shape = match content.cursor.shape {
            CursorShape::Hidden => return None,
            CursorShape::Block => CursorVisualStyle::Block,
            CursorShape::Underline => CursorVisualStyle::Underline,
            CursorShape::Beam => CursorVisualStyle::Bar,
            CursorShape::HollowBlock => CursorVisualStyle::BlockHollow,
        };
        let display_offset = self.display_offset() as i32;
        let vp_line = content.cursor.point.line.0 + display_offset;
        if vp_line < 0 || vp_line >= self.term.screen_lines() as i32 {
            return None;
        }
        let x = content.cursor.point.column.0 as u16;
        let y = vp_line as u16;
        Some((x, y, shape))
    }

    pub fn grid(&self) -> &Grid<Cell> {
        self.term.grid()
    }

    pub fn resolve_color(&self, color: Color, default_bg: RgbColor) -> RgbColor {
        match color {
            Color::Spec(rgb) => RgbColor {
                r: rgb.r,
                g: rgb.g,
                b: rgb.b,
            },
            Color::Indexed(idx) => self.resolve_indexed_color(idx),
            Color::Named(named) => self.resolve_named_color(named, default_bg),
        }
    }

    fn resolve_named_color(&self, named: NamedColor, default_bg: RgbColor) -> RgbColor {
        match named {
            NamedColor::Foreground | NamedColor::BrightForeground => self.default_fg,
            NamedColor::DimForeground => dim_rgb(self.default_fg),
            NamedColor::Background => default_bg,
            NamedColor::Cursor => self.default_cursor,
            NamedColor::Black => self.palette_16[0],
            NamedColor::Red => self.palette_16[1],
            NamedColor::Green => self.palette_16[2],
            NamedColor::Yellow => self.palette_16[3],
            NamedColor::Blue => self.palette_16[4],
            NamedColor::Magenta => self.palette_16[5],
            NamedColor::Cyan => self.palette_16[6],
            NamedColor::White => self.palette_16[7],
            NamedColor::BrightBlack => self.palette_16[8],
            NamedColor::BrightRed => self.palette_16[9],
            NamedColor::BrightGreen => self.palette_16[10],
            NamedColor::BrightYellow => self.palette_16[11],
            NamedColor::BrightBlue => self.palette_16[12],
            NamedColor::BrightMagenta => self.palette_16[13],
            NamedColor::BrightCyan => self.palette_16[14],
            NamedColor::BrightWhite => self.palette_16[15],
            NamedColor::DimBlack => dim_rgb(self.palette_16[0]),
            NamedColor::DimRed => dim_rgb(self.palette_16[1]),
            NamedColor::DimGreen => dim_rgb(self.palette_16[2]),
            NamedColor::DimYellow => dim_rgb(self.palette_16[3]),
            NamedColor::DimBlue => dim_rgb(self.palette_16[4]),
            NamedColor::DimMagenta => dim_rgb(self.palette_16[5]),
            NamedColor::DimCyan => dim_rgb(self.palette_16[6]),
            NamedColor::DimWhite => dim_rgb(self.palette_16[7]),
        }
    }

    fn resolve_indexed_color(&self, idx: u8) -> RgbColor {
        match idx {
            0..=15 => self.palette_16[usize::from(idx)],
            16..=231 => {
                let n = idx - 16;
                let r = n / 36;
                let g = (n % 36) / 6;
                let b = n % 6;
                let level = |v: u8| if v == 0 { 0 } else { 55 + 40 * v };
                RgbColor {
                    r: level(r),
                    g: level(g),
                    b: level(b),
                }
            }
            232..=255 => {
                let v = 8 + 10 * (idx - 232);
                RgbColor { r: v, g: v, b: v }
            }
        }
    }

    pub fn viewport_row_cells(&self, viewport_row: u16) -> Option<Vec<char>> {
        if viewport_row >= self.rows() {
            return None;
        }
        let cols = self.term.columns();
        let line = Line(i32::from(viewport_row) - self.display_offset() as i32);
        let row = &self.term.grid()[line];
        let mut out = Vec::with_capacity(cols);
        for col in 0..cols {
            let cell = &row[Column(col)];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            out.push(cell.c);
        }
        Some(out)
    }

    pub fn screen_row_chars(&self, screen_y: u64) -> Option<Vec<(u16, char)>> {
        let history = self.scrollback_rows() as u64;
        let total = history + u64::from(self.rows());
        if screen_y >= total {
            return None;
        }
        let line = Line(screen_y as i32 - history as i32);
        let cols = self.term.columns();
        let row = &self.term.grid()[line];
        let mut out = Vec::with_capacity(cols);
        for col in 0..cols {
            let cell = &row[Column(col)];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let ch = cell.c.to_lowercase().next().unwrap_or(cell.c);
            out.push((col as u16, ch));
        }
        Some(out)
    }

    pub fn active_line_text(&self, start_row: u16, end_row: u16, cursor_x: u16, cursor_y: u16) -> (String, usize) {
        let cols = self.term.columns();
        let grid = self.term.grid();
        let mut chars: Vec<char> = Vec::with_capacity((usize::from(end_row - start_row) + 1) * cols);
        let mut cursor_char_idx: Option<usize> = None;
        let mut last_non_space = 0usize;

        for y in start_row..=end_row {
            let line = Line(i32::from(y));
            if y >= self.rows() {
                break;
            }
            let row = &grid[line];
            for x in 0..cols {
                let cell = &row[Column(x)];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                if y == cursor_y && x as u16 == cursor_x {
                    cursor_char_idx = Some(chars.len());
                }
                chars.push(cell.c);
                if cell.c != ' ' {
                    last_non_space = chars.len();
                }
                if let Some(extra) = cell.zerowidth() {
                    for &zw in extra {
                        chars.push(zw);
                        last_non_space = chars.len();
                    }
                }
            }
        }

        let cursor_chars = cursor_char_idx.unwrap_or(chars.len());
        let keep_len = last_non_space.max(cursor_chars).min(chars.len());
        let text: String = chars[..keep_len].iter().collect();
        (text, cursor_chars.min(keep_len))
    }

    /// Capture up to `max_bytes` of the most recent terminal output (scrollback + active screen),
    /// trimmed of trailing empty lines and truncated on a clean UTF-8 line boundary.
    pub fn snapshot_tail_text(&self, max_bytes: usize) -> String {
        if max_bytes == 0 {
            return String::new();
        }
        let history = self.scrollback_rows();
        let total = history + usize::from(self.rows());
        let cols = self.term.columns();
        let grid = self.term.grid();
        let mut lines: Vec<String> = Vec::with_capacity(total);

        for screen_y in 0..total {
            let line = Line(screen_y as i32 - history as i32);
            let row = &grid[line];
            let mut s = String::with_capacity(cols);
            for col in 0..cols {
                let cell = &row[Column(col)];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                s.push(cell.c);
                if let Some(extra) = cell.zerowidth() {
                    for &zw in extra {
                        s.push(zw);
                    }
                }
            }
            let trimmed_len = s.trim_end_matches(' ').len();
            s.truncate(trimmed_len);
            lines.push(s);
        }

        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        if lines.is_empty() {
            return String::new();
        }

        let joined = lines.join("\r\n");
        truncate_tail_utf8(&joined, max_bytes)
    }

    fn viewport_to_point(&self, col: usize, viewport_row: usize) -> Point {
        let max_col = self.term.columns().saturating_sub(1);
        let max_row = self.term.screen_lines().saturating_sub(1);
        let clamped_col = col.min(max_col);
        let clamped_row = viewport_row.min(max_row);
        let line = Line(clamped_row as i32 - self.display_offset() as i32);
        Point::new(line, Column(clamped_col))
    }
}

pub fn truncate_tail_utf8(text: &str, max_bytes: usize) -> String {
    if max_bytes == 0 || text.is_empty() {
        return String::new();
    }
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let mut start = text.len() - max_bytes;
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    // If we landed mid-line, advance to the start of the next complete line when possible.
    if start > 0
        && text.as_bytes()[start - 1] != b'\n'
        && let Some(rel_nl) = text[start..].find('\n')
        && start + rel_nl + 1 < text.len()
    {
        start += rel_nl + 1;
    }
    text[start..].to_owned()
}

fn dim_rgb(c: RgbColor) -> RgbColor {
    RgbColor {
        r: c.r / 2,
        g: c.g / 2,
        b: c.b / 2,
    }
}

fn default_ansi_palette() -> [RgbColor; 16] {
    [
        RgbColor { r: 0x45, g: 0x47, b: 0x5A },
        RgbColor { r: 0xF3, g: 0x8B, b: 0xA8 },
        RgbColor { r: 0xA6, g: 0xE3, b: 0xA1 },
        RgbColor { r: 0xF9, g: 0xE2, b: 0xAF },
        RgbColor { r: 0x89, g: 0xB4, b: 0xFA },
        RgbColor { r: 0xF5, g: 0xC2, b: 0xE7 },
        RgbColor { r: 0x94, g: 0xE2, b: 0xD5 },
        RgbColor { r: 0xBA, g: 0xC2, b: 0xDE },
        RgbColor { r: 0x58, g: 0x5B, b: 0x70 },
        RgbColor { r: 0xF3, g: 0x8B, b: 0xA8 },
        RgbColor { r: 0xA6, g: 0xE3, b: 0xA1 },
        RgbColor { r: 0xF9, g: 0xE2, b: 0xAF },
        RgbColor { r: 0x89, g: 0xB4, b: 0xFA },
        RgbColor { r: 0xF5, g: 0xC2, b: 0xE7 },
        RgbColor { r: 0x94, g: 0xE2, b: 0xD5 },
        RgbColor { r: 0xA6, g: 0xAD, b: 0xC8 },
    ]
}
