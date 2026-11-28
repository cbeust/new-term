use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Alignment;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, BorderType, Borders, List, ListItem, ListState};

const MAX_VISIBLE_ITEMS: usize = 10;

const SHELL_BUILTINS: &[&str] = &[
    "alias", "bg", "break", "builtin", "cd", "clear", "command", "continue", "dirs", "echo",
    "env", "eval", "exec", "exit", "export", "false", "fg", "hash", "help", "history", "jobs",
    "kill", "local", "popd", "printf", "pushd", "pwd", "read", "readonly", "return", "set",
    "shift", "source", "test", "times", "trap", "true", "type", "ulimit", "umask", "unalias",
    "unset", "wait", "which",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionItem {
    /// Label displayed in the text-mode list view.
    pub display: String,
    /// Replacement text for the active token in the input buffer.
    pub insert: String,
    /// Whether this item represents a directory (no trailing space on accept).
    pub is_dir: bool,
}

#[derive(Debug)]
pub enum CompletionAction {
    None,
    Immediate { text: String, cursor_chars: usize },
    ShowPopup(CompletionPopup),
}

#[derive(Debug)]
pub struct CompletionPopup {
    original_line: String,
    token_start: usize,
    token_end: usize,
    items: Vec<CompletionItem>,
    list_state: ListState,
}

impl CompletionPopup {
    pub fn open(line: &str, cursor_byte: usize, cwd: &Path) -> CompletionAction {
        let clamped_cursor = clamp_to_char_boundary(line, cursor_byte);
        let (token_start, token_end, is_command_pos) =
            find_completion_token(line, clamped_cursor);
        let prefix = &line[token_start..token_end];

        let items = collect_completions(prefix, is_command_pos, cwd);
        if items.is_empty() {
            return CompletionAction::None;
        }

        if items.len() == 1 {
            let item = &items[0];
            let (new_text, cursor_chars) =
                build_completed_line(line, token_start, token_end, item);
            if new_text == line {
                return CompletionAction::None;
            }
            return CompletionAction::Immediate {
                text: new_text,
                cursor_chars,
            };
        }

        let mut list_state = ListState::default();
        list_state.select(Some(0));

        CompletionAction::ShowPopup(Self {
            original_line: line.to_owned(),
            token_start,
            token_end,
            items,
            list_state,
        })
    }

    #[cfg(test)]
    pub fn items(&self) -> &[CompletionItem] {
        &self.items
    }

    #[cfg(test)]
    pub fn selected_index(&self) -> usize {
        self.list_state.selected().unwrap_or(0)
    }

    pub fn move_up(&mut self) {
        if self.items.is_empty() {
            return;
        }
        let next = match self.list_state.selected() {
            Some(0) | None => self.items.len() - 1,
            Some(i) => i - 1,
        };
        self.list_state.select(Some(next));
    }

    pub fn move_down(&mut self) {
        if self.items.is_empty() {
            return;
        }
        let next = match self.list_state.selected() {
            Some(i) if i + 1 < self.items.len() => i + 1,
            _ => 0,
        };
        self.list_state.select(Some(next));
    }

    pub fn apply_selection(&self) -> Option<(String, usize)> {
        let idx = self.list_state.selected()?;
        let item = self.items.get(idx)?;
        Some(build_completed_line(
            &self.original_line,
            self.token_start,
            self.token_end,
            item,
        ))
    }

    /// Render the completion list view into a Ratatui text-mode `Buffer` sized to fit
    /// within the available terminal grid (`avail_cols` × `avail_rows`).
    pub fn render_buffer(&mut self, avail_cols: u16, avail_rows: u16) -> Option<Buffer> {
        let entries: Vec<(&str, bool)> = self
            .items
            .iter()
            .map(|item| (item.display.as_str(), item.is_dir))
            .collect();
        render_listbox_buffer(
            "Completions",
            " ↑/↓ Move · Enter Select · Esc Cancel ",
            &entries,
            &mut self.list_state,
            avail_cols,
            avail_rows,
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub command: String,
    pub start_y: u64,
}

#[derive(Debug)]
pub struct HistoryPopup {
    entries: Vec<HistoryEntry>,
    list_state: ListState,
}

impl HistoryPopup {
    /// Build a history listbox from past commands (newest first).
    pub fn new(entries: Vec<HistoryEntry>) -> Option<Self> {
        if entries.is_empty() {
            return None;
        }
        let mut list_state = ListState::default();
        list_state.select(Some(0));
        Some(Self {
            entries,
            list_state,
        })
    }

    pub fn selected_entry(&self) -> Option<&HistoryEntry> {
        let idx = self.list_state.selected()?;
        self.entries.get(idx)
    }

    pub fn move_up(&mut self) {
        if self.entries.is_empty() {
            return;
        }
        let next = match self.list_state.selected() {
            Some(0) | None => self.entries.len() - 1,
            Some(i) => i - 1,
        };
        self.list_state.select(Some(next));
    }

    pub fn move_down(&mut self) {
        if self.entries.is_empty() {
            return;
        }
        let next = match self.list_state.selected() {
            Some(i) if i + 1 < self.entries.len() => i + 1,
            _ => 0,
        };
        self.list_state.select(Some(next));
    }

    pub fn render_buffer(&mut self, avail_cols: u16, avail_rows: u16) -> Option<Buffer> {
        let labels: Vec<String> = self
            .entries
            .iter()
            .map(|entry| entry.command.trim().replace(['\r', '\n'], " "))
            .collect();
        let entries: Vec<(&str, bool)> = labels.iter().map(|s| (s.as_str(), false)).collect();
        render_listbox_buffer(
            "History",
            " ↑/↓ Move · Enter Paste · Esc Cancel ",
            &entries,
            &mut self.list_state,
            avail_cols,
            avail_rows,
        )
    }
}

fn render_listbox_buffer(
    title: &str,
    hint: &str,
    entries: &[(&str, bool)],
    list_state: &mut ListState,
    avail_cols: u16,
    avail_rows: u16,
) -> Option<Buffer> {
    if entries.is_empty() || avail_cols < 8 || avail_rows < 3 {
        return None;
    }

    let max_inner_rows = usize::from(avail_rows.saturating_sub(2)).clamp(1, MAX_VISIBLE_ITEMS);
    let visible_rows = entries.len().min(max_inner_rows);
    let box_rows = (visible_rows + 2) as u16;

    let max_item_w = entries
        .iter()
        .map(|(label, _)| label.chars().count())
        .max()
        .unwrap_or(10);
    // Room for borders (2) + highlight symbol "> " (2) + right padding (2).
    let desired_cols = (max_item_w + 6).max(hint.chars().count() + 4);
    let max_cols = usize::from(avail_cols.saturating_sub(2)).max(8);
    let box_cols = desired_cols.min(max_cols) as u16;

    let selected_num = list_state.selected().unwrap_or(0) + 1;
    let total = entries.len();
    let title_top = Line::from(format!(" {title} ({selected_num}/{total}) ")).style(
        Style::default()
            .fg(Color::Rgb(0x89, 0xB4, 0xFA))
            .add_modifier(Modifier::BOLD),
    );
    let title_bottom = Line::from(hint)
        .alignment(Alignment::Right)
        .style(Style::default().fg(Color::Rgb(0x6C, 0x70, 0x86)));

    let bg = Color::Rgb(0x18, 0x18, 0x25);
    let border_fg = Color::Rgb(0x89, 0xB4, 0xFA);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(border_fg).bg(bg))
        .style(Style::default().bg(bg))
        .title_top(title_top)
        .title_bottom(title_bottom);

    let list_items: Vec<ListItem<'_>> = entries
        .iter()
        .map(|&(label, is_accent)| {
            let fg = if is_accent {
                Color::Rgb(0x89, 0xB4, 0xFA)
            } else {
                Color::Rgb(0xCD, 0xD6, 0xF4)
            };
            ListItem::new(label).style(Style::default().fg(fg).bg(bg))
        })
        .collect();

    let list = List::new(list_items)
        .block(block)
        .highlight_symbol("> ")
        .highlight_style(
            Style::default()
                .fg(Color::Rgb(0x1E, 0x1E, 0x2E))
                .bg(Color::Rgb(0x89, 0xB4, 0xFA))
                .add_modifier(Modifier::BOLD),
        );

    let backend = TestBackend::new(box_cols, box_rows);
    let mut terminal = Terminal::new(backend).ok()?;
    terminal
        .draw(|frame| {
            let area = frame.area();
            frame.render_stateful_widget(list, area, list_state);
        })
        .ok()?;

    Some(terminal.backend().buffer().clone())
}

/// Resolve an OSC 7 `file://host/path` string into a local filesystem `PathBuf`.
pub fn path_from_osc7(osc7_pwd: &str) -> Option<PathBuf> {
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

    let normalized = normalize_osc7_path(&raw_path);
    if normalized.is_empty() {
        return None;
    }
    Some(PathBuf::from(normalized))
}

fn normalize_osc7_path(path: &str) -> String {
    let replaced = path.replace('\\', "/");
    if cfg!(windows) {
        let bytes = replaced.as_bytes();
        // Git Bash / MSYS2 emits `/c/Users/...` -> `C:/Users/...`
        if bytes.len() >= 2 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() {
            let drive = (bytes[1] as char).to_ascii_uppercase();
            if bytes.len() == 2 {
                return format!("{drive}:/");
            }
            if bytes[2] == b'/' {
                return format!("{drive}:{}", &replaced[2..]);
            }
        }
        // `file:///C:/Users/...` -> `/C:/Users/...` -> `C:/Users/...`
        if bytes.len() >= 3
            && bytes[0] == b'/'
            && bytes[1].is_ascii_alphabetic()
            && bytes[2] == b':'
        {
            return replaced[1..].to_owned();
        }
    }
    replaced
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

fn clamp_to_char_boundary(s: &str, idx: usize) -> usize {
    let mut pos = idx.min(s.len());
    while pos > 0 && !s.is_char_boundary(pos) {
        pos -= 1;
    }
    pos
}

/// Locate the byte range of the token immediately ending at `cursor` and whether it is in
/// command position (the first word of a command or right after `|`, `;`, `&&`, `||`).
fn find_completion_token(line: &str, cursor: usize) -> (usize, usize, bool) {
    let before = &line[..cursor];
    let bytes = before.as_bytes();

    // Walk backward to find the start of the current word (respecting simple quotes).
    let mut in_single = false;
    let mut in_double = false;
    let mut token_start = 0usize;
    let mut segment_start = 0usize;

    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b'\'' if !in_double => {
                in_single = !in_single;
            }
            b'"' if !in_single => {
                in_double = !in_double;
            }
            b'\\' if !in_single && i + 1 < bytes.len() => {
                i += 2;
                continue;
            }
            b' ' | b'\t' if !in_single && !in_double => {
                token_start = i + 1;
            }
            b'|' | b';' | b'&' if !in_single && !in_double => {
                token_start = i + 1;
                segment_start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }

    let before_token = &before[segment_start..token_start];
    let is_command_pos = before_token.trim().is_empty();
    (token_start, cursor, is_command_pos)
}

fn build_completed_line(
    line: &str,
    token_start: usize,
    token_end: usize,
    item: &CompletionItem,
) -> (String, usize) {
    let mut new_line = String::with_capacity(line.len() + item.insert.len() + 2);
    new_line.push_str(&line[..token_start]);
    new_line.push_str(&item.insert);

    let after = &line[token_end..];
    if !item.is_dir && !after.starts_with(char::is_whitespace) {
        new_line.push(' ');
    }
    let cursor_chars = new_line.chars().count();
    new_line.push_str(after);
    (new_line, cursor_chars)
}

fn collect_completions(prefix: &str, is_command_pos: bool, cwd: &Path) -> Vec<CompletionItem> {
    let unquoted = strip_leading_quote(prefix);
    let is_path_like = unquoted.contains('/')
        || unquoted.contains('\\')
        || unquoted.starts_with('.')
        || unquoted.starts_with('~');

    if is_command_pos && !is_path_like {
        collect_command_completions(unquoted)
    } else {
        collect_path_completions(prefix, cwd)
    }
}

fn strip_leading_quote(s: &str) -> &str {
    s.strip_prefix('"')
        .or_else(|| s.strip_prefix('\''))
        .unwrap_or(s)
}

fn collect_command_completions(prefix: &str) -> Vec<CompletionItem> {
    let mut by_key: BTreeMap<String, CompletionItem> = BTreeMap::new();

    for &builtin in SHELL_BUILTINS {
        if starts_with_platform(builtin, prefix) {
            let key = dedup_key(builtin);
            by_key.entry(key).or_insert_with(|| CompletionItem {
                display: builtin.to_owned(),
                insert: builtin.to_owned(),
                is_dir: false,
            });
        }
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let file_name = entry.file_name();
                let Some(name_str) = file_name.to_str() else {
                    continue;
                };
                let Some(cmd_name) = executable_command_name(&entry.path(), name_str) else {
                    continue;
                };
                if !starts_with_platform(&cmd_name, prefix) {
                    continue;
                }
                let key = dedup_key(&cmd_name);
                by_key.entry(key).or_insert_with(|| CompletionItem {
                    display: cmd_name.clone(),
                    insert: cmd_name,
                    is_dir: false,
                });
            }
        }
    }

    by_key.into_values().collect()
}

fn executable_command_name(path: &Path, file_name: &str) -> Option<String> {
    if file_name.starts_with('.') {
        return None;
    }

    #[cfg(windows)]
    {
        let lower = file_name.to_ascii_lowercase();
        for ext in [".exe", ".cmd", ".bat", ".com"] {
            if let Some(stem) = lower.strip_suffix(ext)
                && !stem.is_empty()
            {
                let orig_stem = &file_name[..file_name.len() - ext.len()];
                return Some(orig_stem.to_owned());
            }
        }
        let _ = path;
        None
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = std::fs::metadata(path).ok()?;
        if meta.is_file() && (meta.permissions().mode() & 0o111 != 0) {
            Some(file_name.to_owned())
        } else {
            None
        }
    }
}

fn collect_path_completions(raw_prefix: &str, cwd: &Path) -> Vec<CompletionItem> {
    let quote_char = if raw_prefix.starts_with('"') {
        Some('"')
    } else if raw_prefix.starts_with('\'') {
        Some('\'')
    } else {
        None
    };
    let unquoted = if quote_char.is_some() {
        &raw_prefix[1..]
    } else {
        raw_prefix
    };

    let (dir_prefix, file_prefix) = match unquoted.rfind(['/', '\\']) {
        Some(idx) => (&unquoted[..=idx], &unquoted[idx + 1..]),
        None => ("", unquoted),
    };

    let search_dir = resolve_search_dir(dir_prefix, cwd);
    let Ok(entries) = std::fs::read_dir(&search_dir) else {
        return Vec::new();
    };

    let show_hidden = file_prefix.starts_with('.');
    let mut items = Vec::new();

    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if !show_hidden && name.starts_with('.') {
            continue;
        }
        if !starts_with_platform(name, file_prefix) {
            continue;
        }

        let is_dir = entry
            .file_type()
            .map(|ft| ft.is_dir())
            .unwrap_or_else(|_| entry.path().is_dir());

        let mut display = name.to_owned();
        if is_dir {
            display.push('/');
        }

        let mut full = format!("{dir_prefix}{name}");
        if is_dir {
            full.push('/');
        }

        let insert = format_shell_token(&full, quote_char);
        items.push(CompletionItem {
            display,
            insert,
            is_dir,
        });
    }

    items.sort_by(|a, b| {
        a.display
            .to_ascii_lowercase()
            .cmp(&b.display.to_ascii_lowercase())
            .then_with(|| a.display.cmp(&b.display))
    });
    items
}

