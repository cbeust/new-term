use std::io::Read;
use std::path::{Path, PathBuf};

use crate::completion;

/// Maximum number of bytes inspected when sniffing whether a file is UTF-8 text.
const TEXT_SNIFF_BYTES: usize = 8 * 1024;

/// A classified clickable target detected under the mouse cursor in terminal output.
///
/// New file types (e.g. URLs, PDFs) can be added as variants here and paired with a
/// [`ClickHandler`] implementation registered in [`ClickRouter`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClickTarget {
    Directory(PathBuf),
    TextFile(PathBuf),
    ImageFile(PathBuf),
}

/// Content kind displayed in the right-hand sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarKind {
    Text,
    Image,
}

/// An action to perform when a [`ClickTarget`] is clicked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClickAction {
    /// Submit a shell command to the active terminal tab.
    RunCommand(String),
    /// Open the right-hand viewer sidebar displaying the given file.
    OpenSidebar { path: PathBuf, kind: SidebarKind },
}

/// Contextual information passed to [`ClickHandler::handle`].
pub struct ClickContext<'a> {
    /// Current working directory of the active terminal tab.
    pub active_cwd: &'a Path,
    /// Original raw token text as it appeared on screen.
    pub raw_token: &'a str,
}

/// A resolved clickable span on a terminal row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedClick {
    /// Inclusive starting column (0-based cell index).
    pub start_col: u16,
    /// Exclusive ending column (0-based cell index).
    pub end_col: u16,
    pub target: ClickTarget,
    pub action: ClickAction,
}

/// A resolved existing file span under the cursor, including non-text/non-image files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedFile {
    /// Inclusive starting column (0-based cell index).
    pub start_col: u16,
    /// Exclusive ending column (0-based cell index).
    pub end_col: u16,
    pub path: PathBuf,
    pub sidebar_kind: Option<SidebarKind>,
}

/// Inspect the cell row at `col` and resolve any existing file relative to `base_dir`,
/// regardless of whether it is previewable in the sidebar.
pub fn resolve_file_at_col(row_cells: &[char], col: usize, base_dir: &Path) -> Option<ResolvedFile> {
    let (start_col, end_col, token) = extract_token_at_col(row_cells, col)?;
    if token.is_empty() || token == "." {
        return None;
    }
    let resolved = resolve_candidate_path(&token, base_dir)?;
    let meta = std::fs::metadata(&resolved).ok()?;
    if !meta.is_file() {
        return None;
    }
    let sidebar_kind = if is_image_file(&resolved) {
        Some(SidebarKind::Image)
    } else if is_text_file(&resolved) {
        Some(SidebarKind::Text)
    } else {
        None
    };
    Some(ResolvedFile {
        start_col: start_col as u16,
        end_col: end_col as u16,
        path: resolved,
        sidebar_kind,
    })
}

/// Pluggable handler for a class of [`ClickTarget`].
pub trait ClickHandler {
    fn handle(&self, target: &ClickTarget, ctx: &ClickContext<'_>) -> Option<ClickAction>;
}

/// Handles clicks on directories by `cd`-ing into them.
pub struct DirectoryClickHandler;

impl ClickHandler for DirectoryClickHandler {
    fn handle(&self, target: &ClickTarget, ctx: &ClickContext<'_>) -> Option<ClickAction> {
        let ClickTarget::Directory(path) = target else {
            return None;
        };
        let arg = if ctx.raw_token == ".." {
            "..".to_owned()
        } else if let Ok(rel) = path.strip_prefix(ctx.active_cwd)
            && !rel.as_os_str().is_empty()
        {
            rel.to_string_lossy().replace('\\', "/")
        } else {
            path.to_string_lossy().replace('\\', "/")
        };
        Some(ClickAction::RunCommand(format!("cd {}", shell_quote(&arg))))
    }
}

/// Handles clicks on text files by opening them in the right-hand sidebar.
pub struct TextFileClickHandler;

impl ClickHandler for TextFileClickHandler {
    fn handle(&self, target: &ClickTarget, _ctx: &ClickContext<'_>) -> Option<ClickAction> {
        let ClickTarget::TextFile(path) = target else {
            return None;
        };
        Some(ClickAction::OpenSidebar {
            path: path.clone(),
            kind: SidebarKind::Text,
        })
    }
}

/// Handles clicks on image files by displaying them in the right-hand sidebar.
pub struct ImageFileClickHandler;

impl ClickHandler for ImageFileClickHandler {
    fn handle(&self, target: &ClickTarget, _ctx: &ClickContext<'_>) -> Option<ClickAction> {
        let ClickTarget::ImageFile(path) = target else {
            return None;
        };
        Some(ClickAction::OpenSidebar {
            path: path.clone(),
            kind: SidebarKind::Image,
        })
    }
}

/// Registry of [`ClickHandler`]s that classifies tokens under the cursor and routes them
/// to the first matching handler.
pub struct ClickRouter {
    handlers: Vec<Box<dyn ClickHandler>>,
}

impl ClickRouter {
    pub fn with_defaults() -> Self {
        let mut router = Self {
            handlers: Vec::new(),
        };
        router.register(DirectoryClickHandler);
        router.register(ImageFileClickHandler);
        router.register(TextFileClickHandler);
        router
    }

