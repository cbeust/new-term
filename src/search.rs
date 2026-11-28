use libghostty_vt::Terminal;
use libghostty_vt::screen::CellWide;
use libghostty_vt::terminal::{Point, PointCoordinate};
use vizia::prelude::{BoundingBox, Canvas};
use vizia::vg;

use crate::fonts::MonoFonts;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchMatch {
    pub screen_y: u64,
    pub start_col: u16,
    pub end_col: u16,
}

#[derive(Default)]
pub struct SearchState {
    open: bool,
    query: String,
    matches: Vec<SearchMatch>,
    current: usize,
}

impl SearchState {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self, terminal: &Terminal<'_, '_>) -> Option<u64> {
        self.open = true;
        self.recompute(terminal)
    }

    pub fn close(&mut self) {
        self.open = false;
        self.matches.clear();
        self.current = 0;
    }

    pub fn push_char(&mut self, ch: char, terminal: &Terminal<'_, '_>) -> Option<u64> {
        self.query.push(ch);
        self.recompute(terminal)
    }

    pub fn push_str(&mut self, s: &str, terminal: &Terminal<'_, '_>) -> Option<u64> {
        let sanitized: String = s
            .chars()
            .filter(|ch| !ch.is_control())
            .collect();
        if sanitized.is_empty() {
            return None;
        }
        self.query.push_str(&sanitized);
        self.recompute(terminal)
    }

    pub fn backspace(&mut self, terminal: &Terminal<'_, '_>) -> Option<u64> {
        self.query.pop();
        self.recompute(terminal)
    }

    pub fn next_match(&mut self) -> Option<u64> {
        if self.matches.is_empty() {
            return None;
        }
        self.current = (self.current + 1) % self.matches.len();
        Some(self.matches[self.current].screen_y)
    }

    pub fn prev_match(&mut self) -> Option<u64> {
        if self.matches.is_empty() {
            return None;
        }
        self.current = (self.current + self.matches.len() - 1) % self.matches.len();
        Some(self.matches[self.current].screen_y)
    }

    pub fn matches(&self) -> &[SearchMatch] {
        &self.matches
    }

    pub fn current_index(&self) -> usize {
        self.current
    }

    fn recompute(&mut self, terminal: &Terminal<'_, '_>) -> Option<u64> {
        if self.query.is_empty() {
            self.matches.clear();
            self.current = 0;
            return None;
        }
        self.matches = find_matches_in_terminal(terminal, &self.query);
        if self.matches.is_empty() {
            self.current = 0;
            None
        } else {
            // Jump to the most recent match by default.
            self.current = self.matches.len() - 1;
            Some(self.matches[self.current].screen_y)
        }
    }

    /// Draw the floating search text field box at the top-right of the terminal viewport.
    pub fn draw_box(&self, canvas: &Canvas, bounds: BoundingBox, scale: f32, fonts: &MonoFonts) {
        if !self.open || bounds.w <= 0.0 || bounds.h <= 0.0 {
            return;
        }

        let size_px = 13.5 * scale;
        let (regular, bold, _, _, _cell_w, cell_h, baseline) = fonts.fonts_for_size(size_px);

        let margin = 10.0 * scale;
        let pad_x = 10.0 * scale;
        let box_h = (cell_h + 14.0 * scale).max(32.0 * scale);
        let box_w = (340.0 * scale).min((bounds.w - margin * 2.0).max(160.0 * scale));
        let box_x = bounds.x + bounds.w - box_w - margin;
        let box_y = bounds.y + margin;

        let rect = vg::Rect::from_xywh(box_x, box_y, box_w, box_h);
        let rrect = vg::RRect::new_rect_xy(rect, 6.0 * scale, 6.0 * scale);

        let mut paint = vg::Paint::default();
        paint.set_anti_alias(true);

        // Background
        paint.set_style(vg::PaintStyle::Fill);
        paint.set_color(vg::Color::from_argb(242, 0x18, 0x18, 0x25));
        canvas.draw_rrect(rrect, &paint);

        // Border
        paint.set_style(vg::PaintStyle::Stroke);
        paint.set_stroke_width((1.5 * scale).max(1.0));
        paint.set_color(vg::Color::from_rgb(0x89, 0xB4, 0xFA));
        canvas.draw_rrect(rrect, &paint);

        let text_top = box_y + (box_h - cell_h) * 0.5;
        let text_y = text_top + baseline;

        // "Find:" label
        let label = "Find:";
        let label_w = bold.measure_str(label, None).0;
        paint.set_style(vg::PaintStyle::Fill);
        paint.set_color(vg::Color::from_rgb(0x89, 0xB4, 0xFA));
        canvas.draw_str(label, (box_x + pad_x, text_y), &bold, &paint);

        // Match count badge on the right
        let count_str = if self.query.is_empty() {
            String::new()
        } else if self.matches.is_empty() {
            "0/0".to_owned()
        } else {
            format!("{}/{}", self.current + 1, self.matches.len())
        };
        let count_w = if count_str.is_empty() {
            0.0
        } else {
            regular.measure_str(&count_str, None).0 + 8.0 * scale
        };
        if !count_str.is_empty() {
            paint.set_color(if self.matches.is_empty() {
                vg::Color::from_rgb(0xF3, 0x8B, 0xA8)
            } else {
                vg::Color::from_rgb(0xA6, 0xAD, 0xC8)
            });
            canvas.draw_str(
                &count_str,
                (box_x + box_w - pad_x - regular.measure_str(&count_str, None).0, text_y),
                &regular,
                &paint,
            );
        }

        // Input field region
        let field_x = box_x + pad_x + label_w + 8.0 * scale;
        let field_w = (box_x + box_w - pad_x - count_w - field_x).max(20.0 * scale);
        canvas.save();
        canvas.clip_rect(
            vg::Rect::from_xywh(field_x, box_y, field_w, box_h),
            None,
            Some(false),
        );

        let query_w = regular.measure_str(&self.query, None).0;
        let scroll_x = (query_w - field_w + 4.0 * scale).max(0.0);

        if self.query.is_empty() {
            paint.set_color(vg::Color::from_rgb(0x6C, 0x70, 0x86));
            canvas.draw_str("Search...", (field_x, text_y), &regular, &paint);
        } else {
            paint.set_color(vg::Color::from_rgb(0xCD, 0xD6, 0xF4));
            canvas.draw_str(&self.query, (field_x - scroll_x, text_y), &regular, &paint);
        }

        // Caret
        let caret_x = field_x + query_w - scroll_x;
        paint.set_style(vg::PaintStyle::Stroke);
        paint.set_stroke_width((1.5 * scale).max(1.0));
        paint.set_color(vg::Color::from_rgb(0xF5, 0xE0, 0xDC));
        canvas.draw_line((caret_x, text_top), (caret_x, text_top + cell_h), &paint);

        canvas.restore();
    }
}

