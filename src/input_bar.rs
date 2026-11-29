use vizia::prelude::*;
use vizia::vg;

use crate::TerminalEvent;
use crate::config;
use crate::fonts::MonoFonts;

pub(crate) enum PromptEvent {
    SetPrompt(String),
}

pub(crate) enum InputBarEvent {
    SyncCompletedLine { text: String, cursor_chars: usize },
    SetCompletionOpen(bool),
    SetSearchOpen(bool),
    SetFontSize(f32),
    SetRunning(bool),
    Focus,
    AnimTick,
}

/// Format a local filesystem path into the shortened prompt display string.
pub fn format_prompt_from_path(path: &std::path::Path) -> String {
    let home = current_home_dir();
    format_prompt_with_home(&path.to_string_lossy(), home.as_deref())
}

/// Parse an OSC 7 `file://host/path` value into the shortened current directory path.
pub fn format_prompt_from_pwd(osc7_pwd: &str) -> Option<String> {
    let trimmed = osc7_pwd.trim();
    if trimmed.is_empty() {
        return None;
    }

    let raw_path = if let Some(rest) = trimmed.strip_prefix("file://") {
        let slash = rest.find('/')?;
        percent_decode(&rest[slash..])
    } else {
        percent_decode(trimmed)
    };

    let home = current_home_dir();
    Some(format_prompt_with_home(&raw_path, home.as_deref()))
}

fn format_prompt_with_home(raw_path: &str, home: Option<&str>) -> String {
    shorten_home_path(raw_path, home)
}

fn current_home_dir() -> Option<String> {
    std::env::var("HOME")
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var("USERPROFILE").ok().filter(|v| !v.is_empty()))
}

fn shorten_home_path(raw_path: &str, home: Option<&str>) -> String {
    let norm_path = normalize_path(raw_path);
    if let Some(home_dir) = home {
        let norm_home = normalize_path(home_dir);
        let norm_home = norm_home.trim_end_matches('/');
        if !norm_home.is_empty() && path_starts_with(&norm_path, norm_home) {
            let suffix = &norm_path[norm_home.len()..];
            if suffix.is_empty() {
                return "~".to_owned();
            }
            if suffix.starts_with('/') {
                return format!("~{suffix}");
            }
        }
    }
    norm_path
}

fn normalize_path(path: &str) -> String {
    let replaced = path.replace('\\', "/");
    let bytes = replaced.as_bytes();
    if bytes.len() >= 2 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() {
        let drive = (bytes[1] as char).to_ascii_uppercase();
        if bytes.len() == 2 {
            return format!("{drive}:/");
        }
        if bytes[2] == b'/' {
            return format!("{drive}:{}", &replaced[2..]);
        }
    }
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let drive = (bytes[0] as char).to_ascii_uppercase();
        return format!("{drive}{}", &replaced[1..]);
    }
    replaced
}

fn path_starts_with(path: &str, prefix: &str) -> bool {
    if cfg!(windows) {
        path.to_ascii_lowercase()
            .starts_with(&prefix.to_ascii_lowercase())
    } else {
        path.starts_with(prefix)
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Horizontal divider row with the current shell prompt flushed right on the same line.
pub struct PromptDividerView {
    prompt: String,
    fonts: MonoFonts,
    base_font_size: f32,
}

impl PromptDividerView {
    pub fn new(cx: &mut Context, initial_prompt: String) -> Handle<'_, Self> {
        Self {
            prompt: initial_prompt,
            fonts: MonoFonts::load(),
            base_font_size: 13.0,
        }
        .build(cx, |_| {})
        .width(Stretch(1.0))
        .height(Pixels(22.0))
    }
}

impl View for PromptDividerView {
    fn element(&self) -> Option<&'static str> {
        Some("prompt-divider")
    }

    fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
        event.map(|prompt_event, _| match prompt_event {
            PromptEvent::SetPrompt(text) => {
                if self.prompt != *text {
                    self.prompt = text.clone();
                    cx.needs_redraw();
                }
            }
        });
    }

    fn draw(&self, cx: &mut DrawContext, canvas: &Canvas) {
        self.draw_into(canvas, cx.bounds(), cx.scale_factor().max(1.0));
    }
}

impl PromptDividerView {
    #[cfg(test)]
    pub(crate) fn new_for_render(prompt: String) -> Self {
        Self {
            prompt,
            fonts: MonoFonts::load(),
            base_font_size: 13.0,
        }
    }

    pub(crate) fn draw_into(&self, canvas: &Canvas, bounds: BoundingBox, scale: f32) {
        if bounds.w <= 0.0 || bounds.h <= 0.0 {
            return;
        }

        let size_px = self.base_font_size * scale;
        let (regular, _, _, _, _, cell_h, baseline) = self.fonts.fonts_for_size(size_px);

        canvas.save();
        let full_rect = vg::Rect::from_xywh(bounds.x, bounds.y, bounds.w, bounds.h);
        canvas.clip_rect(full_rect, None, Some(false));

        let mid_y = bounds.y + bounds.h * 0.5;
        let mut paint = vg::Paint::default();
        paint.set_anti_alias(true);
        paint.set_style(vg::PaintStyle::Fill);

        // Top half matches the terminal output area; bottom half matches the input bar.
        paint.set_color(vg::Color::from_rgb(0x1E, 0x1E, 0x2E));
        canvas.draw_rect(
            vg::Rect::from_xywh(bounds.x, bounds.y, bounds.w, bounds.h * 0.5),
            &paint,
        );
        paint.set_color(vg::Color::from_rgb(0x18, 0x18, 0x25));
        canvas.draw_rect(
            vg::Rect::from_xywh(bounds.x, mid_y, bounds.w, bounds.h * 0.5),
            &paint,
        );

        let pad_x = 12.0 * scale;
        let gap = 8.0 * scale;
        let prompt_w = regular.measure_str(&self.prompt, None).0;
        let prompt_x = (bounds.x + bounds.w - pad_x - prompt_w).max(bounds.x + pad_x);
        let text_y = mid_y - cell_h * 0.5 + baseline;

        let line_end_x = (prompt_x - gap).max(bounds.x);
        if line_end_x > bounds.x {
            paint.set_style(vg::PaintStyle::Stroke);
            paint.set_stroke_width((1.0 * scale).max(1.0));
            paint.set_color(vg::Color::from_rgb(0x45, 0x47, 0x5A));
            canvas.draw_line((bounds.x, mid_y), (line_end_x, mid_y), &paint);
        }

        paint.set_style(vg::PaintStyle::Fill);
        paint.set_color(vg::Color::from_rgb(0xA6, 0xE3, 0xA1));
        canvas.draw_str(&self.prompt, (prompt_x, text_y), &regular, &paint);

        canvas.restore();
    }
}

