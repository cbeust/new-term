use std::path::{Component, Path, PathBuf};

use vizia::prelude::{BoundingBox, Canvas};
use vizia::vg;

use crate::click_action::SidebarKind;
use crate::fonts::UiFont;

/// Actions offered in the right-click file context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileMenuItem {
    OpenFile,
    OpenInDefaultApp,
    RevealInFileManager,
    CopyPath,
}

impl FileMenuItem {
    pub const ALL: [Self; 4] = [
        Self::OpenFile,
        Self::OpenInDefaultApp,
        Self::RevealInFileManager,
        Self::CopyPath,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::OpenFile => "Open file",
            Self::OpenInDefaultApp => "Open in default app",
            Self::RevealInFileManager => "Reveal in File Manager",
            Self::CopyPath => "Copy path",
        }
    }
}

/// Lexically normalize `path` into a clean native path without introducing a Windows `\\?\` prefix.
pub fn clean_native_path(path: &Path) -> PathBuf {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(path)
    } else {
        path.to_path_buf()
    };

    let mut out = PathBuf::new();
    for comp in abs.components() {
        match comp {
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !matches!(
                    out.components().next_back(),
                    None | Some(Component::RootDir | Component::Prefix(_))
                ) {
                    out.pop();
                }
            }
            Component::Normal(part) => out.push(part),
        }
    }
    out
}

/// Floating context menu shown when right-clicking an existing file in terminal output.
#[derive(Debug, Clone)]
pub struct FileContextMenu {
    pub path: PathBuf,
    pub sidebar_kind: Option<SidebarKind>,
    /// Viewport cell span `(row, start_col, end_col)` for the targeted file token.
    pub target_span: (u16, u16, u16),
    anchor_x: f32,
    anchor_y: f32,
    pub hovered: Option<usize>,
}

struct MenuLayout {
    rect: vg::Rect,
    pad_y: f32,
    row_h: f32,
    row_inset_x: f32,
    icon_cx_offset: f32,
    label_x_offset: f32,
}

impl FileContextMenu {
    pub fn new(
        path: PathBuf,
        sidebar_kind: Option<SidebarKind>,
        target_span: (u16, u16, u16),
        anchor_x: f32,
        anchor_y: f32,
    ) -> Self {
        Self {
            path: clean_native_path(&path),
            sidebar_kind,
            target_span,
            anchor_x,
            anchor_y,
            hovered: None,
        }
    }

    pub fn move_down(&mut self) {
        let count = FileMenuItem::ALL.len();
        let next = match self.hovered {
            Some(i) => (i + 1) % count,
            None => 0,
        };
        self.hovered = Some(next);
    }

    pub fn move_up(&mut self) {
        let count = FileMenuItem::ALL.len();
        let prev = match self.hovered {
            Some(0) | None => count - 1,
            Some(i) => i - 1,
        };
        self.hovered = Some(prev);
    }

    fn compute_layout(
        &self,
        bounds: BoundingBox,
        scale: f32,
        font: &vg::Font,
    ) -> MenuLayout {
        let pad_y = 5.0 * scale;
        let row_h = 28.0 * scale;
        let row_inset_x = 4.0 * scale;
        let icon_cx_offset = 18.0 * scale;
        let label_x_offset = 34.0 * scale;
        let right_pad = 16.0 * scale;

        let max_label_px = FileMenuItem::ALL
            .iter()
            .map(|item| font.measure_str(item.label(), None).0)
            .fold(0.0_f32, f32::max);
        let desired_w = (max_label_px + label_x_offset + right_pad).max(216.0 * scale);
        let max_w = (bounds.w - 8.0 * scale).max(120.0 * scale);
        let menu_w = desired_w.min(max_w);
        let menu_h = pad_y * 2.0 + row_h * FileMenuItem::ALL.len() as f32;

        let margin = 4.0 * scale;
        let min_x = bounds.x + margin;
        let max_x = (bounds.x + bounds.w - margin - menu_w).max(min_x);
        let min_y = bounds.y + margin;
        let max_y = (bounds.y + bounds.h - margin - menu_h).max(min_y);

        let menu_x = (bounds.x + self.anchor_x * scale).clamp(min_x, max_x);
        let menu_y = (bounds.y + self.anchor_y * scale).clamp(min_y, max_y);

        MenuLayout {
            rect: vg::Rect::from_xywh(menu_x, menu_y, menu_w, menu_h),
            pad_y,
            row_h,
            row_inset_x,
            icon_cx_offset,
            label_x_offset,
        }
    }