    pub fn register<H: ClickHandler + 'static>(&mut self, handler: H) {
        self.handlers.push(Box::new(handler));
    }

    /// Inspect the cell row at `col`, classify any clickable target relative to `base_dir`,
    /// and resolve the action using registered handlers.
    pub fn resolve_at_col(
        &self,
        row_cells: &[char],
        col: usize,
        base_dir: &Path,
        active_cwd: &Path,
    ) -> Option<ResolvedClick> {
        let (start_col, end_col, token) = extract_token_at_col(row_cells, col)?;
        let target = classify_token(&token, base_dir)?;
        let ctx = ClickContext {
            active_cwd,
            raw_token: &token,
        };
        let action = self.handlers.iter().find_map(|h| h.handle(&target, &ctx))?;
        Some(ResolvedClick {
            start_col: start_col as u16,
            end_col: end_col as u16,
            target,
            action,
        })
    }
}

/// Extract the non-whitespace token covering `col`, trimming common surrounding delimiters
/// while preserving the exact cell column span `[start_col, end_col)`.
fn extract_token_at_col(row_cells: &[char], col: usize) -> Option<(usize, usize, String)> {
    if col >= row_cells.len() || row_cells[col].is_whitespace() {
        return None;
    }

    let mut start = col;
    while start > 0 && !row_cells[start - 1].is_whitespace() {
        start -= 1;
    }

    let mut end = col + 1;
    while end < row_cells.len() && !row_cells[end].is_whitespace() {
        end += 1;
    }

    // Trim surrounding quotes/brackets and trailing punctuation.
    while start < end && matches!(row_cells[start], '"' | '\'' | '`' | '(' | '[' | '<') {
        start += 1;
    }
    while end > start
        && matches!(
            row_cells[end - 1],
            '"' | '\'' | '`' | ')' | ']' | '>' | ',' | ';' | ':'
        )
    {
        end -= 1;
    }

    if start >= end || col < start || col >= end {
        return None;
    }

    let token: String = row_cells[start..end].iter().collect();
    Some((start, end, token))
}

/// Classify a raw token into a [`ClickTarget`] relative to `base_dir`.
///
/// Recognizes existing directories (excluding bare `.`), common image formats, and UTF-8 text files.
fn classify_token(token: &str, base_dir: &Path) -> Option<ClickTarget> {
    if token.is_empty() || token == "." {
        return None;
    }

    let resolved = resolve_candidate_path(token, base_dir)?;
    let meta = std::fs::metadata(&resolved).ok()?;
    if meta.is_dir() {
        return Some(ClickTarget::Directory(resolved));
    }
    if meta.is_file() {
        if is_image_file(&resolved) {
            return Some(ClickTarget::ImageFile(resolved));
        }
        if is_text_file(&resolved) {
            return Some(ClickTarget::TextFile(resolved));
        }
    }

    None
}