fn resolve_search_dir(dir_prefix: &str, cwd: &Path) -> PathBuf {
    if dir_prefix.is_empty() {
        return cwd.to_path_buf();
    }

    if let Some(rest) = dir_prefix.strip_prefix("~/").or_else(|| dir_prefix.strip_prefix("~\\"))
        && let Some(home) = current_home_dir()
    {
        return PathBuf::from(home).join(rest);
    }

    let normalized = normalize_osc7_path(dir_prefix);
    let candidate = PathBuf::from(&normalized);
    if candidate.is_absolute() {
        candidate
    } else {
        cwd.join(candidate)
    }
}

fn current_home_dir() -> Option<String> {
    std::env::var("HOME")
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| std::env::var("USERPROFILE").ok().filter(|v| !v.is_empty()))
}

fn format_shell_token(token: &str, existing_quote: Option<char>) -> String {
    match existing_quote {
        Some('"') => format!("\"{token}\""),
        Some('\'') => format!("'{token}'"),
        None => {
            if token.contains(char::is_whitespace) {
                format!("\"{token}\"")
            } else {
                token.to_owned()
            }
        }
        Some(other) => format!("{other}{token}{other}"),
    }
}

fn starts_with_platform(candidate: &str, prefix: &str) -> bool {
    if cfg!(windows) {
        candidate
            .to_ascii_lowercase()
            .starts_with(&prefix.to_ascii_lowercase())
    } else {
        candidate.starts_with(prefix)
    }
}