    pub(crate) fn item_at(
        &self,
        bounds: BoundingBox,
        scale: f32,
        ui_font: &UiFont,
        mx: f32,
        my: f32,
    ) -> Option<usize> {
        let (font, _, _) = ui_font.font_for_size(13.0 * scale);
        let layout = self.compute_layout(bounds, scale, &font);
        let left = layout.rect.left + layout.row_inset_x;
        let right = layout.rect.right - layout.row_inset_x;
        if mx < left || mx > right {
            return None;
        }
        let rel_y = my - (layout.rect.top + layout.pad_y);
        if rel_y < 0.0 {
            return None;
        }
        let idx = (rel_y / layout.row_h).floor() as usize;
        (idx < FileMenuItem::ALL.len()).then_some(idx)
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

        // Soft drop shadow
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

        // Rows
        for (idx, item) in FileMenuItem::ALL.iter().enumerate() {
            let row_y = layout.rect.top + layout.pad_y + idx as f32 * layout.row_h;
            let is_hovered = self.hovered == Some(idx);

            if is_hovered {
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

            let icon_cx = layout.rect.left + layout.icon_cx_offset;
            let icon_cy = row_y + layout.row_h * 0.5;
            let icon_color = if is_hovered {
                vg::Color::from_rgb(0xCB, 0xD5, 0xE1)
            } else {
                vg::Color::from_rgb(0x8E, 0x98, 0xA8)
            };
            draw_menu_icon(canvas, *item, icon_cx, icon_cy, scale, icon_color);

            let text_x = layout.rect.left + layout.label_x_offset;
            let text_y = row_y + (layout.row_h - line_h) * 0.5 + baseline;
            paint.set_style(vg::PaintStyle::Fill);
            paint.set_color(if is_hovered {
                vg::Color::from_rgb(0xF8, 0xFA, 0xFC)
            } else {
                vg::Color::from_rgb(0xE2, 0xE8, 0xF0)
            });
            canvas.draw_str(item.label(), (text_x, text_y), &font, &paint);
        }
    }
}

fn draw_menu_icon(
    canvas: &Canvas,
    item: FileMenuItem,
    cx: f32,
    cy: f32,
    s: f32,
    color: vg::Color,
) {
    let mut paint = vg::Paint::default();
    paint.set_anti_alias(true);
    paint.set_style(vg::PaintStyle::Stroke);
    paint.set_stroke_width((1.35 * s).max(1.1));
    paint.set_stroke_cap(vg::paint::Cap::Round);
    paint.set_stroke_join(vg::paint::Join::Round);
    paint.set_color(color);

    let mut pb = vg::PathBuilder::new();
    match item {
        FileMenuItem::OpenFile => {
            pb.move_to((cx - 4.4 * s, cy - 5.6 * s));
            pb.line_to((cx + 1.4 * s, cy - 5.6 * s));
            pb.line_to((cx + 4.4 * s, cy - 2.6 * s));
            pb.line_to((cx + 4.4 * s, cy + 5.6 * s));
            pb.line_to((cx - 4.4 * s, cy + 5.6 * s));
            pb.close();

            pb.move_to((cx + 1.4 * s, cy - 5.6 * s));
            pb.line_to((cx + 1.4 * s, cy - 2.6 * s));
            pb.line_to((cx + 4.4 * s, cy - 2.6 * s));
            let path = pb.detach();
            canvas.draw_path(&path, &paint);
        }
        FileMenuItem::OpenInDefaultApp => {
            pb.move_to((cx - 4.0 * s, cy + 4.0 * s));
            pb.line_to((cx + 4.0 * s, cy - 4.0 * s));

            pb.move_to((cx - 0.8 * s, cy - 4.0 * s));
            pb.line_to((cx + 4.0 * s, cy - 4.0 * s));
            pb.line_to((cx + 4.0 * s, cy + 0.8 * s));
            let path = pb.detach();
            canvas.draw_path(&path, &paint);
        }
        FileMenuItem::RevealInFileManager => {
            pb.move_to((cx - 5.8 * s, cy + 4.8 * s));
            pb.line_to((cx - 5.8 * s, cy - 4.6 * s));
            pb.line_to((cx - 1.8 * s, cy - 4.6 * s));
            pb.line_to((cx - 0.3 * s, cy - 2.9 * s));
            pb.line_to((cx + 5.8 * s, cy - 2.9 * s));
            pb.line_to((cx + 5.8 * s, cy + 4.8 * s));
            pb.close();

            let ay = cy + 1.0 * s;
            pb.move_to((cx - 2.2 * s, ay));
            pb.line_to((cx + 2.2 * s, ay));
            pb.move_to((cx + 0.5 * s, ay - 1.7 * s));
            pb.line_to((cx + 2.3 * s, ay));
            pb.line_to((cx + 0.5 * s, ay + 1.7 * s));
            let path = pb.detach();
            canvas.draw_path(&path, &paint);
        }
        FileMenuItem::CopyPath => {
            let front = vg::RRect::new_rect_xy(
                vg::Rect::from_xywh(cx - 2.0 * s, cy - 2.0 * s, 7.2 * s, 7.2 * s),
                1.4 * s,
                1.4 * s,
            );
            canvas.draw_rrect(front, &paint);

            pb.move_to((cx - 2.2 * s, cy + 2.6 * s));
            pb.line_to((cx - 5.0 * s, cy + 2.6 * s));
            pb.line_to((cx - 5.0 * s, cy - 5.0 * s));
            pb.line_to((cx + 2.6 * s, cy - 5.0 * s));
            pb.line_to((cx + 2.6 * s, cy - 2.2 * s));
            let path = pb.detach();
            canvas.draw_path(&path, &paint);
        }
    }
}

/// Open `path` with the operating system's default application.
pub fn open_in_default_app(path: &Path) {
    let clean = clean_native_path(path);

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                "Invoke-Item -LiteralPath $env:NEWTERM_OPEN_TARGET",
            ])
            .env("NEWTERM_OPEN_TARGET", &clean)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }

    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("/usr/bin/open")
            .arg("--")
            .arg(&clean)
            .spawn();
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if std::process::Command::new("xdg-open")
            .arg(&clean)
            .spawn()
            .is_err()
        {
            let _ = std::process::Command::new("gio")
                .arg("open")
                .arg(&clean)
                .spawn();
        }
    }
}