/// UTF-8 safe single-line command buffer with history navigation and text selection.
pub struct InputBuffer {
    text: String,
    cursor: usize,
    selection_anchor: Option<usize>,
    history: Vec<String>,
    history_idx: Option<usize>,
    draft: String,
}

impl InputBuffer {
    pub fn new() -> Self {
        Self {
            text: String::new(),
            cursor: 0,
            selection_anchor: None,
            history: Vec::new(),
            history_idx: None,
            draft: String::new(),
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn selection_range(&self) -> Option<(usize, usize)> {
        let anchor = self.selection_anchor?;
        (anchor != self.cursor).then(|| (anchor.min(self.cursor), anchor.max(self.cursor)))
    }

    pub fn selected_text(&self) -> Option<&str> {
        let (start, end) = self.selection_range()?;
        self.text.get(start..end)
    }

    pub fn clear_selection(&mut self) {
        self.selection_anchor = None;
    }

    pub fn select_all(&mut self) {
        if self.text.is_empty() {
            self.selection_anchor = None;
            self.cursor = 0;
        } else {
            self.selection_anchor = Some(0);
            self.cursor = self.text.len();
        }
    }

    pub fn set_cursor_byte(&mut self, byte_pos: usize, extend_selection: bool) {
        let clamped = self.clamp_char_boundary(byte_pos);
        if extend_selection {
            self.selection_anchor.get_or_insert(self.cursor);
            self.cursor = clamped;
            if self.selection_anchor == Some(self.cursor) {
                self.selection_anchor = None;
            }
        } else {
            self.cursor = clamped;
            self.selection_anchor = None;
        }
    }

    pub fn select_word_at(&mut self, byte_pos: usize) {
        if self.text.is_empty() {
            self.cursor = 0;
            self.selection_anchor = None;
            return;
        }
        let mut idx = self.clamp_char_boundary(byte_pos);
        if idx >= self.text.len() {
            idx = self.prev_char_boundary(self.text.len());
        }
        let Some(ch) = self.text[idx..].chars().next() else {
            return;
        };
        let kind = classify_input_char(ch);

        let mut start = idx;
        while start > 0 {
            let prev = self.prev_char_boundary(start);
            if self.text[prev..start]
                .chars()
                .next()
                .is_some_and(|c| classify_input_char(c) == kind)
            {
                start = prev;
            } else {
                break;
            }
        }

        let mut end = self.next_char_boundary(idx);
        while end < self.text.len() {
            let next = self.next_char_boundary(end);
            if self.text[end..next]
                .chars()
                .next()
                .is_some_and(|c| classify_input_char(c) == kind)
            {
                end = next;
            } else {
                break;
            }
        }

        self.selection_anchor = (start != end).then_some(start);
        self.cursor = end;
    }

    pub fn delete_selection(&mut self) -> bool {
        let Some((start, end)) = self.selection_range() else {
            return false;
        };
        self.history_idx = None;
        self.text.drain(start..end);
        self.cursor = start;
        self.selection_anchor = None;
        true
    }

    pub fn cut_selection(&mut self) -> Option<String> {
        let cut = self.selected_text().map(str::to_owned)?;
        self.delete_selection();
        Some(cut)
    }

    pub fn insert_char(&mut self, ch: char) {
        self.delete_selection();
        self.history_idx = None;
        self.text.insert(self.cursor, ch);
        self.cursor += ch.len_utf8();
    }

    pub fn insert_str(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        let sanitized: String = s
            .chars()
            .map(|ch| match ch {
                '\r' | '\n' => ' ',
                other => other,
            })
            .filter(|ch| !ch.is_control())
            .collect();
        if sanitized.is_empty() {
            return;
        }
        self.delete_selection();
        self.history_idx = None;
        self.text.insert_str(self.cursor, &sanitized);
        self.cursor += sanitized.len();
    }

    pub fn backspace(&mut self) {
        if self.delete_selection() {
            return;
        }
        if self.cursor == 0 {
            return;
        }
        self.history_idx = None;
        let prev = self.prev_char_boundary(self.cursor);
        self.text.drain(prev..self.cursor);
        self.cursor = prev;
    }

    pub fn delete(&mut self) {
        if self.delete_selection() {
            return;
        }
        if self.cursor >= self.text.len() {
            return;
        }
        self.history_idx = None;
        let next = self.next_char_boundary(self.cursor);
        self.text.drain(self.cursor..next);
    }

    pub fn move_left(&mut self) {
        if let Some((start, _)) = self.selection_range() {
            self.cursor = start;
            self.clear_selection();
            return;
        }
        self.clear_selection();
        if self.cursor > 0 {
            self.cursor = self.prev_char_boundary(self.cursor);
        }
    }

    pub fn move_right(&mut self) {
        if let Some((_, end)) = self.selection_range() {
            self.cursor = end;
            self.clear_selection();
            return;
        }
        self.clear_selection();
        if self.cursor < self.text.len() {
            self.cursor = self.next_char_boundary(self.cursor);
        }
    }

    pub fn move_home(&mut self) {
        self.cursor = 0;
        self.clear_selection();
    }

    pub fn move_end(&mut self) {
        self.cursor = self.text.len();
        self.clear_selection();
    }

    pub fn select_left(&mut self) {
        let target = if self.cursor > 0 {
            self.prev_char_boundary(self.cursor)
        } else {
            self.cursor
        };
        self.set_cursor_byte(target, true);
    }

    pub fn select_right(&mut self) {
        let target = if self.cursor < self.text.len() {
            self.next_char_boundary(self.cursor)
        } else {
            self.cursor
        };
        self.set_cursor_byte(target, true);
    }

    pub fn select_home(&mut self) {
        self.set_cursor_byte(0, true);
    }

    pub fn select_end(&mut self) {
        self.set_cursor_byte(self.text.len(), true);
    }

    pub fn move_word_left(&mut self, extend_selection: bool) {
        let mut pos = self.cursor;
        while pos > 0 {
            let prev = self.prev_char_boundary(pos);
            if self.text[prev..pos].chars().all(char::is_whitespace) {
                pos = prev;
            } else {
                break;
            }
        }
        while pos > 0 {
            let prev = self.prev_char_boundary(pos);
            if self.text[prev..pos].chars().all(|c| !c.is_whitespace()) {
                pos = prev;
            } else {
                break;
            }
        }
        self.set_cursor_byte(pos, extend_selection);
    }

    pub fn move_word_right(&mut self, extend_selection: bool) {
        let mut pos = self.cursor;
        while pos < self.text.len() {
            let next = self.next_char_boundary(pos);
            if self.text[pos..next].chars().all(char::is_whitespace) {
                pos = next;
            } else {
                break;
            }
        }
        while pos < self.text.len() {
            let next = self.next_char_boundary(pos);
            if self.text[pos..next].chars().all(|c| !c.is_whitespace()) {
                pos = next;
            } else {
                break;
            }
        }
        self.set_cursor_byte(pos, extend_selection);
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.clear_selection();
        self.history_idx = None;
    }

    pub fn clear_before_cursor(&mut self) {
        self.clear_selection();
        if self.cursor == 0 {
            return;
        }
        self.history_idx = None;
        self.text.drain(..self.cursor);
        self.cursor = 0;
    }

    pub fn clear_after_cursor(&mut self) {
        self.clear_selection();
        if self.cursor >= self.text.len() {
            return;
        }
        self.history_idx = None;
        self.text.truncate(self.cursor);
    }

    pub fn delete_prev_word(&mut self) {
        self.clear_selection();
        if self.cursor == 0 {
            return;
        }
        self.history_idx = None;
        let mut pos = self.cursor;
        while pos > 0 {
            let prev = self.prev_char_boundary(pos);
            if self.text[prev..pos].chars().all(char::is_whitespace) {
                pos = prev;
            } else {
                break;
            }
        }
        while pos > 0 {
            let prev = self.prev_char_boundary(pos);
            if self.text[prev..pos].chars().all(|c| !c.is_whitespace()) {
                pos = prev;
            } else {
                break;
            }
        }
        self.text.drain(pos..self.cursor);
        self.cursor = pos;
    }

    pub fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        let next_idx = match self.history_idx {
            None => {
                self.draft = self.text.clone();
                self.history.len() - 1
            }
            Some(0) => 0,
            Some(idx) => idx - 1,
        };
        self.history_idx = Some(next_idx);
        self.text = self.history[next_idx].clone();
        self.cursor = self.text.len();
        self.clear_selection();
    }

    pub fn history_next(&mut self) {
        let Some(idx) = self.history_idx else {
            return;
        };
        if idx + 1 < self.history.len() {
            let next_idx = idx + 1;
            self.history_idx = Some(next_idx);
            self.text = self.history[next_idx].clone();
        } else {
            self.history_idx = None;
            self.text = std::mem::take(&mut self.draft);
        }
        self.cursor = self.text.len();
        self.clear_selection();
    }

    pub fn submit(&mut self) -> String {
        let submitted = std::mem::take(&mut self.text);
        if !submitted.trim().is_empty()
            && self.history.last().map(String::as_str) != Some(submitted.as_str())
        {
            self.history.push(submitted.clone());
        }
        self.cursor = 0;
        self.clear_selection();
        self.history_idx = None;
        self.draft.clear();
        submitted
    }

    pub fn set_text_and_cursor_chars(&mut self, text: String, cursor_chars: usize) {
        self.text = text;
        self.cursor = self
            .text
            .char_indices()
            .nth(cursor_chars)
            .map(|(byte_idx, _)| byte_idx)
            .unwrap_or(self.text.len());
        self.clear_selection();
        self.history_idx = None;
    }

    fn clamp_char_boundary(&self, byte_pos: usize) -> usize {
        let mut pos = byte_pos.min(self.text.len());
        while pos > 0 && !self.text.is_char_boundary(pos) {
            pos -= 1;
        }
        pos
    }

    fn prev_char_boundary(&self, idx: usize) -> usize {
        let mut pos = idx.saturating_sub(1);
        while pos > 0 && !self.text.is_char_boundary(pos) {
            pos -= 1;
        }
        pos
    }

    fn next_char_boundary(&self, idx: usize) -> usize {
        let mut pos = (idx + 1).min(self.text.len());
        while pos < self.text.len() && !self.text.is_char_boundary(pos) {
            pos += 1;
        }
        pos
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InputCharKind {
    Word,
    Whitespace,
    Punct,
}

fn classify_input_char(ch: char) -> InputCharKind {
    if ch.is_whitespace() {
        InputCharKind::Whitespace
    } else if ch.is_alphanumeric() || matches!(ch, '_' | '-' | '/' | '.' | ':') {
        InputCharKind::Word
    } else {
        InputCharKind::Punct
    }
}

/// Sticky bottom command input bar that forwards submitted commands to `TerminalView`.
pub struct TerminalInputView {
    output_entity: Entity,
    buffer: InputBuffer,
    fonts: MonoFonts,
    base_font_size: f32,
    focused: bool,
    dragging: bool,
    completion_open: bool,
    search_open: bool,
    running: bool,
    running_since: Option<std::time::Instant>,
    anim_timer: Timer,
}

impl TerminalInputView {
    pub fn new(cx: &mut Context, output_entity: Entity, font_size: f32) -> Handle<'_, Self> {
        let anim_timer = cx.add_timer(
            std::time::Duration::from_millis(33),
            None,
            |cx, action| {
                if matches!(action, TimerAction::Tick(_)) {
                    cx.emit(InputBarEvent::AnimTick);
                }
            },
        );
        Self {
            output_entity,
            buffer: InputBuffer::new(),
            fonts: MonoFonts::load(),
            base_font_size: config::clamp_font_size(font_size),
            focused: true,
            dragging: false,
            completion_open: false,
            search_open: false,
            running: false,
            running_since: None,
            anim_timer,
        }
        .build(cx, |cx| {
            cx.focus();
            cx.add_listener(|view: &mut TerminalInputView, cx, event| {
                event.map(|window_event, meta| {
                    if matches!(window_event, WindowEvent::KeyDown(Code::Tab, _))
                        && cx.focused() == cx.current()
                    {
                        view.handle_tab(cx);
                        meta.consume();
                    }
                });
            });
        })
        .width(Stretch(1.0))
        .height(Pixels(42.0))
        .focusable(true)
    }

    fn byte_index_for_mouse(&self, bounds: BoundingBox, scale: f32, mx: f32) -> usize {
        let (regular, _, _, text_x, _, scroll_x) = input_bar_text_metrics(
            bounds,
            scale,
            &self.fonts,
            self.base_font_size,
            &self.buffer,
            self.running,
        );
        byte_index_at_x(self.buffer.text(), &regular, mx - text_x + scroll_x)
    }

    fn send_to_pty(&self, cx: &mut EventContext, bytes: Vec<u8>) {
        cx.emit_to(self.output_entity, TerminalEvent::SendInput(bytes));
    }

    fn dismiss_completion(&mut self, cx: &mut EventContext) {
        if self.completion_open {
            self.completion_open = false;
            cx.emit_to(self.output_entity, TerminalEvent::PopupCancel);
        }
    }

    fn handle_tab(&self, cx: &mut EventContext) {
        let mods = *cx.modifiers();
        if mods.ctrl() {
            if mods.shift() {
                cx.emit_to(self.output_entity, TerminalEvent::PrevTab);
            } else {
                cx.emit_to(self.output_entity, TerminalEvent::NextTab);
            }
            return;
        }
        if self.completion_open {
            if mods.shift() {
                cx.emit_to(self.output_entity, TerminalEvent::PopupMoveUp);
            } else {
                cx.emit_to(self.output_entity, TerminalEvent::PopupMoveDown);
            }
            return;
        }
        cx.emit_to(
            self.output_entity,
            TerminalEvent::CompleteInput {
                text: self.buffer.text().to_owned(),
                cursor: self.buffer.cursor(),
            },
        );
    }
}

impl View for TerminalInputView {
    fn element(&self) -> Option<&'static str> {
        Some("terminal-input")
    }

    fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
        event.map(|bar_event, _| match bar_event {
            InputBarEvent::SyncCompletedLine { text, cursor_chars } => {
                self.buffer
                    .set_text_and_cursor_chars(text.clone(), *cursor_chars);
                cx.needs_redraw();
            }
            InputBarEvent::SetCompletionOpen(open) => {
                self.completion_open = *open;
                cx.needs_redraw();
            }
            InputBarEvent::SetSearchOpen(open) => {
                self.search_open = *open;
                if *open {
                    cx.focus();
                    self.focused = true;
                }
                cx.needs_redraw();
            }
            InputBarEvent::SetFontSize(size) => {
                self.base_font_size = config::clamp_font_size(*size);
                cx.needs_redraw();
            }
            InputBarEvent::SetRunning(is_running) => {
                if *is_running && !self.running {
                    self.running = true;
                    self.running_since = Some(std::time::Instant::now());
                    if !cx.timer_is_running(self.anim_timer) {
                        cx.start_timer(self.anim_timer);
                    }
                    cx.needs_redraw();
                } else if !*is_running && self.running {
                    self.running = false;
                    self.running_since = None;
                    if cx.timer_is_running(self.anim_timer) {
                        cx.stop_timer(self.anim_timer);
                    }
                    cx.needs_redraw();
                }
            }
            InputBarEvent::AnimTick => {
                if self.running {
                    cx.needs_redraw();
                }
            }
            InputBarEvent::Focus => {
                cx.focus();
                self.focused = true;
                cx.needs_redraw();
            }
        });

        event.map(|window_event, _| match window_event {
            WindowEvent::FocusIn => {
                self.focused = true;
                cx.needs_redraw();
            }
            WindowEvent::FocusOut => {
                self.focused = false;
                if self.dragging {
                    self.dragging = false;
                    cx.release();
                }
                self.dismiss_completion(cx);
                cx.needs_redraw();
            }
            WindowEvent::MouseDown(button) => {
                cx.focus();
                self.focused = true;
                if *button == MouseButton::Left && !self.search_open {
                    self.dismiss_completion(cx);
                    let idx = self.byte_index_for_mouse(
                        cx.bounds(),
                        cx.scale_factor().max(1.0),
                        cx.mouse().cursor_x,
                    );
                    self.buffer.set_cursor_byte(idx, cx.modifiers().shift());
                    self.dragging = true;
                    cx.capture();
                }
                cx.needs_redraw();
            }
            WindowEvent::MouseMove(mx, _) => {
                if self.dragging {
                    let idx = self.byte_index_for_mouse(
                        cx.bounds(),
                        cx.scale_factor().max(1.0),
                        *mx,
                    );
                    self.buffer.set_cursor_byte(idx, true);
                    cx.needs_redraw();
                }
            }
            WindowEvent::MouseUp(button) => {
                if *button == MouseButton::Left && self.dragging {
                    self.dragging = false;
                    cx.release();
                    cx.needs_redraw();
                }
            }
            WindowEvent::MouseDoubleClick(button) => {
                if *button == MouseButton::Left && !self.search_open {
                    cx.focus();
                    self.focused = true;
                    self.dismiss_completion(cx);
                    let idx = self.byte_index_for_mouse(
                        cx.bounds(),
                        cx.scale_factor().max(1.0),
                        cx.mouse().cursor_x,
                    );
                    self.buffer.select_word_at(idx);
                    self.dragging = false;
                    cx.release();
                    cx.needs_redraw();
                }
            }
            WindowEvent::MouseTripleClick(button) => {
                if *button == MouseButton::Left && !self.search_open {
                    cx.focus();
                    self.focused = true;
                    self.dismiss_completion(cx);
                    self.buffer.select_all();
                    self.dragging = false;
                    cx.release();
                    cx.needs_redraw();
                }
            }
            WindowEvent::CharInput(ch) => {
                let mods = *cx.modifiers();
                if !ch.is_control() && !mods.ctrl() && !mods.alt() && !mods.logo() {
                    if self.search_open {
                        cx.emit_to(self.output_entity, TerminalEvent::SearchChar(*ch));
                        return;
                    }
                    self.dismiss_completion(cx);
                    self.buffer.insert_char(*ch);
                    cx.needs_redraw();
                }
            }
            WindowEvent::ImeCommit(text) => {
                if !text.is_empty() {
                    if self.search_open {
                        cx.emit_to(self.output_entity, TerminalEvent::SearchPaste(text.clone()));
                        return;
                    }
                    self.dismiss_completion(cx);
                    self.buffer.insert_str(text);
                    cx.needs_redraw();
                }
            }
            WindowEvent::KeyDown(code, _) => {
                let mods = *cx.modifiers();

                if self.search_open {
                    let is_paste = (mods.ctrl() && *code == Code::KeyV)
                        || (cfg!(target_os = "macos") && mods.logo() && *code == Code::KeyV);
                    if is_paste {
                        if let Ok(text) = cx.get_clipboard() {
                            cx.emit_to(self.output_entity, TerminalEvent::SearchPaste(text));
                        }
                        return;
                    }
                    if mods.ctrl() && *code == Code::KeyF {
                        cx.emit_to(self.output_entity, TerminalEvent::CloseSearch);
                        return;
                    }
                    if !mods.ctrl() && !mods.alt() && !mods.logo() {
                        match code {
                            Code::Escape => {
                                cx.emit_to(self.output_entity, TerminalEvent::CloseSearch);
                                return;
                            }
                            Code::Backspace => {
                                cx.emit_to(self.output_entity, TerminalEvent::SearchBackspace);
                                return;
                            }
                            Code::Enter | Code::NumpadEnter => {
                                if mods.shift() {
                                    cx.emit_to(self.output_entity, TerminalEvent::SearchPrev);
                                } else {
                                    cx.emit_to(self.output_entity, TerminalEvent::SearchNext);
                                }
                                return;
                            }
                            Code::ArrowUp => {
                                cx.emit_to(self.output_entity, TerminalEvent::SearchPrev);
                                return;
                            }
                            Code::ArrowDown => {
                                cx.emit_to(self.output_entity, TerminalEvent::SearchNext);
                                return;
                            }
                            _ => return,
                        }
                    }
                    return;
                }

                if self.completion_open && !mods.ctrl() && !mods.alt() && !mods.logo() {
                    match code {
                        Code::ArrowUp => {
                            cx.emit_to(self.output_entity, TerminalEvent::PopupMoveUp);
                            return;
                        }
                        Code::ArrowDown => {
                            cx.emit_to(self.output_entity, TerminalEvent::PopupMoveDown);
                            return;
                        }
                        Code::Enter | Code::NumpadEnter => {
                            self.completion_open = false;
                            cx.emit_to(self.output_entity, TerminalEvent::PopupAccept);
                            return;
                        }
                        Code::Escape => {
                            self.dismiss_completion(cx);
                            return;
                        }
                        _ => {}
                    }
                }

                let is_copy_shift = (mods.ctrl() && mods.shift() && *code == Code::KeyC)
                    || (cfg!(target_os = "macos") && mods.logo() && *code == Code::KeyC);
                if is_copy_shift {
                    if let Some(sel) = self.buffer.selected_text() {
                        let _ = cx.set_clipboard(sel.to_owned());
                    } else {
                        cx.emit_to(self.output_entity, TerminalEvent::CopySelection);
                    }
                    return;
                }

                let is_cut = (mods.ctrl() && !mods.shift() && *code == Code::KeyX)
                    || (cfg!(target_os = "macos") && mods.logo() && *code == Code::KeyX);
                if is_cut {
                    if let Some(cut) = self.buffer.cut_selection() {
                        let _ = cx.set_clipboard(cut);
                        cx.needs_redraw();
                    }
                    return;
                }

                let is_select_all = (mods.ctrl() && mods.shift() && *code == Code::KeyA)
                    || (cfg!(target_os = "macos") && mods.logo() && *code == Code::KeyA);
                if is_select_all {
                    self.dismiss_completion(cx);
                    self.buffer.select_all();
                    cx.needs_redraw();
                    return;
                }

                let is_paste = (mods.ctrl() && *code == Code::KeyV)
                    || (cfg!(target_os = "macos") && mods.logo() && *code == Code::KeyV);
                if is_paste {
                    if let Ok(text) = cx.get_clipboard() {
                        self.dismiss_completion(cx);
                        self.buffer.insert_str(&text);
                        cx.needs_redraw();
                    }
                    return;
                }

                if mods.ctrl() {
                    if !mods.alt() && !mods.logo() {
                        match code {
                            Code::Equal | Code::NumpadAdd => {
                                cx.emit_to(
                                    self.output_entity,
                                    TerminalEvent::AdjustFontSize(config::FONT_SIZE_STEP),
                                );
                                return;
                            }
                            Code::Minus | Code::NumpadSubtract => {
                                cx.emit_to(
                                    self.output_entity,
                                    TerminalEvent::AdjustFontSize(-config::FONT_SIZE_STEP),
                                );
                                return;
                            }
                            Code::Digit0 | Code::Numpad0 => {
                                cx.emit_to(self.output_entity, TerminalEvent::ResetFontSize);
                                return;
                            }
                            _ => {}
                        }
                    }
                    if *code == Code::KeyF {
                        self.dismiss_completion(cx);
                        cx.emit_to(self.output_entity, TerminalEvent::OpenSearch);
                        return;
                    }
                    if *code == Code::KeyH {
                        cx.emit_to(self.output_entity, TerminalEvent::OpenHistory);
                        return;
                    }
                    if *code == Code::KeyT {
                        self.dismiss_completion(cx);
                        cx.emit_to(self.output_entity, TerminalEvent::NewTab);
                        return;
                    }
                    if mods.shift() && *code == Code::KeyW {
                        self.dismiss_completion(cx);
                        cx.emit_to(self.output_entity, TerminalEvent::CloseActiveTab);
                        return;
                    }
                    if let Some(tab_idx) = digit_to_tab_index(*code) {
                        self.dismiss_completion(cx);
                        cx.emit_to(self.output_entity, TerminalEvent::SelectTab(tab_idx));
                        return;
                    }
                    self.dismiss_completion(cx);
                    match code {
                        Code::KeyA => {
                            self.buffer.move_home();
                            cx.needs_redraw();
                        }
                        Code::KeyE => {
                            self.buffer.move_end();
                            cx.needs_redraw();
                        }
                        Code::KeyU => {
                            self.buffer.clear_before_cursor();
                            cx.needs_redraw();
                        }
                        Code::KeyK => {
                            self.buffer.clear_after_cursor();
                            cx.needs_redraw();
                        }
                        Code::KeyW => {
                            self.buffer.delete_prev_word();
                            cx.needs_redraw();
                        }
                        Code::ArrowLeft => {
                            self.buffer.move_word_left(mods.shift());
                            cx.needs_redraw();
                        }
                        Code::ArrowRight => {
                            self.buffer.move_word_right(mods.shift());
                            cx.needs_redraw();
                        }
                        Code::KeyC => {
                            if let Some(sel) = self.buffer.selected_text() {
                                let _ = cx.set_clipboard(sel.to_owned());
                            } else if !self.buffer.is_empty() {
                                self.buffer.clear();
                                cx.needs_redraw();
                            } else {
                                self.send_to_pty(cx, vec![0x03]);
                            }
                        }
                        Code::KeyD => {
                            if self.buffer.is_empty() {
                                self.send_to_pty(cx, vec![0x04]);
                            }
                        }
                        Code::KeyL => {
                            self.send_to_pty(cx, vec![0x0c]);
                        }
                        _ => {}
                    }
                    return;
                }

                match code {
                    Code::Enter | Code::NumpadEnter => {
                        let cmd = self.buffer.submit();
                        cx.emit_to(self.output_entity, TerminalEvent::SubmitCommand(cmd));
                        cx.needs_redraw();
                    }
                    Code::Backspace => {
                        self.dismiss_completion(cx);
                        self.buffer.backspace();
                        cx.needs_redraw();
                    }
                    Code::Delete => {
                        self.dismiss_completion(cx);
                        self.buffer.delete();
                        cx.needs_redraw();
                    }
                    Code::ArrowLeft => {
                        self.dismiss_completion(cx);
                        if mods.shift() {
                            self.buffer.select_left();
                        } else {
                            self.buffer.move_left();
                        }
                        cx.needs_redraw();
                    }
                    Code::ArrowRight => {
                        self.dismiss_completion(cx);
                        if mods.shift() {
                            self.buffer.select_right();
                        } else {
                            self.buffer.move_right();
                        }
                        cx.needs_redraw();
                    }
                    Code::Home => {
                        self.dismiss_completion(cx);
                        if mods.shift() {
                            self.buffer.select_home();
                        } else {
                            self.buffer.move_home();
                        }
                        cx.needs_redraw();
                    }
                    Code::End => {
                        self.dismiss_completion(cx);
                        if mods.shift() {
                            self.buffer.select_end();
                        } else {
                            self.buffer.move_end();
                        }
                        cx.needs_redraw();
                    }
                    Code::ArrowUp => {
                        self.buffer.history_prev();
                        cx.needs_redraw();
                    }
                    Code::ArrowDown => {
                        self.buffer.history_next();
                        cx.needs_redraw();
                    }
                    _ => {}
                }
            }
            _ => {}
        });
    }