fn dedup_key(name: &str) -> String {
    if cfg!(windows) {
        name.to_ascii_lowercase()
    } else {
        name.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_token_handles_command_and_argument_positions() {
        assert_eq!(find_completion_token("ca", 2), (0, 2, true));
        assert_eq!(find_completion_token("ls src/", 7), (3, 7, false));
        assert_eq!(find_completion_token("ls ", 3), (3, 3, false));
        assert_eq!(find_completion_token("echo hi | gr", 12), (10, 12, true));
        assert_eq!(find_completion_token("ls \"my fi", 9), (3, 9, false));
    }

    #[test]
    fn popup_navigation_selection_and_ratatui_render() {
        let cwd = std::env::current_dir().unwrap();
        let action = CompletionPopup::open("ls src/", 7, &cwd);
        let CompletionAction::ShowPopup(mut popup) = action else {
            panic!("expected multiple completions for 'ls src/'");
        };

        assert!(popup.items().len() >= 4);
        assert_eq!(popup.selected_index(), 0);

        // Move down, then wrap up.
        popup.move_down();
        assert_eq!(popup.selected_index(), 1);
        popup.move_up();
        assert_eq!(popup.selected_index(), 0);
        popup.move_up();
        assert_eq!(popup.selected_index(), popup.items().len() - 1);
        popup.move_down();
        assert_eq!(popup.selected_index(), 0);

        // Render text-mode Ratatui box and verify borders + items appear.
        let buf = popup
            .render_buffer(80, 20)
            .expect("should render Ratatui buffer");
        let mut rendered = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                rendered.push_str(buf[(x, y)].symbol());
            }
            rendered.push('\n');
        }
        assert!(rendered.contains("Completions (1/"), "missing title:\n{rendered}");
        assert!(rendered.contains("╭"), "missing rounded border:\n{rendered}");
        assert!(rendered.contains("> "), "missing highlight symbol:\n{rendered}");
        assert!(rendered.contains("main.rs"), "missing src/main.rs:\n{rendered}");

        // Applying selection replaces only the completed token.
        let (completed, cursor_chars) = popup.apply_selection().expect("selection should apply");
        assert!(completed.starts_with("ls src/"));
        assert!(completed.ends_with(' '));
        assert_eq!(cursor_chars, completed.chars().count());
    }

    #[test]
    fn unique_completion_returns_immediate() {
        let cwd = std::env::current_dir().unwrap();
        let action = CompletionPopup::open("cat Cargo.t", 11, &cwd);
        match action {
            CompletionAction::Immediate { text, cursor_chars } => {
                assert_eq!(text, "cat Cargo.toml ");
                assert_eq!(cursor_chars, text.chars().count());
            }
            other => panic!("expected Immediate completion, got {other:?}"),
        }
    }

    #[test]
    fn history_popup_navigation_and_ratatui_render() {
        assert!(HistoryPopup::new(Vec::new()).is_none());

        let mut popup = HistoryPopup::new(vec![
            HistoryEntry {
                command: "cargo test".to_owned(),
                start_y: 25,
            },
            HistoryEntry {
                command: "git status".to_owned(),
                start_y: 10,
            },
            HistoryEntry {
                command: "ls -la".to_owned(),
                start_y: 0,
            },
        ])
        .expect("non-empty history should open popup");

        assert_eq!(popup.selected_entry().unwrap().command, "cargo test");
        assert_eq!(popup.selected_entry().unwrap().start_y, 25);

        popup.move_down();
        assert_eq!(popup.selected_entry().unwrap().command, "git status");
        assert_eq!(popup.selected_entry().unwrap().start_y, 10);

        popup.move_down();
        assert_eq!(popup.selected_entry().unwrap().command, "ls -la");
        assert_eq!(popup.selected_entry().unwrap().start_y, 0);

        // Wrap back to newest.
        popup.move_down();
        assert_eq!(popup.selected_entry().unwrap().command, "cargo test");

        // Wrap up to oldest.
        popup.move_up();
        assert_eq!(popup.selected_entry().unwrap().command, "ls -la");

        let buf = popup
            .render_buffer(80, 20)
            .expect("should render history popup");
        let mut rendered = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                rendered.push_str(buf[(x, y)].symbol());
            }
            rendered.push('\n');
        }
        assert!(rendered.contains("History (3/3)"), "missing title:\n{rendered}");
        assert!(rendered.contains("cargo test"), "missing command:\n{rendered}");
        assert!(rendered.contains("> ls -la"), "missing highlighted item:\n{rendered}");
    }
}
