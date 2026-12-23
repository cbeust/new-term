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
    Url(String),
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
    /// Open an HTTP/HTTPS URL in the system default browser.
    OpenUrl(String),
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

/// Handles clicks on HTTP/HTTPS URLs by opening them in the system default browser.
pub struct UrlClickHandler;

impl ClickHandler for UrlClickHandler {
    fn handle(&self, target: &ClickTarget, _ctx: &ClickContext<'_>) -> Option<ClickAction> {
        let ClickTarget::Url(url) = target else {
            return None;
        };
        Some(ClickAction::OpenUrl(url.clone()))
    }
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
        router.register(UrlClickHandler);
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
        if let Some((start_col, end_col, url)) = extract_url_at_col(row_cells, col) {
            let target = ClickTarget::Url(url);
            let ClickTarget::Url(ref raw_token) = target else {
                unreachable!()
            };
            let ctx = ClickContext {
                active_cwd,
                raw_token,
            };
            let action = self.handlers.iter().find_map(|h| h.handle(&target, &ctx))?;
            return Some(ResolvedClick {
                start_col: start_col as u16,
                end_col: end_col as u16,
                target,
                action,
            });
        }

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

/// Extract an HTTP/HTTPS URL span covering `col`, trimming surrounding delimiters
/// and unbalanced trailing punctuation while preserving balanced parentheses and IPv6 brackets.
pub(crate) fn extract_url_at_col(row_cells: &[char], col: usize) -> Option<(usize, usize, String)> {
    if col >= row_cells.len() || row_cells[col].is_whitespace() {
        return None;
    }

    let mut tok_start = col;
    while tok_start > 0 && !row_cells[tok_start - 1].is_whitespace() {
        tok_start -= 1;
    }

    let mut tok_end = col + 1;
    while tok_end < row_cells.len() && !row_cells[tok_end].is_whitespace() {
        tok_end += 1;
    }

    let mut url_start = None;
    for i in tok_start..=col {
        if matches_scheme_at(&row_cells[..tok_end], i) {
            url_start = Some(i);
        }
    }
    let url_start = url_start?;

    let mut url_end = url_start;
    while url_end < tok_end
        && !matches!(row_cells[url_end], '"' | '\'' | '`' | '<' | '>' | '{' | '}')
    {
        url_end += 1;
    }

    while url_end > url_start {
        let last = row_cells[url_end - 1];
        match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"' | '`' | '>' | '}' => {
                url_end -= 1;
            }
            ')' => {
                let slice = &row_cells[url_start..url_end];
                let open = slice.iter().filter(|&&c| c == '(').count();
                let close = slice.iter().filter(|&&c| c == ')').count();
                if close > open {
                    url_end -= 1;
                } else {
                    break;
                }
            }
            ']' => {
                let slice = &row_cells[url_start..url_end];
                let open = slice.iter().filter(|&&c| c == '[').count();
                let close = slice.iter().filter(|&&c| c == ']').count();
                if close > open {
                    url_end -= 1;
                } else {
                    break;
                }
            }
            _ => break,
        }
    }

    if col < url_start || col >= url_end {
        return None;
    }

    let url: String = row_cells[url_start..url_end].iter().collect();
    if !is_http_url(&url) {
        return None;
    }

    Some((url_start, url_end, url))
}

fn matches_scheme_at(cells: &[char], idx: usize) -> bool {
    let rest = &cells[idx..];
    matches_ascii_prefix(rest, "http://") || matches_ascii_prefix(rest, "https://")
}

fn matches_ascii_prefix(cells: &[char], prefix: &str) -> bool {
    let pb = prefix.as_bytes();
    cells.len() >= pb.len()
        && cells
            .iter()
            .zip(pb.iter())
            .all(|(&c, &b)| c.is_ascii() && (c as u8).eq_ignore_ascii_case(&b))
}

fn is_http_url(url: &str) -> bool {
    let bytes = url.as_bytes();
    let rest = if bytes.len() >= 7 && bytes[..7].eq_ignore_ascii_case(b"http://") {
        &url[7..]
    } else if bytes.len() >= 8 && bytes[..8].eq_ignore_ascii_case(b"https://") {
        &url[8..]
    } else {
        return false;
    };
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = &rest[..host_end];
    !host.is_empty()
        && !host
            .bytes()
            .next()
            .is_some_and(|b| matches!(b, b'/' | b'?' | b'#' | b'.' | b':'))
}

/// Open an HTTP/HTTPS URL in the system default web browser.
pub fn open_url_in_browser(url: &str) {
    if !is_http_url(url) {
        return;
    }

    #[cfg(target_os = "windows")]
    {
        use std::ffi::c_void;
        use std::os::windows::ffi::OsStrExt;

        #[link(name = "shell32")]
        unsafe extern "system" {
            fn ShellExecuteW(
                hwnd: *mut c_void,
                lp_operation: *const u16,
                lp_file: *const u16,
                lp_parameters: *const u16,
                lp_directory: *const u16,
                n_show_cmd: i32,
            ) -> isize;
        }

        const SW_SHOWNORMAL: i32 = 1;
        let op: Vec<u16> = std::ffi::OsStr::new("open")
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let target: Vec<u16> = std::ffi::OsStr::new(url)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: `op` and `target` are valid NUL-terminated UTF-16 buffers that
        // live for the entire synchronous `ShellExecuteW` call.
        unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            );
        }
    }

    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("/usr/bin/open")
            .arg(url)
            .spawn();
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if std::process::Command::new("xdg-open")
            .arg(url)
            .spawn()
            .is_err()
        {
            let _ = std::process::Command::new("gio")
                .arg("open")
                .arg(url)
                .spawn();
        }
    }
}

/// Extract the non-whitespace token covering `col`, trimming common surrounding delimiters
/// while preserving the exact cell column span `[start_col, end_col)`.
pub(crate) fn extract_token_at_col(row_cells: &[char], col: usize) -> Option<(usize, usize, String)> {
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

pub(crate) fn shell_quote(arg: &str) -> String {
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
