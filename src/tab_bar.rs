use std::path::Path;

use vizia::prelude::*;
use vizia::vg;

use crate::TerminalEvent;
use crate::fonts::{MonoFonts, UiFont};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ShellIcon {
    #[default]
    Bash,
    PowerShell,
    Cmd,
    Zsh,
    Fish,
    Generic,
}

impl ShellIcon {
    pub(crate) fn from_shell(name: Option<&str>, path: Option<&Path>) -> Self {
        let name_lower = name
            .map(|n| n.trim().to_ascii_lowercase())
            .filter(|n| !n.is_empty());
        let stem_lower = path
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str())
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());

        let has_both_none = name_lower.is_none() && stem_lower.is_none();
        let name_s = name_lower.as_deref().unwrap_or("");
        let stem_s = stem_lower.as_deref().unwrap_or("");

        if stem_s.contains("pwsh")
            || stem_s.contains("powershell")
            || name_s.contains("pwsh")
            || name_s.contains("powershell")
        {
            Self::PowerShell
        } else if matches!(stem_s, "bash" | "sh" | "dash" | "ash") || name_s.contains("bash") {
            Self::Bash
        } else if stem_s == "cmd" || name_s.contains("cmd") || name_s.contains("command prompt") {
            Self::Cmd
        } else if stem_s == "zsh" || name_s.contains("zsh") {
            Self::Zsh
        } else if stem_s == "fish" || name_s.contains("fish") {
            Self::Fish
        } else if has_both_none {
            Self::Bash
        } else {
            Self::Generic
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TabSummary {
    pub title: String,
    pub running: bool,
    pub shell_icon: ShellIcon,
}

pub(crate) enum TabBarEvent {
    SetOutputEntity(Entity),
    Sync {
        tabs: Vec<TabSummary>,
        active: usize,
    },
    BeginRename {
        tab_idx: usize,
        current_title: String,
    },
}

/// Floating context menu shown when right-clicking a tab title.
#[derive(Debug, Clone)]
pub struct TabContextMenu {
    pub tab_idx: usize,
    anchor_x: f32,
    pub hovered: bool,
}

struct TabMenuLayout {
    rect: vg::Rect,
    pad_y: f32,
    row_h: f32,
    row_inset_x: f32,
    icon_cx_offset: f32,
    label_x_offset: f32,
}

impl TabContextMenu {
    pub const RENAME_LABEL: &'static str = "Rename";

    pub fn new(tab_idx: usize, anchor_x: f32) -> Self {
        Self {
            tab_idx,
            anchor_x,
            hovered: false,
        }
    }

    fn compute_layout(
        &self,
        bounds: BoundingBox,
        scale: f32,
        font: &vg::Font,
    ) -> TabMenuLayout {
        let pad_y = 5.0 * scale;
        let row_h = 28.0 * scale;
        let row_inset_x = 4.0 * scale;
        let icon_cx_offset = 18.0 * scale;
        let label_x_offset = 34.0 * scale;
        let right_pad = 16.0 * scale;

        let label_px = font.measure_str(Self::RENAME_LABEL, None).0;
        let desired_w = (label_px + label_x_offset + right_pad).max(144.0 * scale);
        let max_w = (bounds.w - 8.0 * scale).max(100.0 * scale);
        let menu_w = desired_w.min(max_w);
        let menu_h = pad_y * 2.0 + row_h;

        let margin = 4.0 * scale;
        let min_x = bounds.x + margin;
        let max_x = (bounds.x + bounds.w - margin - menu_w).max(min_x);
        let menu_x = (bounds.x + self.anchor_x * scale).clamp(min_x, max_x);
        let menu_y = bounds.y + margin;

        TabMenuLayout {
            rect: vg::Rect::from_xywh(menu_x, menu_y, menu_w, menu_h),
            pad_y,
            row_h,
            row_inset_x,
            icon_cx_offset,
            label_x_offset,
        }
    }

    pub(crate) fn is_rename_at(
        &self,
        bounds: BoundingBox,
        scale: f32,
        ui_font: &UiFont,
        mx: f32,
        my: f32,
    ) -> bool {
        let (font, _, _) = ui_font.font_for_size(13.0 * scale);
        let layout = self.compute_layout(bounds, scale, &font);
        let left = layout.rect.left + layout.row_inset_x;
        let right = layout.rect.right - layout.row_inset_x;
        let top = layout.rect.top + layout.pad_y;
        let bottom = top + layout.row_h;
        mx >= left && mx <= right && my >= top && my <= bottom
    }

    pub(crate) fn contains_point(
        &self,
        bounds: BoundingBox,
        scale: f32,
        ui_font: &UiFont,
        mx: f32,
        my: f32,
    ) -> bool {
        let (font, _, _) = ui_font.font_for_size(13.0 * scale);
        let layout = self.compute_layout(bounds, scale, &font);
        mx >= layout.rect.left
            && mx <= layout.rect.right
            && my >= layout.rect.top
            && my <= layout.rect.bottom
    }

    pub(crate) fn draw(
        &self,
        canvas: &Canvas,
        bounds: BoundingBox,
        scale: f32,
        ui_font: &UiFont,
    ) {
        if bounds.w <= 0.0 || bounds.h <= 0.0 {
            return;
        }

        let (font, line_h, baseline) = ui_font.font_for_size(13.0 * scale);
        let layout = self.compute_layout(bounds, scale, &font);
        let radius = 8.0 * scale;

        let mut paint = vg::Paint::default();
        paint.set_anti_alias(true);

        // Soft drop shadow matching FileContextMenu
        paint.set_style(vg::PaintStyle::Fill);
        let shadow_outer = vg::RRect::new_rect_xy(
            vg::Rect::from_xywh(
                layout.rect.left - 1.5 * scale,
                layout.rect.top + 3.5 * scale - 1.5 * scale,
                layout.rect.width() + 3.0 * scale,
                layout.rect.height() + 3.0 * scale,
            ),
            radius + 1.5 * scale,
            radius + 1.5 * scale,
        );
        paint.set_color(vg::Color::from_argb(30, 0, 0, 0));
        canvas.draw_rrect(shadow_outer, &paint);

        let shadow_inner = vg::RRect::new_rect_xy(
            vg::Rect::from_xywh(
                layout.rect.left,
                layout.rect.top + 2.5 * scale,
                layout.rect.width(),
                layout.rect.height(),
            ),
            radius,
            radius,
        );
        paint.set_color(vg::Color::from_argb(55, 0, 0, 0));
        canvas.draw_rrect(shadow_inner, &paint);

        // Card fill & border
        let card_rrect = vg::RRect::new_rect_xy(layout.rect, radius, radius);
        paint.set_style(vg::PaintStyle::Fill);
        paint.set_color(vg::Color::from_rgb(0x28, 0x2E, 0x39));
        canvas.draw_rrect(card_rrect, &paint);

        paint.set_style(vg::PaintStyle::Stroke);
        paint.set_stroke_width((1.0 * scale).max(1.0));
        paint.set_color(vg::Color::from_rgb(0x38, 0x41, 0x52));
        canvas.draw_rrect(card_rrect, &paint);

        // Single row: "Rename"
        let row_y = layout.rect.top + layout.pad_y;
        if self.hovered {
            let row_rect = vg::Rect::from_xywh(
                layout.rect.left + layout.row_inset_x,
                row_y,
                layout.rect.width() - layout.row_inset_x * 2.0,
                layout.row_h,
            );
            let row_rrect = vg::RRect::new_rect_xy(row_rect, 5.0 * scale, 5.0 * scale);
            paint.set_style(vg::PaintStyle::Fill);
            paint.set_color(vg::Color::from_rgb(0x36, 0x3E, 0x4D));
            canvas.draw_rrect(row_rrect, &paint);
        }

        // Pencil icon
        let icon_cx = layout.rect.left + layout.icon_cx_offset;
        let icon_cy = row_y + layout.row_h * 0.5;
        let icon_color = if self.hovered {
            vg::Color::from_rgb(0xCB, 0xD5, 0xE1)
        } else {
            vg::Color::from_rgb(0x8E, 0x98, 0xA8)
        };
        draw_pencil_icon(canvas, icon_cx, icon_cy, scale, icon_color);

        // Label
        let text_x = layout.rect.left + layout.label_x_offset;
        let text_y = row_y + (layout.row_h - line_h) * 0.5 + baseline;
        paint.set_style(vg::PaintStyle::Fill);
        paint.set_color(if self.hovered {
            vg::Color::from_rgb(0xF8, 0xFA, 0xFC)
        } else {
            vg::Color::from_rgb(0xE2, 0xE8, 0xF0)
        });
        canvas.draw_str(Self::RENAME_LABEL, (text_x, text_y), &font, &paint);
    }
}

fn draw_pencil_icon(canvas: &Canvas, cx: f32, cy: f32, scale: f32, color: vg::Color) {
    let mut paint = vg::Paint::default();
    paint.set_anti_alias(true);
    paint.set_style(vg::PaintStyle::Stroke);
    paint.set_stroke_width((1.35 * scale).max(1.2));
    paint.set_stroke_cap(vg::PaintCap::Round);
    paint.set_stroke_join(vg::PaintJoin::Round);
    paint.set_color(color);

    let s = 4.6 * scale;
    let mut pb = vg::PathBuilder::new();
    // Diagonal pencil body + tip
    pb.move_to((cx - s, cy + s));
    pb.line_to((cx - s * 0.65, cy + s * 0.1));
    pb.line_to((cx + s * 0.45, cy - s));
    pb.line_to((cx + s, cy - s * 0.45));
    pb.line_to((cx - s * 0.1, cy + s * 0.65));
    pb.close();
    let path = pb.detach();
    canvas.draw_path(&path, &paint);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TabRenameState {
    pub tab_idx: usize,
    pub text: String,
    /// Cursor byte offset (always on a UTF-8 char boundary).
    pub cursor: usize,
}

impl TabRenameState {
    pub(crate) fn new(tab_idx: usize, initial: String) -> Self {
        let cursor = initial.len();
        Self {
            tab_idx,
            text: initial,
            cursor,
        }
    }

    pub(crate) fn insert_str(&mut self, s: &str) {
        let clean: String = s.chars().filter(|c| !c.is_control()).collect();
        if clean.is_empty() {
            return;
        }
        self.text.insert_str(self.cursor, &clean);
        self.cursor += clean.len();
    }

    pub(crate) fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        if let Some((prev_idx, _)) = self.text[..self.cursor].char_indices().next_back() {
            self.text.drain(prev_idx..self.cursor);
            self.cursor = prev_idx;
        }
    }

    pub(crate) fn delete(&mut self) {
        if self.cursor >= self.text.len() {
            return;
        }
        if let Some(ch) = self.text[self.cursor..].chars().next() {
            self.text.drain(self.cursor..self.cursor + ch.len_utf8());
        }
    }

    pub(crate) fn move_left(&mut self) {
        if let Some((prev_idx, _)) = self.text[..self.cursor].char_indices().next_back() {
            self.cursor = prev_idx;
        }
    }

    pub(crate) fn move_right(&mut self) {
        if let Some(ch) = self.text[self.cursor..].chars().next() {
            self.cursor += ch.len_utf8();
        }
    }

    pub(crate) fn move_home(&mut self) {
        self.cursor = 0;
    }

    pub(crate) fn move_end(&mut self) {
        self.cursor = self.text.len();
    }

    pub(crate) fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
    }

    /// Trimmed custom name, or `None` if empty (resets to default directory title).
    pub(crate) fn normalized_name(&self) -> Option<String> {
        let trimmed = self.text.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    }
}