/// Detect common Skia-decodable raster image formats via magic header bytes
/// (PNG, JPEG, GIF, WebP, BMP, ICO).
pub fn is_image_file(path: &Path) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut hdr = [0u8; 12];
    let Ok(n) = file.read(&mut hdr) else {
        return false;
    };
    let b = &hdr[..n];

    // PNG
    if b.len() >= 8 && b[..8] == [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A] {
        return true;
    }
    // JPEG
    if b.len() >= 3 && b[..3] == [0xFF, 0xD8, 0xFF] {
        return true;
    }
    // GIF87a / GIF89a
    if b.len() >= 6 && (&b[..6] == b"GIF87a" || &b[..6] == b"GIF89a") {
        return true;
    }
    // WebP (RIFF....WEBP)
    if b.len() >= 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP" {
        return true;
    }
    // BMP
    if b.len() >= 2 && &b[..2] == b"BM" {
        return true;
    }
    // ICO
    if b.len() >= 4 && b[..4] == [0x00, 0x00, 0x01, 0x00] {
        return true;
    }

    false
}

/// Sniff up to [`TEXT_SNIFF_BYTES`] of `path` to determine if it is valid UTF-8 text
/// (rejecting files containing NUL bytes or invalid UTF-8 sequences).
pub fn is_text_file(path: &Path) -> bool {
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut buf = [0u8; TEXT_SNIFF_BYTES];
    let Ok(n) = file.read(&mut buf) else {
        return false;
    };
    let sample = &buf[..n];
    if sample.contains(&0) {
        return false;
    }
    match std::str::from_utf8(sample) {
        Ok(_) => true,
        // Allow a truncated multi-byte UTF-8 character right at the end of the sniff buffer.
        Err(err) => err.error_len().is_none(),
    }
}

fn resolve_candidate_path(token: &str, base_dir: &Path) -> Option<PathBuf> {
    if token == "~" {
        return current_home_dir().map(PathBuf::from);
    }
    if let Some(rest) = token.strip_prefix("~/").or_else(|| token.strip_prefix("~\\")) {
        let home = current_home_dir()?;
        return Some(PathBuf::from(home).join(rest));
    }

    // Handle MSYS2 / Git Bash `/c/...` style absolute paths on Windows.
    if let Some(osc_path) = completion::path_from_osc7(token)
        && osc_path.is_absolute()
    {
        return Some(osc_path);
    }

    let path = PathBuf::from(token);
    if path.is_absolute() {
        Some(path)
    } else {
        Some(base_dir.join(path))
    }
}

fn current_home_dir() -> Option<String> {
    std::env::var("HOME")
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var("USERPROFILE").ok().filter(|v| !v.is_empty()))
}

