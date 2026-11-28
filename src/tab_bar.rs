use vizia::prelude::*;
use vizia::vg;

use crate::TerminalEvent;
use crate::fonts::MonoFonts;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TabSummary {
    pub title: String,
    pub running: bool,
}

pub(crate) enum TabBarEvent {
    SetOutputEntity(Entity),
    Sync {
        tabs: Vec<TabSummary>,
        active: usize,
    },
}

struct TabRects {
    tabs: Vec<(vg::Rect, vg::Rect)>, // (tab_rect, close_rect)
    plus_rect: vg::Rect,
}

/// Top tab bar displaying open terminal tabs with click-to-switch, close (`×`), and new (`+`) buttons.
pub struct TabBarView {
    output_entity: Option<Entity>,
    tabs: Vec<TabSummary>,
    active: usize,
    fonts: MonoFonts,
    base_font_size: f32,
}

impl TabBarView {
    pub fn new(cx: &mut Context, initial_title: String) -> Handle<'_, Self> {
        Self {
            output_entity: None,
            tabs: vec![TabSummary {
                title: initial_title,
                running: false,
            }],
            active: 0,
            fonts: MonoFonts::load(),
            base_font_size: 13.0,
        }
        .build(cx, |_| {})
        .width(Stretch(1.0))
        .height(Pixels(28.0))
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
                if self.tabs != *tabs || self.active != *active {
                    self.tabs = tabs.clone();
                    self.active = *active;
                    cx.needs_redraw();
                }
            }
        });

        event.map(|window_event, _| {
            if let WindowEvent::MouseDown(MouseButton::Left) = window_event
                && let Some(output_entity) = self.output_entity
            {
                let bounds = cx.bounds();
                let scale = cx.scale_factor().max(1.0);
                let mx = cx.mouse().cursor_x;
                let my = cx.mouse().cursor_y;
                let layout = compute_tab_layout(bounds, scale, self.tabs.len());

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

            // Title text (prefixed with index and optional running indicator).
            let pad_x = 10.0 * scale;
            let text_left = tab_rect.left + pad_x;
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

            // Close button (`×`).
            let close_w = regular.measure_str("×", None).0;
            let close_x = close_rect.left + (close_rect.width() - close_w) * 0.5;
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