struct TabRects {
    tabs: Vec<(vg::Rect, vg::Rect)>, // (tab_rect, close_rect)
    plus_rect: vg::Rect,
}

/// Top tab bar displaying open terminal tabs with click-to-switch, close (`×`), new (`+`),
/// and right-click inline rename support.
pub struct TabBarView {
    output_entity: Option<Entity>,
    tabs: Vec<TabSummary>,
    active: usize,
    renaming: Option<TabRenameState>,
    fonts: MonoFonts,
    base_font_size: f32,
}

impl TabBarView {
    pub fn new(
        cx: &mut Context,
        initial_title: String,
        initial_shell_icon: ShellIcon,
    ) -> Handle<'_, Self> {
        Self {
            output_entity: None,
            tabs: vec![TabSummary {
                title: initial_title,
                running: false,
                shell_icon: initial_shell_icon,
            }],
            active: 0,
            renaming: None,
            fonts: MonoFonts::load(),
            base_font_size: 13.0,
        }
        .build(cx, |_| {})
        .focusable(true)
        .width(Stretch(1.0))
        .height(Pixels(28.0))
    }

    fn commit_rename(&mut self, cx: &mut EventContext) {
        if let Some(state) = self.renaming.take() {
            if let Some(output_entity) = self.output_entity {
                cx.emit_to(
                    output_entity,
                    TerminalEvent::RenameTab {
                        tab_idx: state.tab_idx,
                        name: state.normalized_name(),
                    },
                );
            }
            cx.needs_redraw();
        }
    }
}