/// Reveal `path` in the system file manager, highlighting the file when supported.
pub fn reveal_in_file_manager(path: &Path) {
    let clean = clean_native_path(path);

    #[cfg(target_os = "windows")]
    {
        use std::ffi::OsString;
        use std::os::windows::process::CommandExt;
        let mut arg = OsString::from("/select,\"");
        arg.push(clean.as_os_str());
        arg.push("\"");
        let _ = std::process::Command::new("explorer.exe")
            .raw_arg(arg)
            .spawn();
    }

    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("/usr/bin/open")
            .arg("-R")
            .arg("--")
            .arg(&clean)
            .spawn();
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::thread::spawn(move || {
            let abs_str = clean.to_string_lossy();
            let file_uri = format!("file://{}", percent_encode_uri_path(&abs_str));
            let dbus_ok = std::process::Command::new("dbus-send")
                .args([
                    "--session",
                    "--print-reply",
                    "--dest=org.freedesktop.FileManager1",
                    "/org/freedesktop/FileManager1",
                    "org.freedesktop.FileManager1.ShowItems",
                    &format!("array:string:{file_uri}"),
                    "string:",
                ])
                .output()
                .is_ok_and(|o| o.status.success());

            if !dbus_ok {
                let parent = clean.parent().unwrap_or(Path::new("/"));
                let _ = std::process::Command::new("xdg-open").arg(parent).spawn();
            }
        });
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn percent_encode_uri_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        let is_unreserved = b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~');
        if is_unreserved {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_native_path_resolves_dot_segments_without_verbatim_prefix() {
        let cwd = std::env::current_dir().unwrap();
        let cleaned = clean_native_path(Path::new("./src/../Cargo.toml"));
        assert_eq!(cleaned, cwd.join("Cargo.toml"));
        let s = cleaned.to_string_lossy();
        assert!(
            !s.starts_with(r"\\?\"),
            "clean_native_path should not introduce verbatim prefix: {s}"
        );
    }

    #[test]
    fn menu_layout_clamps_to_bounds_and_hits_all_items() {
        let ui_font = UiFont::load();
        let bounds = BoundingBox::from_min_max(0.0, 28.0, 400.0, 300.0);
        // Anchor near bottom-right corner to exercise clamping.
        let menu = FileContextMenu::new(
            PathBuf::from("Cargo.toml"),
            Some(SidebarKind::Text),
            (2, 10, 20),
            390.0,
            260.0,
        );
        let (font, _, _) = ui_font.font_for_size(13.0);
        let layout = menu.compute_layout(bounds, 1.0, &font);

        assert!(layout.rect.left >= bounds.x + 4.0 - 0.01);
        assert!(layout.rect.right <= bounds.x + bounds.w - 4.0 + 0.01);
        assert!(layout.rect.top >= bounds.y + 4.0 - 0.01);
        assert!(layout.rect.bottom <= bounds.y + bounds.h - 4.0 + 0.01);

        let mid_x = layout.rect.left + layout.rect.width() * 0.5;
        for idx in 0..FileMenuItem::ALL.len() {
            let row_mid_y = layout.rect.top + layout.pad_y + (idx as f32 + 0.5) * layout.row_h;
            assert_eq!(
                menu.item_at(bounds, 1.0, &ui_font, mid_x, row_mid_y),
                Some(idx)
            );
            assert!(menu.contains_point(bounds, 1.0, &ui_font, mid_x, row_mid_y));
        }

        // Outside menu bounds returns None / false.
        assert_eq!(
            menu.item_at(bounds, 1.0, &ui_font, layout.rect.left - 10.0, layout.rect.top),
            None
        );
        assert!(!menu.contains_point(bounds, 1.0, &ui_font, layout.rect.left - 10.0, layout.rect.top));
    }

    #[test]
    fn menu_keyboard_navigation_wraps() {
        let mut menu = FileContextMenu::new(
            PathBuf::from("Cargo.toml"),
            Some(SidebarKind::Text),
            (0, 0, 10),
            20.0,
            20.0,
        );
        assert_eq!(menu.hovered, None);

        menu.move_down();
        assert_eq!(menu.hovered, Some(0));
        menu.move_down();
        assert_eq!(menu.hovered, Some(1));
        menu.move_down();
        assert_eq!(menu.hovered, Some(2));
        menu.move_down();
        assert_eq!(menu.hovered, Some(3));
        menu.move_down();
        assert_eq!(menu.hovered, Some(0));

        menu.move_up();
        assert_eq!(menu.hovered, Some(3));
        menu.move_up();
        assert_eq!(menu.hovered, Some(2));
    }

    #[test]
    fn menu_draws_onto_raster_surface_with_and_without_hover() {
        let ui_font = UiFont::load();
        let bounds = BoundingBox::from_min_max(0.0, 0.0, 600.0, 400.0);
        let mut surface =
            vg::surfaces::raster_n32_premul((600, 400)).expect("create Skia raster surface");
        let mut menu = FileContextMenu::new(
            PathBuf::from("Cargo.toml"),
            Some(SidebarKind::Text),
            (1, 5, 15),
            40.0,
            40.0,
        );

        menu.draw(surface.canvas(), bounds, 1.0, &ui_font);
        menu.hovered = Some(2);
        menu.draw(surface.canvas(), bounds, 1.0, &ui_font);
    }
}
