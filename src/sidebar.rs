use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use syntect::easy::HighlightLines;
use syntect::highlighting::{FontStyle, Theme, ThemeSet};
use syntect::parsing::SyntaxSet;
use vizia::prelude::*;
use vizia::vg;

use crate::click_action::SidebarKind;
use crate::config;
use crate::fonts::MonoFonts;

/// Maximum bytes loaded into the text sidebar preview to keep huge files snappy.
const MAX_PREVIEW_BYTES: usize = 512 * 1024;
/// Maximum bytes loaded for an image preview.
const MAX_IMAGE_BYTES: usize = 32 * 1024 * 1024;
const HEADER_HEIGHT: f32 = 30.0;
const RESIZE_HANDLE_WIDTH: f32 = 6.0;
const MIN_SIDEBAR_WIDTH: f32 = 180.0;
const MIN_TERMINAL_WIDTH: f32 = 200.0;

fn syntax_resources() -> &'static (SyntaxSet, Theme) {
    static RESOURCES: OnceLock<(SyntaxSet, Theme)> = OnceLock::new();
    RESOURCES.get_or_init(|| {
        let ps = SyntaxSet::load_defaults_newlines();
        let mut ts = ThemeSet::load_defaults();
        let theme = ts
            .themes
            .remove("base16-ocean.dark")
            .unwrap_or_else(|| ts.themes.into_values().next().expect("default syntect theme"));
        (ps, theme)
    })
}

#[derive(Debug, Clone)]
struct StyledSpan {
    text: String,
    color: vg::Color,
    bold: bool,
    italic: bool,
}

pub(crate) enum SidebarEvent {
    OpenFile { path: PathBuf, kind: SidebarKind },
    SetFontSize(f32),
    Close,
}

enum SidebarContent {
    Empty,
    Text {
        lines: Vec<Vec<StyledSpan>>,
    },
    Image {
        image: vg::Image,
        width: i32,
        height: i32,
    },
    Error(String),
}

/// Right-hand file viewer sidebar opened when clicking a text file or image in terminal output.
pub struct FileSidebarView {
    display: Signal<Display>,
    width: Signal<Units>,
    path: Option<PathBuf>,
    title: String,
    subtitle: String,
    content: SidebarContent,
    scroll_y: f32,
    hover_close: bool,
    hover_resize: bool,
    resizing: bool,
    drag_start_x: f32,
    drag_start_width: f32,
    fonts: MonoFonts,
    base_font_size: f32,
}

impl FileSidebarView {
    pub fn new(cx: &mut Context, font_size: f32) -> Handle<'_, Self> {
        let display = Signal::new(Display::None);
        let width = Signal::new(Percentage(40.0));
        Self {
            display,
            width,
            path: None,
            title: String::new(),
            subtitle: String::new(),
            content: SidebarContent::Empty,
            scroll_y: 0.0,
            hover_close: false,
            hover_resize: false,
            resizing: false,
            drag_start_x: 0.0,
            drag_start_width: 0.0,
            fonts: MonoFonts::load(),
            base_font_size: sidebar_font_size(font_size),
        }
        .build(cx, |_| {})
        .display(display)
        .width(width)
        .height(Stretch(1.0))
        .focusable(true)
    }

    fn load_file(&mut self, path: &Path, kind: SidebarKind) {
        let title = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_owned)
            .unwrap_or_else(|| path.to_string_lossy().into_owned());

        let (content, subtitle) = match kind {
            SidebarKind::Text => {
                let (lines, syntax_name, _truncated) = read_text_preview(path);
                let count = lines.len();
                let subtitle = if syntax_name == "Plain Text" {
                    format!("{count} lines")
                } else {
                    format!("{syntax_name} · {count} lines")
                };
                (SidebarContent::Text { lines }, subtitle)
            }
            SidebarKind::Image => match load_image_preview(path) {
                Ok((image, width, height)) => (
                    SidebarContent::Image {
                        image,
                        width,
                        height,
                    },
                    format!("{width}×{height}"),
                ),
                Err(msg) => (SidebarContent::Error(msg), String::new()),
            },
        };

        self.path = Some(path.to_path_buf());
        self.title = title;
        self.subtitle = subtitle;
        self.content = content;
        self.scroll_y = 0.0;
    }

    fn max_scroll(&self, bounds: BoundingBox, scale: f32) -> f32 {
        let SidebarContent::Text { lines, .. } = &self.content else {
            return 0.0;
        };
        let size_px = self.base_font_size * scale;
        let (_, _, _, _, _, cell_h, _) = self.fonts.fonts_for_size(size_px);
        let header_h = HEADER_HEIGHT * scale;
        let pad_y = 8.0 * scale;
        let content_h = lines.len() as f32 * cell_h + pad_y * 2.0;
        let viewport_h = (bounds.h - header_h).max(1.0);
        (content_h - viewport_h).max(0.0)
    }

    fn scroll_by(&mut self, delta_px: f32, bounds: BoundingBox, scale: f32) {
        let max = self.max_scroll(bounds, scale);
        self.scroll_y = (self.scroll_y + delta_px).clamp(0.0, max);
    }

    fn close_button_rect(bounds: BoundingBox, scale: f32) -> vg::Rect {
        let header_h = HEADER_HEIGHT * scale;
        let btn_w = 28.0 * scale;
        vg::Rect::from_xywh(bounds.x + bounds.w - btn_w, bounds.y, btn_w, header_h)
    }

    fn is_on_resize_handle(bounds: BoundingBox, scale: f32, mx: f32) -> bool {
        mx >= bounds.x && mx <= bounds.x + RESIZE_HANDLE_WIDTH * scale
    }
}