impl View for TabBarView {
    fn element(&self) -> Option<&'static str> {
        Some("tab-bar")
    }

    fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
        event.map(|tab_event, _| match tab_event {
            TabBarEvent::SetOutputEntity(entity) => {
                self.output_entity = Some(*entity);
            }
            TabBarEvent::Sync { tabs, active } => {
                let mut changed = false;
                if self.tabs != *tabs || self.active != *active {
                    self.tabs = tabs.clone();
                    self.active = *active;
                    changed = true;
                }
                if self
                    .renaming
                    .as_ref()
                    .is_some_and(|r| r.tab_idx >= self.tabs.len())
                {
                    self.renaming = None;
                    changed = true;
                }
                if changed {
                    cx.needs_redraw();
                }
            }
            TabBarEvent::BeginRename {
                tab_idx,
                current_title,
            } => {
                if *tab_idx < self.tabs.len() {
                    self.renaming = Some(TabRenameState::new(*tab_idx, current_title.clone()));
                    cx.focus();
                    cx.needs_redraw();
                }
            }
        });

        event.map(|window_event, meta| match window_event {
            WindowEvent::MouseDown(MouseButton::Right) => {
                if let Some(output_entity) = self.output_entity {
                    let bounds = cx.bounds();
                    let scale = cx.scale_factor().max(1.0);
                    let mx = cx.mouse().cursor_x;
                    let my = cx.mouse().cursor_y;
                    let layout = compute_tab_layout(bounds, scale, self.tabs.len());

                    for (idx, (tab_rect, close_rect)) in layout.tabs.iter().enumerate() {
                        if contains(tab_rect, mx, my) && !contains(close_rect, mx, my) {
                            if self.renaming.is_some() {
                                self.renaming = None;
                                cx.needs_redraw();
                            }
                            let anchor_x = (mx - bounds.x) / scale;
                            cx.emit_to(
                                output_entity,
                                TerminalEvent::OpenTabMenu {
                                    tab_idx: idx,
                                    anchor_x,
                                },
                            );
                            meta.consume();
                            return;
                        }
                    }
                }
            }
            WindowEvent::MouseDown(MouseButton::Left) => {
                let bounds = cx.bounds();
                let scale = cx.scale_factor().max(1.0);
                let mx = cx.mouse().cursor_x;
                let my = cx.mouse().cursor_y;
                let layout = compute_tab_layout(bounds, scale, self.tabs.len());

                if let Some(ref mut state) = self.renaming {
                    if let Some((tab_rect, close_rect)) = layout.tabs.get(state.tab_idx)
                        && contains(tab_rect, mx, my)
                        && !contains(close_rect, mx, my)
                    {
                        state.move_end();
                        cx.focus();
                        cx.needs_redraw();
                        meta.consume();
                        return;
                    }
                    self.commit_rename(cx);
                }

                if let Some(output_entity) = self.output_entity {
                    if contains(&layout.plus_rect, mx, my) {
                        cx.emit_to(output_entity, TerminalEvent::NewTab);
                        return;
                    }

                    for (idx, (tab_rect, close_rect)) in layout.tabs.iter().enumerate() {
                        if contains(close_rect, mx, my) {
                            cx.emit_to(output_entity, TerminalEvent::CloseTab(idx));
                            return;
                        }
                        if contains(tab_rect, mx, my) {
                            cx.emit_to(output_entity, TerminalEvent::SelectTab(idx));
                            return;
                        }
                    }
                }
            }
            WindowEvent::CharInput(ch) => {
                if let Some(ref mut state) = self.renaming {
                    if !ch.is_control() {
                        let mut buf = [0u8; 4];
                        state.insert_str(ch.encode_utf8(&mut buf));
                        cx.needs_redraw();
                    }
                    meta.consume();
                }
            }
            WindowEvent::ImeCommit(text) => {
                if let Some(ref mut state) = self.renaming {
                    state.insert_str(text);
                    cx.needs_redraw();
                    meta.consume();
                }
            }
            WindowEvent::KeyDown(code, _) => {
                if self.renaming.is_some() {
                    let ctrl = cx.modifiers().ctrl();
                    let cmd = cx.modifiers().logo();
                    match code {
                        Code::Enter | Code::NumpadEnter => {
                            self.commit_rename(cx);
                        }
                        Code::Escape => {
                            self.renaming = None;
                            if let Some(output_entity) = self.output_entity {
                                cx.emit_to(output_entity, TerminalEvent::CancelTabRename);
                            }
                            cx.needs_redraw();
                        }
                        Code::Backspace => {
                            if let Some(ref mut state) = self.renaming {
                                state.backspace();
                                cx.needs_redraw();
                            }
                        }
                        Code::Delete => {
                            if let Some(ref mut state) = self.renaming {
                                state.delete();
                                cx.needs_redraw();
                            }
                        }
                        Code::ArrowLeft => {
                            if let Some(ref mut state) = self.renaming {
                                state.move_left();
                                cx.needs_redraw();
                            }
                        }
                        Code::ArrowRight => {
                            if let Some(ref mut state) = self.renaming {
                                state.move_right();
                                cx.needs_redraw();
                            }
                        }
                        Code::Home => {
                            if let Some(ref mut state) = self.renaming {
                                state.move_home();
                                cx.needs_redraw();
                            }
                        }
                        Code::End => {
                            if let Some(ref mut state) = self.renaming {
                                state.move_end();
                                cx.needs_redraw();
                            }
                        }
                        Code::KeyU if ctrl => {
                            if let Some(ref mut state) = self.renaming {
                                state.clear();
                                cx.needs_redraw();
                            }
                        }
                        Code::KeyV if ctrl || cmd => {
                            if let Ok(clip) = cx.get_clipboard()
                                && let Some(ref mut state) = self.renaming
                            {
                                state.insert_str(&clip);
                                cx.needs_redraw();
                            }
                        }
                        _ => {}
                    }
                    meta.consume();
                }
            }
            WindowEvent::FocusOut => {
                if self.renaming.is_some() {
                    self.commit_rename(cx);
                }
            }
            _ => {}
        });
    }

    fn draw(&self, cx: &mut DrawContext, canvas: &Canvas) {
        self.draw_into(canvas, cx.bounds(), cx.scale_factor().max(1.0));
    }
}