/// Find all case-insensitive occurrences of `query` across the terminal's scrollback and active screen.
pub fn find_matches_in_terminal(terminal: &Terminal<'_, '_>, query: &str) -> Vec<SearchMatch> {
    let needle: Vec<char> = query.to_lowercase().chars().collect();
    if needle.is_empty() {
        return Vec::new();
    }

    let Ok(cols) = terminal.cols() else {
        return Vec::new();
    };
    let Ok(active_rows) = terminal.rows() else {
        return Vec::new();
    };
    let scrollback_rows = terminal.scrollback_rows().unwrap_or(0) as u64;
    let total_rows = scrollback_rows + u64::from(active_rows);

    let mut results = Vec::new();
    let mut row_chars: Vec<(u16, char)> = Vec::with_capacity(usize::from(cols));
    let mut buf = ['\0'; 16];

    for screen_y in 0..total_rows {
        let Ok(y_u32) = u32::try_from(screen_y) else {
            break;
        };
        row_chars.clear();
        for x in 0..cols {
            let Ok(grid_ref) = terminal.grid_ref(Point::Screen(PointCoordinate { x, y: y_u32 }))
            else {
                row_chars.push((x, ' '));
                continue;
            };
            if let Ok(cell) = grid_ref.cell()
                && cell.wide().ok() == Some(CellWide::SpacerTail)
            {
                continue;
            }
            let ch = match grid_ref.graphemes(&mut buf) {
                Ok(n) if n > 0 => buf[0].to_lowercase().next().unwrap_or(buf[0]),
                _ => ' ',
            };
            row_chars.push((x, ch));
        }

        if row_chars.len() < needle.len() {
            continue;
        }
        let mut i = 0;
        while i + needle.len() <= row_chars.len() {
            if (0..needle.len()).all(|j| row_chars[i + j].1 == needle[j]) {
                let start_col = row_chars[i].0;
                let end_col = row_chars[i + needle.len() - 1].0 + 1;
                results.push(SearchMatch {
                    screen_y,
                    start_col,
                    end_col,
                });
                i += needle.len();
            } else {
                i += 1;
            }
        }
    }

    results
}

#[cfg(test)]
mod tests {
    use super::*;
    use libghostty_vt::TerminalOptions;

    #[test]
    fn search_finds_case_insensitive_matches_and_cycles() {
        let mut terminal = Terminal::new(TerminalOptions {
            cols: 40,
            rows: 5,
            max_scrollback: 100,
        })
        .unwrap();
        terminal.vt_write(b"Hello world\r\nfoo bar hello\r\nHELLO again\r\n");

        let mut search = SearchState::default();
        assert!(!search.is_open());

        search.open(&terminal);
        assert!(search.is_open());

        let y = search.push_str("hello", &terminal).expect("should match");
        assert_eq!(search.matches().len(), 3);
        assert_eq!(search.current_index(), 2);
        assert_eq!(y, 2);

        // Next wraps to match 0.
        assert_eq!(search.next_match(), Some(0));
        assert_eq!(search.current_index(), 0);

        // Prev wraps back to match 2.
        assert_eq!(search.prev_match(), Some(2));
        assert_eq!(search.current_index(), 2);

        // Backspace narrows query to "hell" -> still 3 matches.
        search.backspace(&terminal);
        assert_eq!(search.matches().len(), 3);

        search.close();
        assert!(!search.is_open());
        assert!(search.matches().is_empty());
    }
}