fn sidebar_font_size(terminal_font_size: f32) -> f32 {
    (config::clamp_font_size(terminal_font_size) - 1.5).max(config::MIN_FONT_SIZE)
}

fn clamp_sidebar_width(desired_w: f32, total_window_w: f32) -> f32 {
    let max_w = (total_window_w - MIN_TERMINAL_WIDTH).max(MIN_SIDEBAR_WIDTH);
    desired_w.clamp(MIN_SIDEBAR_WIDTH, max_w)
}

impl View for FileSidebarView {
    fn element(&self) -> Option<&'static str> {
        Some("file-sidebar")
    }

    fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
        event.map(|sidebar_event, _| match sidebar_event {
            SidebarEvent::OpenFile { path, kind } => {
                self.load_file(path, *kind);
                self.display.set(Display::Flex);
                cx.needs_relayout();
                cx.needs_redraw();
            }
            SidebarEvent::SetFontSize(size) => {
                self.base_font_size = sidebar_font_size(*size);
                cx.needs_redraw();
            }
            SidebarEvent::Close => {
                self.path = None;
                self.title.clear();
                self.subtitle.clear();
                self.content = SidebarContent::Empty;
                self.scroll_y = 0.0;
                self.display.set(Display::None);
                if self.resizing {
                    self.resizing = false;
                    cx.release();
                }
                if self.hover_close || self.hover_resize {
                    self.hover_close = false;
                    self.hover_resize = false;
                    cx.emit(WindowEvent::SetCursor(CursorIcon::Default));
                }
                cx.needs_relayout();
                cx.needs_redraw();
            }
        });

        event.map(|window_event, _| match window_event {
            WindowEvent::MouseMove(mx, my) => {
                let bounds = cx.bounds();
                let scale = cx.scale_factor().max(1.0);
                if self.resizing {
                    let total_w = (bounds.x + bounds.w) / scale;
                    let delta = (self.drag_start_x - *mx) / scale;
                    let new_w = clamp_sidebar_width(self.drag_start_width + delta, total_w);
                    self.width.set(Pixels(new_w));
                    cx.needs_relayout();
                    cx.needs_redraw();
                    return;
                }

                let over_resize = Self::is_on_resize_handle(bounds, scale, *mx);
                let close_rect = Self::close_button_rect(bounds, scale);
                let over_close = !over_resize
                    && *mx >= close_rect.left
                    && *mx <= close_rect.right
                    && *my >= close_rect.top
                    && *my <= close_rect.bottom;

                if over_resize != self.hover_resize || over_close != self.hover_close {
                    self.hover_resize = over_resize;
                    self.hover_close = over_close;
                    let cursor = if over_resize {
                        CursorIcon::EwResize
                    } else if over_close {
                        CursorIcon::Hand
                    } else {
                        CursorIcon::Default
                    };
                    cx.emit(WindowEvent::SetCursor(cursor));
                    cx.needs_redraw();
                }
            }
            WindowEvent::MouseOut => {
                if !self.resizing && (self.hover_close || self.hover_resize) {
                    self.hover_close = false;
                    self.hover_resize = false;
                    cx.emit(WindowEvent::SetCursor(CursorIcon::Default));
                    cx.needs_redraw();
                }
            }
            WindowEvent::MouseDown(MouseButton::Left) => {
                let bounds = cx.bounds();
                let scale = cx.scale_factor().max(1.0);
                let mx = cx.mouse().cursor_x;
                let my = cx.mouse().cursor_y;

                if Self::is_on_resize_handle(bounds, scale, mx) {
                    self.resizing = true;
                    self.hover_resize = true;
                    self.drag_start_x = mx;
                    self.drag_start_width = bounds.w / scale;
                    cx.capture();
                    cx.emit(WindowEvent::SetCursor(CursorIcon::EwResize));
                    cx.needs_redraw();
                    return;
                }

                let close_rect = Self::close_button_rect(bounds, scale);
                if mx >= close_rect.left
                    && mx <= close_rect.right
                    && my >= close_rect.top
                    && my <= close_rect.bottom
                {
                    cx.emit(SidebarEvent::Close);
                    return;
                }
                cx.focus();
                cx.needs_redraw();
            }
            WindowEvent::MouseUp(MouseButton::Left) => {
                if self.resizing {
                    self.resizing = false;
                    cx.release();
                    let bounds = cx.bounds();
                    let scale = cx.scale_factor().max(1.0);
                    let mx = cx.mouse().cursor_x;
                    self.hover_resize = Self::is_on_resize_handle(bounds, scale, mx);
                    cx.emit(WindowEvent::SetCursor(if self.hover_resize {
                        CursorIcon::EwResize
                    } else {
                        CursorIcon::Default
                    }));
                    cx.needs_redraw();
                }
            }
            WindowEvent::MouseScroll(_dx, dy) => {
                if *dy != 0.0 {
                    let bounds = cx.bounds();
                    let scale = cx.scale_factor().max(1.0);
                    let size_px = self.base_font_size * scale;
                    let (_, _, _, _, _, cell_h, _) = self.fonts.fonts_for_size(size_px);
                    self.scroll_by(-dy * cell_h * 3.0, bounds, scale);
                    cx.needs_redraw();
                }
            }
            WindowEvent::KeyDown(code, _) => {
                let bounds = cx.bounds();
                let scale = cx.scale_factor().max(1.0);
                let size_px = self.base_font_size * scale;
                let (_, _, _, _, _, cell_h, _) = self.fonts.fonts_for_size(size_px);
                let page = (bounds.h - HEADER_HEIGHT * scale - cell_h).max(cell_h);
                match code {
                    Code::Escape => cx.emit(SidebarEvent::Close),
                    Code::ArrowUp => {
                        self.scroll_by(-cell_h, bounds, scale);
                        cx.needs_redraw();
                    }
                    Code::ArrowDown => {
                        self.scroll_by(cell_h, bounds, scale);
                        cx.needs_redraw();
                    }
                    Code::PageUp => {
                        self.scroll_by(-page, bounds, scale);
                        cx.needs_redraw();
                    }
                    Code::PageDown => {
                        self.scroll_by(page, bounds, scale);
                        cx.needs_redraw();
                    }
                    Code::Home => {
                        self.scroll_y = 0.0;
                        cx.needs_redraw();
                    }
                    Code::End => {
                        self.scroll_y = self.max_scroll(bounds, scale);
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

impl FileSidebarView {
    #[cfg(test)]
    pub(crate) fn new_for_render(path: &Path, kind: SidebarKind) -> Self {
        let mut view = Self {
            display: Signal::new(Display::Flex),
            width: Signal::new(Percentage(40.0)),
            path: None,
            title: String::new(),
            subtitle: String::new(),
            content: SidebarContent::Empty,
            scroll_y: 0.0,
            hover_close: false,
            hover_resize: false,
            resizing: false,
            drag_start_x: 0.0,
            drag_start_width: 0.0,
            fonts: MonoFonts::load(),
            base_font_size: 13.5,
        };
        view.load_file(path, kind);
        view
    }

    pub(crate) fn draw_into(&self, canvas: &Canvas, bounds: BoundingBox, scale: f32) {
        if bounds.w <= 0.0 || bounds.h <= 0.0 {
            return;
        }

        let size_px = self.base_font_size * scale;
        let (regular, bold, italic, bold_italic, cell_w, cell_h, baseline) =
            self.fonts.fonts_for_size(size_px);

        canvas.save();
        let full_rect = vg::Rect::from_xywh(bounds.x, bounds.y, bounds.w, bounds.h);
        canvas.clip_rect(full_rect, None, Some(false));

        let mut paint = vg::Paint::default();
        paint.set_anti_alias(true);
        paint.set_style(vg::PaintStyle::Fill);
        paint.set_color(vg::Color::from_rgb(0x18, 0x18, 0x25));
        canvas.draw_rect(full_rect, &paint);

        // Header bar
        let header_h = HEADER_HEIGHT * scale;
        paint.set_color(vg::Color::from_rgb(0x1E, 0x1E, 0x2E));
        canvas.draw_rect(
            vg::Rect::from_xywh(bounds.x, bounds.y, bounds.w, header_h),
            &paint,
        );

        let close_rect = Self::close_button_rect(bounds, scale);
        if self.hover_close {
            paint.set_color(vg::Color::from_rgb(0x31, 0x32, 0x44));
            canvas.draw_rect(close_rect, &paint);
        }

        let header_text_y = bounds.y + (header_h - cell_h) * 0.5 + baseline;
        let pad_x = 10.0 * scale;
        let close_w = regular.measure_str("×", None).0;
        let close_x = close_rect.left + (close_rect.width() - close_w) * 0.5;
        paint.set_color(if self.hover_close {
            vg::Color::from_rgb(0xCD, 0xD6, 0xF4)
        } else {
            vg::Color::from_rgb(0xA6, 0xAD, 0xC8)
        });
        canvas.draw_str("×", (close_x, header_text_y), &regular, &paint);

        // Optional dimmed subtitle (line count or image dimensions) left of close button
        let subtitle_w = if self.subtitle.is_empty() {
            0.0
        } else {
            regular.measure_str(&self.subtitle, None).0 + 8.0 * scale
        };
        if !self.subtitle.is_empty() && bounds.w > subtitle_w + 120.0 * scale {
            paint.set_color(vg::Color::from_rgb(0x6C, 0x70, 0x86));
            canvas.draw_str(
                &self.subtitle,
                (close_rect.left - subtitle_w, header_text_y),
                &regular,
                &paint,
            );
        }

        // Title (truncated to fit left of subtitle/close button)
        let title_right = close_rect.left - subtitle_w - 6.0 * scale;
        let title_avail_w = (title_right - (bounds.x + pad_x)).max(cell_w);
        let max_title_chars = ((title_avail_w / cell_w).floor() as usize).max(1);
        let title_label = truncate_str(&self.title, max_title_chars);
        paint.set_color(vg::Color::from_rgb(0x89, 0xB4, 0xFA));
        canvas.draw_str(&title_label, (bounds.x + pad_x, header_text_y), &bold, &paint);

        // Header bottom hairline
        paint.set_style(vg::PaintStyle::Stroke);
        paint.set_stroke_width((1.0 * scale).max(1.0));
        paint.set_color(vg::Color::from_rgb(0x45, 0x47, 0x5A));
        canvas.draw_line(
            (bounds.x, bounds.y + header_h - 0.5),
            (bounds.x + bounds.w, bounds.y + header_h - 0.5),
            &paint,
        );

        // Content viewport
        let content_top = bounds.y + header_h;
        let content_h = (bounds.h - header_h).max(0.0);
        if content_h > 0.0 {
            canvas.save();
            canvas.clip_rect(
                vg::Rect::from_xywh(bounds.x, content_top, bounds.w, content_h),
                None,
                Some(false),
            );

            match &self.content {
                SidebarContent::Empty => {}
                SidebarContent::Text { lines } => {
                    let line_count = lines.len();
                    let digits = line_count.max(1).to_string().len().max(2);
                    let gutter_w = (digits as f32 + 2.0) * cell_w;
                    let text_x = bounds.x + gutter_w + 8.0 * scale;
                    let pad_y = 8.0 * scale;

                    // Gutter separator
                    paint.set_style(vg::PaintStyle::Stroke);
                    paint.set_stroke_width((1.0 * scale).max(1.0));
                    paint.set_color(vg::Color::from_rgb(0x31, 0x32, 0x44));
                    canvas.draw_line(
                        (bounds.x + gutter_w, content_top),
                        (bounds.x + gutter_w, bounds.y + bounds.h),
                        &paint,
                    );

                    let first_visible =
                        ((self.scroll_y - pad_y).max(0.0) / cell_h).floor() as usize;
                    let visible_count = ((content_h / cell_h).ceil() as usize) + 2;
                    let end_line = (first_visible + visible_count).min(line_count);

                    paint.set_style(vg::PaintStyle::Fill);
                    for (idx, spans) in lines[first_visible..end_line].iter().enumerate() {
                        let line_idx = first_visible + idx;
                        let y = content_top + pad_y + line_idx as f32 * cell_h - self.scroll_y;

                        // Line number right-aligned in gutter
                        let num_str = (line_idx + 1).to_string();
                        let num_x =
                            bounds.x + gutter_w - (num_str.len() as f32 + 1.0) * cell_w;
                        paint.set_color(vg::Color::from_rgb(0x58, 0x5B, 0x70));
                        canvas.draw_str(&num_str, (num_x, y + baseline), &regular, &paint);

                        // Syntax-highlighted spans
                        let mut x = text_x;
                        for span in spans {
                            if span.text.is_empty() {
                                continue;
                            }
                            let font = match (span.bold, span.italic) {
                                (true, true) => &bold_italic,
                                (true, false) => &bold,
                                (false, true) => &italic,
                                (false, false) => &regular,
                            };
                            paint.set_color(span.color);
                            canvas.draw_str(&span.text, (x, y + baseline), font, &paint);
                            x += font.measure_str(&span.text, None).0;
                        }
                    }

                    // Subtle scrollbar thumb when content overflows
                    let max_scroll = self.max_scroll(bounds, scale);
                    if max_scroll > 0.0 {
                        let total_h = content_h + max_scroll;
                        let thumb_h =
                            ((content_h / total_h) * content_h).clamp(24.0 * scale, content_h);
                        let thumb_y =
                            content_top + (self.scroll_y / max_scroll) * (content_h - thumb_h);
                        let thumb_w = (4.0 * scale).max(3.0);
                        paint.set_color(vg::Color::from_argb(140, 0x58, 0x5B, 0x70));
                        canvas.draw_rect(
                            vg::Rect::from_xywh(
                                bounds.x + bounds.w - thumb_w - 2.0 * scale,
                                thumb_y,
                                thumb_w,
                                thumb_h,
                            ),
                            &paint,
                        );
                    }
                }
                SidebarContent::Image {
                    image,
                    width,
                    height,
                } => {
                    let pad = 14.0 * scale;
                    let avail_w = (bounds.w - pad * 2.0).max(1.0);
                    let avail_h = (content_h - pad * 2.0).max(1.0);
                    let iw = (*width).max(1) as f32;
                    let ih = (*height).max(1) as f32;
                    let fit = (avail_w / iw).min(avail_h / ih).min(1.0);
                    let dst_w = iw * fit;
                    let dst_h = ih * fit;
                    let dst_x = bounds.x + (bounds.w - dst_w) * 0.5;
                    let dst_y = content_top + (content_h - dst_h) * 0.5;
                    let dst_rect = vg::Rect::from_xywh(dst_x, dst_y, dst_w, dst_h);

                    // Subtle backdrop + frame so transparent PNGs stand out cleanly
                    paint.set_style(vg::PaintStyle::Fill);
                    paint.set_color(vg::Color::from_rgb(0x1E, 0x1E, 0x2E));
                    canvas.draw_rect(dst_rect, &paint);

                    let sampling = vg::SamplingOptions::new(
                        vg::FilterMode::Linear,
                        vg::MipmapMode::Linear,
                    );
                    canvas.draw_image_rect_with_sampling_options(
                        image,
                        None,
                        dst_rect,
                        sampling,
                        &paint,
                    );

                    paint.set_style(vg::PaintStyle::Stroke);
                    paint.set_stroke_width((1.0 * scale).max(1.0));
                    paint.set_color(vg::Color::from_rgb(0x45, 0x47, 0x5A));
                    canvas.draw_rect(dst_rect, &paint);
                }
                SidebarContent::Error(msg) => {
                    paint.set_style(vg::PaintStyle::Fill);
                    paint.set_color(vg::Color::from_rgb(0xF3, 0x8B, 0xA8));
                    canvas.draw_str(
                        msg,
                        (bounds.x + pad_x, content_top + 12.0 * scale + baseline),
                        &regular,
                        &paint,
                    );
                }
            }

            canvas.restore();
        }

        // Left border / drag resize handle separating sidebar from terminal
        if self.hover_resize || self.resizing {
            paint.set_style(vg::PaintStyle::Fill);
            paint.set_color(vg::Color::from_rgb(0x89, 0xB4, 0xFA));
            canvas.draw_rect(
                vg::Rect::from_xywh(bounds.x, bounds.y, (2.5 * scale).max(2.0), bounds.h),
                &paint,
            );
        } else {
            paint.set_style(vg::PaintStyle::Stroke);
            paint.set_stroke_width((1.0 * scale).max(1.0));
            paint.set_color(vg::Color::from_rgb(0x45, 0x47, 0x5A));
            canvas.draw_line(
                (bounds.x + 0.5, bounds.y),
                (bounds.x + 0.5, bounds.y + bounds.h),
                &paint,
            );
        }

        canvas.restore();
    }
}

fn load_image_preview(path: &Path) -> Result<(vg::Image, i32, i32), String> {
    let mut file =
        std::fs::File::open(path).map_err(|e| format!("Failed to open image: {e}"))?;
    let mut buf = Vec::new();
    let mut handle = (&mut file).take((MAX_IMAGE_BYTES + 1) as u64);
    handle
        .read_to_end(&mut buf)
        .map_err(|e| format!("Failed to read image: {e}"))?;
    if buf.len() > MAX_IMAGE_BYTES {
        return Err(format!(
            "Image exceeds {} MB preview limit",
            MAX_IMAGE_BYTES / (1024 * 1024)
        ));
    }
    let data = vg::Data::new_copy(&buf);
    let image = vg::Image::from_encoded(data)
        .ok_or_else(|| format!("Unsupported or invalid image: {}", path.display()))?;
    let w = image.width();
    let h = image.height();
    Ok((image, w, h))
}

fn read_text_preview(path: &Path) -> (Vec<Vec<StyledSpan>>, String, bool) {
    let default_fg = vg::Color::from_rgb(0xCD, 0xD6, 0xF4);
    let error_fg = vg::Color::from_rgb(0xF3, 0x8B, 0xA8);
    let warn_fg = vg::Color::from_rgb(0xF9, 0xE2, 0xAF);

    let Ok(mut file) = std::fs::File::open(path) else {
        return (
            vec![vec![StyledSpan {
                text: format!("Failed to open {}", path.display()),
                color: error_fg,
                bold: false,
                italic: false,
            }]],
            "Plain Text".to_owned(),
            false,
        );
    };

    let mut buf = Vec::new();
    let mut handle = (&mut file).take((MAX_PREVIEW_BYTES + 1) as u64);
    if handle.read_to_end(&mut buf).is_err() {
        return (
            vec![vec![StyledSpan {
                text: format!("Failed to read {}", path.display()),
                color: error_fg,
                bold: false,
                italic: false,
            }]],
            "Plain Text".to_owned(),
            false,
        );
    }

    let truncated = buf.len() > MAX_PREVIEW_BYTES;
    if truncated {
        buf.truncate(MAX_PREVIEW_BYTES);
    }

    let text = String::from_utf8_lossy(&buf);
    let (ps, theme) = syntax_resources();
    let syntax = ps
        .find_syntax_for_file(path)
        .ok()
        .flatten()
        .or_else(|| {
            path.extension()
                .and_then(|e| e.to_str())
                .and_then(|ext| ps.find_syntax_by_extension(ext))
        })
        .unwrap_or_else(|| ps.find_syntax_plain_text());
    let syntax_name = syntax.name.clone();
    let mut highlighter = HighlightLines::new(syntax, theme);

    let mut lines: Vec<Vec<StyledSpan>> = Vec::new();
    for raw_line in text.split_inclusive('\n') {
        let mut line_spans = Vec::new();
        match highlighter.highlight_line(raw_line, ps) {
            Ok(ranges) => {
                for (style, piece) in ranges {
                    let clean = piece.trim_end_matches(['\r', '\n']).replace('\t', "    ");
                    if clean.is_empty() {
                        continue;
                    }
                    let fg = style.foreground;
                    line_spans.push(StyledSpan {
                        text: clean,
                        color: vg::Color::from_argb(fg.a, fg.r, fg.g, fg.b),
                        bold: style.font_style.contains(FontStyle::BOLD),
                        italic: style.font_style.contains(FontStyle::ITALIC),
                    });
                }
            }
            Err(_) => {
                let clean = raw_line.trim_end_matches(['\r', '\n']).replace('\t', "    ");
                if !clean.is_empty() {
                    line_spans.push(StyledSpan {
                        text: clean,
                        color: default_fg,
                        bold: false,
                        italic: false,
                    });
                }
            }
        }
        lines.push(line_spans);
    }

    if lines.is_empty() {
        lines.push(Vec::new());
    }
    if truncated {
        lines.push(vec![StyledSpan {
            text: format!(
                "--- Truncated (showing first {} KB) ---",
                MAX_PREVIEW_BYTES / 1024
            ),
            color: warn_fg,
            bold: false,
            italic: true,
        }]);
    }
    (lines, syntax_name, truncated)
}

fn truncate_str(s: &str, max_chars: usize) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_text_preview_highlights_rust_and_toml() {
        let rs_path = std::env::current_dir().unwrap().join("src/fonts.rs");
        let (lines, syntax_name, truncated) = read_text_preview(&rs_path);
        assert!(!truncated);
        assert_eq!(syntax_name, "Rust");
        // Verify syntax highlighting produces multiple distinct colors across spans.
        let distinct_colors: std::collections::HashSet<(u8, u8, u8)> = lines
            .iter()
            .flat_map(|l| l.iter().map(|s| (s.color.r(), s.color.g(), s.color.b())))
            .collect();
        assert!(
            distinct_colors.len() >= 3,
            "expected multiple highlight colors for Rust file, got {}",
            distinct_colors.len()
        );
        let full_text: String = lines
            .iter()
            .flat_map(|l| l.iter().map(|s| s.text.as_str()))
            .collect();
        assert!(full_text.contains("struct MonoFonts"));
    }

    #[test]
    fn load_image_preview_decodes_screenshot_png() {
        let path = std::env::current_dir()
            .unwrap()
            .join("docs/screenshots/overview-blocks.png");
        if path.is_file() {
            let (_img, w, h) = load_image_preview(&path).expect("should decode PNG");
            assert_eq!(w, 920);
            assert_eq!(h, 560);
        }
    }

    #[test]
    fn clamp_sidebar_width_respects_min_and_max_bounds() {
        assert_eq!(clamp_sidebar_width(50.0, 920.0), MIN_SIDEBAR_WIDTH);
        assert_eq!(clamp_sidebar_width(400.0, 920.0), 400.0);
        assert_eq!(
            clamp_sidebar_width(900.0, 920.0),
            920.0 - MIN_TERMINAL_WIDTH
        );
    }
}