impl TabBarView {
    #[cfg(test)]
    pub(crate) fn new_for_render(tabs: Vec<TabSummary>, active: usize) -> Self {
        Self {
            output_entity: None,
            tabs,
            active,
            renaming: None,
            fonts: MonoFonts::load(),
            base_font_size: 13.0,
        }
    }

    pub(crate) fn draw_into(&self, canvas: &Canvas, bounds: BoundingBox, scale: f32) {
        if bounds.w <= 0.0 || bounds.h <= 0.0 {
            return;
        }

        let size_px = self.base_font_size * scale;
        let (regular, bold, _, _, cell_w, cell_h, baseline) = self.fonts.fonts_for_size(size_px);

        canvas.save();
        let full_rect = vg::Rect::from_xywh(bounds.x, bounds.y, bounds.w, bounds.h);
        canvas.clip_rect(full_rect, None, Some(false));

        let mut paint = vg::Paint::default();
        paint.set_anti_alias(true);
        paint.set_style(vg::PaintStyle::Fill);
        paint.set_color(vg::Color::from_rgb(0x18, 0x18, 0x25));
        canvas.draw_rect(full_rect, &paint);

        let layout = compute_tab_layout(bounds, scale, self.tabs.len());
        let text_y = bounds.y + (bounds.h - cell_h) * 0.5 + baseline;

        for (idx, (tab, (tab_rect, close_rect))) in
            self.tabs.iter().zip(layout.tabs.iter()).enumerate()
        {
            let is_active = idx == self.active;
            let rename_state = self.renaming.as_ref().filter(|r| r.tab_idx == idx);

            if is_active {
                paint.set_style(vg::PaintStyle::Fill);
                paint.set_color(vg::Color::from_rgb(0x1E, 0x1E, 0x2E));
                canvas.draw_rect(*tab_rect, &paint);

                // Top accent bar on the active tab.
                paint.set_color(vg::Color::from_rgb(0x89, 0xB4, 0xFA));
                canvas.draw_rect(
                    vg::Rect::from_xywh(
                        tab_rect.left,
                        tab_rect.top,
                        tab_rect.width(),
                        (2.0 * scale).max(2.0),
                    ),
                    &paint,
                );
            }

            // Right tab divider.
            paint.set_style(vg::PaintStyle::Stroke);
            paint.set_stroke_width((1.0 * scale).max(1.0));
            paint.set_color(vg::Color::from_rgb(0x31, 0x32, 0x44));
            canvas.draw_line(
                (tab_rect.right, tab_rect.top + 4.0 * scale),
                (tab_rect.right, tab_rect.bottom - 4.0 * scale),
                &paint,
            );

            if let Some(state) = rename_state {
                // Inline rename input box.
                let box_left = tab_rect.left + 4.0 * scale;
                let box_right = (close_rect.left - 3.0 * scale).max(box_left + 12.0 * scale);
                let box_top = tab_rect.top + 3.5 * scale;
                let box_h = (tab_rect.height() - 7.0 * scale).max(12.0 * scale);
                let box_rect = vg::Rect::from_xywh(box_left, box_top, box_right - box_left, box_h);
                let box_rrect = vg::RRect::new_rect_xy(box_rect, 4.0 * scale, 4.0 * scale);

                paint.set_style(vg::PaintStyle::Fill);
                paint.set_color(vg::Color::from_rgb(0x11, 0x11, 0x1B));
                canvas.draw_rrect(box_rrect, &paint);

                paint.set_style(vg::PaintStyle::Stroke);
                paint.set_stroke_width((1.4 * scale).max(1.2));
                paint.set_color(vg::Color::from_rgb(0x89, 0xB4, 0xFA));
                canvas.draw_rrect(box_rrect, &paint);

                let inner_pad = 5.0 * scale;
                let clip_rect = vg::Rect::from_xywh(
                    box_left + inner_pad,
                    box_top,
                    (box_rect.width() - inner_pad * 2.0).max(1.0),
                    box_h,
                );
                let prefix_w = regular.measure_str(&state.text[..state.cursor], None).0;
                let avail_w = (clip_rect.width() - 2.0 * scale).max(1.0);
                let scroll_x = (prefix_w - avail_w).max(0.0);

                canvas.save();
                canvas.clip_rect(clip_rect, None, Some(false));

                let draw_x = clip_rect.left - scroll_x;
                paint.set_style(vg::PaintStyle::Fill);
                paint.set_color(vg::Color::from_rgb(0xCD, 0xD6, 0xF4));
                canvas.draw_str(&state.text, (draw_x, text_y), &regular, &paint);

                // Caret
                let caret_x = draw_x + prefix_w;
                paint.set_color(vg::Color::from_rgb(0x89, 0xB4, 0xFA));
                canvas.draw_rect(
                    vg::Rect::from_xywh(
                        caret_x,
                        box_top + 3.0 * scale,
                        (1.5 * scale).max(1.5),
                        (box_h - 6.0 * scale).max(6.0 * scale),
                    ),
                    &paint,
                );

                canvas.restore();
            } else {
                // Shell icon badge followed by title text.
                let pad_x = 8.0 * scale;
                let icon_w = 16.0 * scale;
                let icon_h = 13.0 * scale;
                let icon_gap = 6.0 * scale;
                let icon_rect = vg::Rect::from_xywh(
                    tab_rect.left + pad_x,
                    tab_rect.top + (tab_rect.height() - icon_h) * 0.5,
                    icon_w,
                    icon_h,
                );
                draw_shell_icon(canvas, &self.fonts, icon_rect, scale, tab.shell_icon, is_active);

                let text_left = icon_rect.right + icon_gap;
                let text_right = (close_rect.left - 4.0 * scale).max(text_left);
                let max_chars = (((text_right - text_left) / cell_w).floor() as usize).max(1);

                let raw_label = if tab.running {
                    format!("{} • {}", idx + 1, tab.title)
                } else {
                    format!("{}: {}", idx + 1, tab.title)
                };
                let label = truncate_label(&raw_label, max_chars);

                paint.set_style(vg::PaintStyle::Fill);
                paint.set_color(if is_active {
                    vg::Color::from_rgb(0xCD, 0xD6, 0xF4)
                } else {
                    vg::Color::from_rgb(0x6C, 0x70, 0x86)
                });
                let font = if is_active { &bold } else { &regular };
                canvas.draw_str(&label, (text_left, text_y), font, &paint);
            }

            // Close button (`×`).
            let close_w = regular.measure_str("×", None).0;
            let close_x = close_rect.left + (close_rect.width() - close_w) * 0.5;
            paint.set_style(vg::PaintStyle::Fill);
            paint.set_color(if is_active {
                vg::Color::from_rgb(0xA6, 0xAD, 0xC8)
            } else {
                vg::Color::from_rgb(0x58, 0x5B, 0x70)
            });
            canvas.draw_str("×", (close_x, text_y), &regular, &paint);
        }

        // New-tab `+` button.
        let plus_w = bold.measure_str("+", None).0;
        let plus_x = layout.plus_rect.left + (layout.plus_rect.width() - plus_w) * 0.5;
        paint.set_style(vg::PaintStyle::Fill);
        paint.set_color(vg::Color::from_rgb(0x89, 0xB4, 0xFA));
        canvas.draw_str("+", (plus_x, text_y), &bold, &paint);

        // Bottom hairline border separating the tab bar from the terminal area.
        paint.set_style(vg::PaintStyle::Stroke);
        paint.set_stroke_width((1.0 * scale).max(1.0));
        paint.set_color(vg::Color::from_rgb(0x45, 0x47, 0x5A));
        canvas.draw_line(
            (bounds.x, bounds.y + bounds.h - 0.5),
            (bounds.x + bounds.w, bounds.y + bounds.h - 0.5),
            &paint,
        );

        canvas.restore();
    }
}