    fn draw(&self, cx: &mut DrawContext, canvas: &Canvas) {
        self.draw_into(canvas, cx.bounds(), cx.scale_factor().max(1.0));
    }
}

impl TerminalInputView {
    #[cfg(test)]
    pub(crate) fn draw_snapshot(
        canvas: &Canvas,
        bounds: BoundingBox,
        scale: f32,
        text: &str,
        running: bool,
        elapsed: f32,
    ) {
        let mut buffer = InputBuffer::new();
        buffer.set_text_and_cursor_chars(text.to_owned(), text.chars().count());
        let fonts = MonoFonts::load();
        draw_input_bar(
            canvas,
            bounds,
            scale,
            &fonts,
            15.0,
            &buffer,
            true,
            running,
            elapsed,
        );
    }

    pub(crate) fn draw_into(&self, canvas: &Canvas, bounds: BoundingBox, scale: f32) {
        let elapsed = if self.running {
            self.running_since
                .map_or(0.0, |t| t.elapsed().as_secs_f32())
        } else {
            0.0
        };
        draw_input_bar(
            canvas,
            bounds,
            scale,
            &self.fonts,
            self.base_font_size,
            &self.buffer,
            self.focused,
            self.running,
            elapsed,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn input_bar_text_metrics(
    bounds: BoundingBox,
    scale: f32,
    fonts: &MonoFonts,
    base_font_size: f32,
    buffer: &InputBuffer,
    running: bool,
) -> (vg::Font, f32, f32, f32, f32, f32) {
    let size_px = base_font_size * scale;
    let (regular, _, _, _, _, cell_h, baseline) = fonts.fonts_for_size(size_px);
    let pad_x = 12.0 * scale;
    let text_x = if running {
        let spinner_radius = (cell_h * 0.30).clamp(4.5 * scale, 7.0 * scale);
        let spinner_cx = bounds.x + pad_x + spinner_radius + 1.0 * scale;
        spinner_cx + spinner_radius + 10.0 * scale
    } else {
        bounds.x + pad_x
    };
    let text_avail_w = (bounds.x + bounds.w - pad_x - text_x).max(1.0);
    let text = buffer.text();
    let caret_offset_x = regular.measure_str(&text[..buffer.cursor()], None).0;
    let scroll_x = (caret_offset_x - text_avail_w + 4.0 * scale).max(0.0);
    (regular, cell_h, baseline, text_x, text_avail_w, scroll_x)
}

fn byte_index_at_x(text: &str, font: &vg::Font, local_x: f32) -> usize {
    if text.is_empty() || local_x <= 0.0 {
        return 0;
    }
    let mut best_idx = 0usize;
    let mut best_dist = local_x.abs();
    for (idx, _) in text.char_indices().skip(1) {
        let w = font.measure_str(&text[..idx], None).0;
        let dist = (local_x - w).abs();
        if dist < best_dist {
            best_dist = dist;
            best_idx = idx;
        }
    }
    let full_w = font.measure_str(text, None).0;
    if (local_x - full_w).abs() <= best_dist {
        text.len()
    } else {
        best_idx
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_input_bar(
    canvas: &Canvas,
    bounds: BoundingBox,
    scale: f32,
    fonts: &MonoFonts,
    base_font_size: f32,
    buffer: &InputBuffer,
    focused: bool,
    running: bool,
    elapsed: f32,
) {
    if bounds.w <= 0.0 || bounds.h <= 0.0 {
        return;
    }

    let (regular, cell_h, baseline, text_x, text_avail_w, scroll_x) =
        input_bar_text_metrics(bounds, scale, fonts, base_font_size, buffer, running);

    canvas.save();
    let full_rect = vg::Rect::from_xywh(bounds.x, bounds.y, bounds.w, bounds.h);
    canvas.clip_rect(full_rect, None, Some(false));

    let mut paint = vg::Paint::default();
    paint.set_anti_alias(true);
    paint.set_style(vg::PaintStyle::Fill);
    paint.set_color(vg::Color::from_rgb(0x18, 0x18, 0x25));
    canvas.draw_rect(full_rect, &paint);

    let pad_x = 12.0 * scale;
    let text_top = bounds.y + ((bounds.h - cell_h) * 0.5).max(0.0);
    let text_y = text_top + baseline;

    if running {
        let spinner_radius = (cell_h * 0.30).clamp(4.5 * scale, 7.0 * scale);
        let spinner_cx = bounds.x + pad_x + spinner_radius + 1.0 * scale;
        let center_y = bounds.y + bounds.h * 0.5;
        draw_busy_spinner(canvas, spinner_cx, center_y, spinner_radius, scale, elapsed);
    }

    let text_clip = vg::Rect::from_xywh(text_x, bounds.y, text_avail_w, bounds.h);
    canvas.clip_rect(text_clip, None, Some(false));

    let text = buffer.text();
    let caret_offset_x = regular.measure_str(&text[..buffer.cursor()], None).0;

    if let Some((sel_start, sel_end)) = buffer.selection_range() {
        let sel_x1 = text_x + regular.measure_str(&text[..sel_start], None).0 - scroll_x;
        let sel_x2 = text_x + regular.measure_str(&text[..sel_end], None).0 - scroll_x;
        paint.set_style(vg::PaintStyle::Fill);
        paint.set_color(vg::Color::from_argb(120, 0x89, 0xB4, 0xFA));
        canvas.draw_rect(
            vg::Rect::from_xywh(sel_x1, text_top, (sel_x2 - sel_x1).max(1.0), cell_h),
            &paint,
        );
    }

    paint.set_style(vg::PaintStyle::Fill);
    if text.is_empty() {
        if running {
            paint.set_color(vg::Color::from_argb(190, 0x89, 0xB4, 0xFA));
            canvas.draw_str("Running...", (text_x, text_y), &regular, &paint);
        } else {
            paint.set_color(vg::Color::from_rgb(0x6C, 0x70, 0x86));
            canvas.draw_str(
                "Type a command and press Enter...",
                (text_x, text_y),
                &regular,
                &paint,
            );
        }
    } else {
        paint.set_color(vg::Color::from_rgb(0xCD, 0xD6, 0xF4));
        canvas.draw_str(text, (text_x - scroll_x, text_y), &regular, &paint);
    }

    if !(running && text.is_empty()) {
        let caret_x = text_x + caret_offset_x - scroll_x;
        let caret_color = if running {
            let pulse = 0.5 + 0.5 * (elapsed * std::f32::consts::TAU * 1.25).cos();
            let alpha = if focused {
                (95.0 + pulse * 160.0).round() as u8
            } else {
                (60.0 + pulse * 50.0).round() as u8
            };
            vg::Color::from_argb(alpha, 0x89, 0xB4, 0xFA)
        } else {
            let caret_alpha = if focused { 255 } else { 90 };
            vg::Color::from_argb(caret_alpha, 0xF5, 0xE0, 0xDC)
        };
        paint.set_style(vg::PaintStyle::Stroke);
        paint.set_stroke_width((2.0 * scale).max(1.5));
        paint.set_color(caret_color);
        canvas.draw_line((caret_x, text_top), (caret_x, text_top + cell_h), &paint);
    }

    canvas.restore();
}

fn digit_to_tab_index(code: Code) -> Option<usize> {
    match code {
        Code::Digit1 => Some(0),
        Code::Digit2 => Some(1),
        Code::Digit3 => Some(2),
        Code::Digit4 => Some(3),
        Code::Digit5 => Some(4),
        Code::Digit6 => Some(5),
        Code::Digit7 => Some(6),
        Code::Digit8 => Some(7),
        Code::Digit9 => Some(8),
        _ => None,
    }
}

fn spinner_dot_intensity(dot_idx: usize, dot_count: usize, elapsed_secs: f32) -> f32 {
    const REVS_PER_SEC: f32 = 1.25;
    let head = (elapsed_secs * REVS_PER_SEC).rem_euclid(1.0) * dot_count as f32;
    let dist = (head - dot_idx as f32).rem_euclid(dot_count as f32);
    (1.0 - dist / dot_count as f32).clamp(0.0, 1.0).powf(2.0)
}

fn spinner_dot_alpha(dot_idx: usize, dot_count: usize, elapsed_secs: f32) -> u8 {
    let intensity = spinner_dot_intensity(dot_idx, dot_count, elapsed_secs);
    (45.0 + intensity * 210.0).round() as u8
}

fn draw_busy_spinner(
    canvas: &Canvas,
    cx_x: f32,
    cy_y: f32,
    radius: f32,
    scale: f32,
    elapsed_secs: f32,
) {
    const DOT_COUNT: usize = 8;
    let mut paint = vg::Paint::default();
    paint.set_anti_alias(true);
    paint.set_style(vg::PaintStyle::Fill);

    for i in 0..DOT_COUNT {
        let angle =
            (i as f32 / DOT_COUNT as f32) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
        let dx = cx_x + radius * angle.cos();
        let dy = cy_y + radius * angle.sin();
        let intensity = spinner_dot_intensity(i, DOT_COUNT, elapsed_secs);
        let alpha = spinner_dot_alpha(i, DOT_COUNT, elapsed_secs);
        let dot_r = (1.15 + intensity) * scale;
        paint.set_color(vg::Color::from_argb(alpha, 0x89, 0xB4, 0xFA));
        canvas.draw_circle((dx, dy), dot_r, &paint);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        InputBuffer, MonoFonts, byte_index_at_x, format_prompt_from_pwd, shorten_home_path,
        spinner_dot_alpha,
    };

    #[test]
    fn input_buffer_editing_and_utf8() {
        let mut buf = InputBuffer::new();
        buf.insert_char('l');
        buf.insert_char('s');
        buf.insert_char(' ');
        buf.insert_char('é');
        assert_eq!(buf.text(), "ls é");

        buf.move_left();
        buf.insert_char('-');
        assert_eq!(buf.text(), "ls -é");

        buf.backspace();
        assert_eq!(buf.text(), "ls é");

        buf.move_home();
        buf.delete();
        assert_eq!(buf.text(), "s é");

        buf.move_end();
        buf.delete_prev_word();
        assert_eq!(buf.text(), "s ");
    }

    #[test]
    fn input_buffer_history_and_draft_preservation() {
        let mut buf = InputBuffer::new();
        buf.insert_str("echo one");
        assert_eq!(buf.submit(), "echo one");
        buf.insert_str("pwd");
        assert_eq!(buf.submit(), "pwd");
        assert!(buf.is_empty());

        buf.insert_str("draft");
        buf.history_prev();
        assert_eq!(buf.text(), "pwd");
        buf.history_prev();
        assert_eq!(buf.text(), "echo one");
        buf.history_next();
        assert_eq!(buf.text(), "pwd");
        buf.history_next();
        assert_eq!(buf.text(), "draft");
    }

    #[test]
    fn input_buffer_line_clear_shortcuts() {
        let mut buf = InputBuffer::new();
        buf.insert_str("alpha\nbeta\rgamma");
        assert_eq!(buf.text(), "alpha beta gamma");

        buf.move_home();
        for _ in 0..6 {
            buf.move_right();
        }
        buf.clear_before_cursor();
        assert_eq!(buf.text(), "beta gamma");

        for _ in 0..4 {
            buf.move_right();
        }
        buf.clear_after_cursor();
        assert_eq!(buf.text(), "beta");
    }

    #[test]
    fn prompt_formatting_and_osc7_decoding() {
        assert_eq!(
            shorten_home_path("/c/Users/cedri/rust/tty", Some(r"C:\Users\cedri")),
            "~/rust/tty"
        );
        assert_eq!(
            shorten_home_path("/home/alice/work", Some("/home/alice")),
            "~/work"
        );
        assert_eq!(
            format_prompt_from_pwd("file://Zenbook2/c/Program%20Files/Git").as_deref(),
            Some("C:/Program Files/Git")
        );
    }

    #[test]
    fn input_buffer_sync_completed_line() {
        let mut buf = InputBuffer::new();
        buf.set_text_and_cursor_chars("ls Cargo.toml ".to_owned(), 14);
        assert_eq!(buf.text(), "ls Cargo.toml ");
        assert_eq!(buf.cursor(), "ls Cargo.toml ".len());

        buf.set_text_and_cursor_chars("echo café".to_owned(), 7);
        assert_eq!(buf.cursor(), "echo ca".len());

        buf.set_text_and_cursor_chars("abc".to_owned(), 99);
        assert_eq!(buf.cursor(), 3);
    }

    #[test]
    fn spinner_dot_alpha_advances_and_bounds() {
        let dots_t0: Vec<u8> = (0..8).map(|i| spinner_dot_alpha(i, 8, 0.0)).collect();
        let dots_t1: Vec<u8> = (0..8).map(|i| spinner_dot_alpha(i, 8, 0.2)).collect();
        assert_ne!(dots_t0, dots_t1);
        assert_eq!(dots_t0[0], 255);
        for alpha in dots_t0.into_iter().chain(dots_t1) {
            assert!((45..=255).contains(&alpha));
        }
    }

    #[test]
    fn input_buffer_selection_copy_cut_and_replace() {
        let mut buf = InputBuffer::new();
        buf.insert_str("cargo test --release");
        assert_eq!(buf.selected_text(), None);

        // Shift+Left selects "release" (7 chars)
        for _ in 0..7 {
            buf.select_left();
        }
        assert_eq!(buf.selected_text(), Some("release"));

        // Cut selection
        assert_eq!(buf.cut_selection().as_deref(), Some("release"));
        assert_eq!(buf.text(), "cargo test --");
        assert_eq!(buf.selected_text(), None);

        // Typing replaces selection
        buf.move_home();
        buf.move_word_right(true);
        assert_eq!(buf.selected_text(), Some("cargo"));
        buf.insert_char('x');
        assert_eq!(buf.text(), "x test --");
        assert_eq!(buf.selected_text(), None);

        // Select word at position
        buf.select_word_at(3);
        assert_eq!(buf.selected_text(), Some("test"));

        // Left/Right collapses active selection to its edges
        buf.move_left();
        assert_eq!(buf.selected_text(), None);
        assert_eq!(buf.cursor(), 2);

        buf.select_word_at(3);
        buf.move_right();
        assert_eq!(buf.selected_text(), None);
        assert_eq!(buf.cursor(), 6);

        // Select home / end + delete/backspace
        buf.select_end();
        assert_eq!(buf.selected_text(), Some(" --"));
        buf.backspace();
        assert_eq!(buf.text(), "x test");

        buf.select_home();
        assert_eq!(buf.selected_text(), Some("x test"));
        buf.delete();
        assert_eq!(buf.text(), "");

        // Select all & clear
        buf.insert_str("git status");
        buf.select_all();
        assert_eq!(buf.selected_text(), Some("git status"));
        buf.move_word_left(false);
        assert_eq!(buf.selected_text(), None);
        assert_eq!(buf.cursor(), 4);
    }

    #[test]
    fn byte_index_at_x_maps_click_positions() {
        let fonts = MonoFonts::load();
        let (font, _, _, _, _, _, _) = fonts.fonts_for_size(15.0);
        let text = "echo café ok";
        assert_eq!(byte_index_at_x(text, &font, -10.0), 0);
        assert_eq!(byte_index_at_x(text, &font, 0.0), 0);
        let mid_w = font.measure_str("echo ca", None).0;
        let mid_idx = byte_index_at_x(text, &font, mid_w);
        assert!(text.is_char_boundary(mid_idx));
        assert_eq!(&text[..mid_idx], "echo ca");
        let far_idx = byte_index_at_x(text, &font, 10_000.0);
        assert_eq!(far_idx, text.len());
    }
}