fn shell_quote(arg: &str) -> String {
    let is_safe_unquoted = !arg.is_empty()
        && arg.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '/' | '.' | '-' | '_' | ':' | '+' | '@')
        });
    if is_safe_unquoted {
        arg.to_owned()
    } else {
        format!("'{}'", arg.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_token_trims_delimiters_and_tracks_columns() {
        let line = "drwxr-xr-x 1 user 0 Nov 25 17:32 src  (docs),";
        let row: Vec<char> = line.chars().collect();
        let src_col = line.find("src").unwrap();
        let (s, e, tok) = extract_token_at_col(&row, src_col).unwrap();
        assert_eq!(tok, "src");
        assert_eq!(&row[s..e], &['s', 'r', 'c']);

        let docs_col = line.find("docs").unwrap() + 1;
        let (ds, de, dtok) = extract_token_at_col(&row, docs_col).unwrap();
        assert_eq!(dtok, "docs");
        assert_eq!(&row[ds..de], &['d', 'o', 'c', 's']);

        // Clicking on whitespace returns None.
        assert!(extract_token_at_col(&row, src_col - 1).is_none());
    }

    #[test]
    fn router_resolves_directories_and_ignores_files_and_dot() {
        let cwd = std::env::current_dir().unwrap();
        let router = ClickRouter::with_defaults();

        // Directory in ls -la output -> cd src
        let row: Vec<char> = "drwxr-xr-x 1 user 0 Nov 25 17:32 src".chars().collect();
        let col = row.len() - 1;
        let resolved = router
            .resolve_at_col(&row, col, &cwd, &cwd)
            .expect("src should be clickable");
        assert_eq!(resolved.action, ClickAction::RunCommand("cd src".to_owned()));
        assert_eq!(resolved.start_col, (row.len() - 3) as u16);
        assert_eq!(resolved.end_col, row.len() as u16);

        // Parent directory '..' -> cd ..
        let parent_row: Vec<char> = "drwxr-xr-x 1 user 0 Nov 25 17:32 ..".chars().collect();
        let parent_res = router
            .resolve_at_col(&parent_row, parent_row.len() - 1, &cwd, &cwd)
            .expect(".. should be clickable");
        assert_eq!(
            parent_res.action,
            ClickAction::RunCommand("cd ..".to_owned())
        );

        // Bare '.' is ignored.
        let dot_row: Vec<char> = "drwxr-xr-x 1 user 0 Nov 25 17:32 .".chars().collect();
        assert!(router.resolve_at_col(&dot_row, dot_row.len() - 1, &cwd, &cwd).is_none());

        // Text file -> OpenSidebar (Text).
        let file_row: Vec<char> = "-rw-r--r-- 1 user 344 Nov 25 17:08 Cargo.toml".chars().collect();
        let file_res = router
            .resolve_at_col(&file_row, file_row.len() - 1, &cwd, &cwd)
            .expect("Cargo.toml should be clickable as a text file");
        assert_eq!(
            file_res.action,
            ClickAction::OpenSidebar {
                path: cwd.join("Cargo.toml"),
                kind: SidebarKind::Text,
            }
        );

        // PNG image -> OpenSidebar (Image).
        let png_path = cwd.join("docs/screenshots/overview-blocks.png");
        if png_path.is_file() {
            let png_row: Vec<char> = "docs/screenshots/overview-blocks.png".chars().collect();
            let png_res = router
                .resolve_at_col(&png_row, 5, &cwd, &cwd)
                .expect("PNG image should be clickable");
            assert_eq!(
                png_res.action,
                ClickAction::OpenSidebar {
                    path: png_path,
                    kind: SidebarKind::Image,
                }
            );
        }
    }

    #[test]
    fn shell_quote_handles_spaces_and_quotes() {
        assert_eq!(shell_quote("src/sub_dir"), "src/sub_dir");
        assert_eq!(shell_quote("my folder"), "'my folder'");
        assert_eq!(shell_quote("a'b"), "'a'\\''b'");
    }

    #[test]
    fn resolve_file_at_col_handles_text_image_binary_and_skips_dirs() {
        let cwd = std::env::current_dir().unwrap();

        // Text file -> SidebarKind::Text
        let text_row: Vec<char> = "-rw-r--r-- 1 user 344 Nov 25 17:08 Cargo.toml".chars().collect();
        let text_res = resolve_file_at_col(&text_row, text_row.len() - 1, &cwd)
            .expect("Cargo.toml should resolve as a file");
        assert_eq!(text_res.path, cwd.join("Cargo.toml"));
        assert_eq!(text_res.sidebar_kind, Some(SidebarKind::Text));

        // Image file -> SidebarKind::Image
        let png_path = cwd.join("docs/screenshots/overview-blocks.png");
        if png_path.is_file() {
            let png_row: Vec<char> = "docs/screenshots/overview-blocks.png".chars().collect();
            let png_res = resolve_file_at_col(&png_row, 5, &cwd)
                .expect("PNG image should resolve as a file");
            assert_eq!(png_res.path, png_path);
            assert_eq!(png_res.sidebar_kind, Some(SidebarKind::Image));
        }

        // Binary file (NUL bytes) -> sidebar_kind is None, still resolves as a file
        let bin_path = std::env::temp_dir().join("newterm_test_binary_file.bin");
        std::fs::write(&bin_path, b"\x00\x01\x02\x03BIN").unwrap();
        let bin_str = bin_path.to_string_lossy().into_owned();
        let bin_row: Vec<char> = bin_str.chars().collect();
        let bin_res = resolve_file_at_col(&bin_row, 0, &cwd)
            .expect("binary file should resolve for right-click menu");
        assert_eq!(bin_res.path, bin_path);
        assert_eq!(bin_res.sidebar_kind, None);
        let _ = std::fs::remove_file(&bin_path);

        // Directories and '.' are ignored.
        let dir_row: Vec<char> = "drwxr-xr-x 1 user 0 Nov 25 17:32 src".chars().collect();
        assert!(resolve_file_at_col(&dir_row, dir_row.len() - 1, &cwd).is_none());
        let dot_row: Vec<char> = "drwxr-xr-x 1 user 0 Nov 25 17:32 .".chars().collect();
        assert!(resolve_file_at_col(&dot_row, dot_row.len() - 1, &cwd).is_none());
    }
}