fn draw_shell_icon(
    canvas: &Canvas,
    fonts: &MonoFonts,
    rect: vg::Rect,
    scale: f32,
    icon: ShellIcon,
    is_active: bool,
) {
    let radius = 3.0 * scale;
    let rrect = vg::RRect::new_rect_xy(rect, radius, radius);

    let (fill, border, fg) = match icon {
        ShellIcon::PowerShell => {
            if is_active {
                (
                    vg::Color::from_rgb(0x01, 0x24, 0x56),
                    vg::Color::from_rgb(0x60, 0xA5, 0xFA),
                    vg::Color::from_rgb(0xFF, 0xFF, 0xFF),
                )
            } else {
                (
                    vg::Color::from_rgb(0x1E, 0x3A, 0x5F),
                    vg::Color::from_rgb(0x3B, 0x5B, 0x8A),
                    vg::Color::from_rgb(0xCB, 0xD5, 0xE1),
                )
            }
        }
        ShellIcon::Bash => {
            if is_active {
                (
                    vg::Color::from_rgb(0x1B, 0x33, 0x28),
                    vg::Color::from_rgb(0xA6, 0xE3, 0xA1),
                    vg::Color::from_rgb(0xA6, 0xE3, 0xA1),
                )
            } else {
                (
                    vg::Color::from_rgb(0x22, 0x2B, 0x2A),
                    vg::Color::from_rgb(0x5B, 0x7A, 0x62),
                    vg::Color::from_rgb(0x7A, 0x9E, 0x80),
                )
            }
        }
        ShellIcon::Cmd => {
            if is_active {
                (
                    vg::Color::from_rgb(0x11, 0x11, 0x1B),
                    vg::Color::from_rgb(0xBA, 0xC2, 0xDE),
                    vg::Color::from_rgb(0xCD, 0xD6, 0xF4),
                )
            } else {
                (
                    vg::Color::from_rgb(0x11, 0x11, 0x1B),
                    vg::Color::from_rgb(0x58, 0x5B, 0x70),
                    vg::Color::from_rgb(0x7F, 0x84, 0x9C),
                )
            }
        }
        ShellIcon::Zsh => {
            if is_active {
                (
                    vg::Color::from_rgb(0x2E, 0x22, 0x42),
                    vg::Color::from_rgb(0xCB, 0xA6, 0xF7),
                    vg::Color::from_rgb(0xCB, 0xA6, 0xF7),
                )
            } else {
                (
                    vg::Color::from_rgb(0x26, 0x23, 0x35),
                    vg::Color::from_rgb(0x7A, 0x6A, 0x96),
                    vg::Color::from_rgb(0x9A, 0x86, 0xB8),
                )
            }
        }
        ShellIcon::Fish => {
            if is_active {
                (
                    vg::Color::from_rgb(0x3B, 0x28, 0x20),
                    vg::Color::from_rgb(0xFA, 0xB3, 0x87),
                    vg::Color::from_rgb(0xFA, 0xB3, 0x87),
                )
            } else {
                (
                    vg::Color::from_rgb(0x2D, 0x26, 0x24),
                    vg::Color::from_rgb(0x8C, 0x6B, 0x5A),
                    vg::Color::from_rgb(0x9E, 0x7A, 0x65),
                )
            }
        }
        ShellIcon::Generic => {
            if is_active {
                (
                    vg::Color::from_rgb(0x31, 0x32, 0x44),
                    vg::Color::from_rgb(0x89, 0xB4, 0xFA),
                    vg::Color::from_rgb(0xE2, 0xE8, 0xF0),
                )
            } else {
                (
                    vg::Color::from_rgb(0x25, 0x26, 0x34),
                    vg::Color::from_rgb(0x58, 0x5B, 0x70),
                    vg::Color::from_rgb(0x94, 0xA3, 0xB8),
                )
            }
        }
    };

    let mut paint = vg::Paint::default();
    paint.set_anti_alias(true);
    paint.set_style(vg::PaintStyle::Fill);
    paint.set_color(fill);
    canvas.draw_rrect(rrect, &paint);

    paint.set_style(vg::PaintStyle::Stroke);
    paint.set_stroke_width((1.0 * scale).max(1.0));
    paint.set_color(border);
    canvas.draw_rrect(rrect, &paint);

    let cx = (rect.left + rect.right) * 0.5;
    let cy = (rect.top + rect.bottom) * 0.5;

    match icon {
        ShellIcon::PowerShell | ShellIcon::Generic => {
            paint.set_style(vg::PaintStyle::Stroke);
            paint.set_stroke_width((1.4 * scale).max(1.2));
            paint.set_stroke_cap(vg::PaintCap::Round);
            paint.set_stroke_join(vg::PaintJoin::Round);
            paint.set_color(fg);

            let mut pb = vg::PathBuilder::new();
            // `>` chevron
            pb.move_to((cx - 4.4 * scale, cy - 3.0 * scale));
            pb.line_to((cx - 1.0 * scale, cy));
            pb.line_to((cx - 4.4 * scale, cy + 3.0 * scale));
            // `_` underscore
            pb.move_to((cx + 0.6 * scale, cy + 3.0 * scale));
            pb.line_to((cx + 4.4 * scale, cy + 3.0 * scale));
            let path = pb.detach();
            canvas.draw_path(&path, &paint);
        }
        ShellIcon::Fish => {
            paint.set_style(vg::PaintStyle::Stroke);
            paint.set_stroke_width((1.3 * scale).max(1.1));
            paint.set_stroke_cap(vg::PaintCap::Round);
            paint.set_stroke_join(vg::PaintJoin::Round);
            paint.set_color(fg);

            let mut pb = vg::PathBuilder::new();
            // Simple stylized fish silhouette facing right (`><>`)
            pb.move_to((cx - 5.0 * scale, cy - 2.4 * scale));
            pb.line_to((cx - 2.4 * scale, cy));
            pb.line_to((cx - 5.0 * scale, cy + 2.4 * scale));
            pb.move_to((cx - 2.4 * scale, cy));
            pb.quad_to(
                (cx + 1.2 * scale, cy - 4.0 * scale),
                (cx + 4.8 * scale, cy),
            );
            pb.quad_to(
                (cx + 1.2 * scale, cy + 4.0 * scale),
                (cx - 2.4 * scale, cy),
            );
            let path = pb.detach();
            canvas.draw_path(&path, &paint);
        }
        ShellIcon::Bash | ShellIcon::Cmd | ShellIcon::Zsh => {
            let glyph = match icon {
                ShellIcon::Bash => "$_",
                ShellIcon::Cmd => ">_",
                ShellIcon::Zsh => "%",
                _ => "",
            };
            let (_, bold, _, _, _, glyph_h, glyph_baseline) = fonts.fonts_for_size(8.5 * scale);
            let glyph_w = bold.measure_str(glyph, None).0;
            let gx = cx - glyph_w * 0.5;
            let gy = rect.top + (rect.height() - glyph_h) * 0.5 + glyph_baseline;
            paint.set_style(vg::PaintStyle::Fill);
            paint.set_color(fg);
            canvas.draw_str(glyph, (gx, gy), &bold, &paint);
        }
    }
}

fn compute_tab_layout(bounds: BoundingBox, scale: f32, tab_count: usize) -> TabRects {
    let plus_w = 30.0 * scale;
    let avail_w = (bounds.w - plus_w).max(0.0);
    let max_tab_w = 220.0 * scale;
    let min_tab_w = 72.0 * scale;
    let tab_w = if tab_count == 0 {
        0.0
    } else {
        (avail_w / tab_count as f32).clamp(min_tab_w, max_tab_w)
    };
    let close_w = 22.0 * scale;

    let mut tabs = Vec::with_capacity(tab_count);
    let mut x = bounds.x;
    for _ in 0..tab_count {
        let tab_rect = vg::Rect::from_xywh(x, bounds.y, tab_w, bounds.h);
        let close_rect = vg::Rect::from_xywh(
            (x + tab_w - close_w - 2.0 * scale).max(x),
            bounds.y,
            close_w,
            bounds.h,
        );
        tabs.push((tab_rect, close_rect));
        x += tab_w;
    }

    let plus_rect = vg::Rect::from_xywh(x, bounds.y, plus_w, bounds.h);
    TabRects { tabs, plus_rect }
}

fn contains(rect: &vg::Rect, x: f32, y: f32) -> bool {
    x >= rect.left && x <= rect.right && y >= rect.top && y <= rect.bottom
}

fn truncate_label(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if s.chars().count() <= max_chars {
        return s.to_owned();
    }
    if max_chars == 1 {
        return "…".to_owned();
    }
    let mut out: String = s.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}
