mod click_action;
mod completion;
mod config;
#[cfg(all(windows, target_env = "msvc"))]
mod embedded_dll;
mod file_menu;
mod fonts;
mod input;
mod input_bar;
mod pty;
mod search;
mod sidebar;
mod tab_bar;

use std::cell::RefCell;
use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, Instant};

use libghostty_vt::fmt::Format;
use libghostty_vt::key;
use libghostty_vt::render::{CellIterator, CursorVisualStyle, Dirty, RowIterator};
use libghostty_vt::screen::{CellWide, Screen, TrackedGridRef};
use libghostty_vt::selection::gesture::{
    DragEvent, Geometry, Gesture, PressEvent, ReleaseEvent,
};
use libghostty_vt::selection::{FormatOptions, SelectLineOptions, SelectWordOptions};
use libghostty_vt::style::{PaletteIndex, RgbColor, Style, Underline};
use libghostty_vt::terminal::{Point, PointCoordinate, PointSpace, ScrollViewport};
use libghostty_vt::{RenderState, Terminal, TerminalOptions};
use vizia::prelude::*;
use vizia::vg;

use crate::fonts::MonoFonts;
use crate::pty::{PtyEvent, PtySession};

const DEFAULT_COLS: u16 = 100;
const DEFAULT_ROWS: u16 = 30;
const MAX_PTY_BYTES_PER_FRAME: usize = 32 * 1024;
const MAX_PTY_DRAIN_TIME: Duration = Duration::from_millis(4);
const EVEN_BLOCK_BG: RgbColor = RgbColor {
    r: 0x1E,
    g: 0x1E,
    b: 0x2E,
};
const ODD_BLOCK_BG: RgbColor = RgbColor {
    r: 0x26,
    g: 0x26,
    b: 0x3A,
};
const ERROR_TEXT_FG: RgbColor = RgbColor {
    r: 0xF3,
    g: 0x8B,
    b: 0xA8,
};
const SELECTION_BG: RgbColor = RgbColor {
    r: 0x3B,
    g: 0x4C,
    b: 0x73,
};
const BLOCK_SEPARATOR_COLOR: vg::Color = vg::Color::from_rgb(0x45, 0x47, 0x5A);

fn main() -> anyhow::Result<()> {
    #[cfg(all(windows, target_env = "msvc"))]
    embedded_dll::ensure_loaded()?;

    if matches!(std::env::args().nth(1).as_deref(), Some("--version" | "-V")) {
        println!(
            "{} {}",
            option_env!("CARGO_BIN_NAME").unwrap_or("NewTerm"),
            env!("CARGO_PKG_VERSION")
        );
        return Ok(());
    }

    let initial_config = config::Config::load();
    let fallback_cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let (initial_tabs, initial_active) = initial_config.resolved_tabs(&fallback_cwd);
    let active_tab = initial_tabs[initial_active].clone();

    let mut app = Application::new(move |cx| {
        let cfg = initial_config.clone();
        let active_tab = active_tab.clone();
        VStack::new(cx, |cx| {
            let initial_prompt = input_bar::format_prompt_from_path(&active_tab.cwd);
            let initial_tab_title = active_tab
                .title
                .clone()
                .unwrap_or_else(|| dir_basename(&active_tab.cwd));
            let tab_bar_entity = tab_bar::TabBarView::new(cx, initial_tab_title).entity();

            let mut output_entity = Entity::root();
            let mut sidebar_entity = Entity::root();
            HStack::new(cx, |cx| {
                output_entity = TerminalView::new(cx, cfg.clone()).entity();
                sidebar_entity = sidebar::FileSidebarView::new(cx, cfg.font_size).entity();
            })
            .width(Stretch(1.0))
            .height(Stretch(1.0));

            cx.emit_to(
                tab_bar_entity,
                tab_bar::TabBarEvent::SetOutputEntity(output_entity),
            );
            cx.emit_to(output_entity, TerminalEvent::SetTabBarEntity(tab_bar_entity));
            cx.emit_to(output_entity, TerminalEvent::SetSidebarEntity(sidebar_entity));
            let divider_entity =
                input_bar::PromptDividerView::new(cx, initial_prompt).entity();
            cx.emit_to(output_entity, TerminalEvent::SetDividerEntity(divider_entity));
            let input_entity =
                input_bar::TerminalInputView::new(cx, output_entity, cfg.font_size).entity();
            cx.emit_to(output_entity, TerminalEvent::SetInputEntity(input_entity));
        })
        .width(Stretch(1.0))
        .height(Stretch(1.0))
        .background_color(Color::rgb(0x1E, 0x1E, 0x2E));
    })
    .title("NewTerm — bash")
    .inner_size((920, 560));

    if let Some((w, h, rgba)) = load_window_icon() {
        app = app.icon(w, h, rgba);
    }

    app.run()
        .map_err(|err| anyhow::anyhow!("vizia application failed: {err}"))
}

fn load_window_icon() -> Option<(u32, u32, Vec<u8>)> {
    let data = vg::Data::new_copy(include_bytes!("../assets/icon.png"));
    let image = vg::Image::from_encoded(data)?;
    let w = image.width();
    let h = image.height();
    let info = vg::ImageInfo::new(
        (w, h),
        vg::ColorType::RGBA8888,
        vg::AlphaType::Unpremul,
        None,
    );
    let mut pixels = vec![0u8; (w as usize) * (h as usize) * 4];
    let ok = image.read_pixels(
        &info,
        &mut pixels,
        (w as usize) * 4,
        (0, 0),
        vg::image::CachingHint::Disallow,
    );
    ok.then_some((w as u32, h as u32, pixels))
}

pub(crate) enum TerminalEvent {
    PtyWake(usize),
    SendInput(Vec<u8>),
    SubmitCommand(String),
    CopySelection,
    CompleteInput { text: String, cursor: usize },
    OpenHistory,
    PopupMoveUp,
    PopupMoveDown,
    PopupAccept,
    PopupCancel,
    OpenSearch,
    CloseSearch,
    SearchChar(char),
    SearchPaste(String),
    SearchBackspace,
    SearchNext,
    SearchPrev,
    AdjustFontSize(f32),
    ResetFontSize,
    NewTab,
    SelectTab(usize),
    NextTab,
    PrevTab,
    CloseTab(usize),
    CloseActiveTab,
    OpenTabMenu { tab_idx: usize, anchor_x: f32 },
    RenameTab { tab_idx: usize, name: Option<String> },
    CancelTabRename,
    SetTabBarEntity(Entity),
    SetSidebarEntity(Entity),
    SetDividerEntity(Entity),
    SetInputEntity(Entity),
}

enum ActivePopup {
    Completion(completion::CompletionPopup),
    History(completion::HistoryPopup),
}

struct CommandBlock {
    id: usize,
    command: String,
    cwd: PathBuf,
    failed: bool,
    start: TrackedGridRef,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ResolvedBlock {
    start_y: u64,
    id: usize,
    command: String,
    cwd: PathBuf,
    failed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RowBlockInfo<'a> {
    block_id: Option<usize>,
    prev_block_id: Option<usize>,
    header_command: Option<&'a str>,
    failed: bool,
}

#[derive(Default)]
struct CommandBlocks {
    blocks: Vec<CommandBlock>,
    next_id: usize,
    active_block_id: Option<usize>,
}

impl CommandBlocks {
    fn record_start(&mut self, terminal: &Terminal<'_, '_>, command: &str, cwd: PathBuf) {
        let trimmed = command.trim();
        if trimmed.is_empty() || terminal.active_screen().ok() != Some(Screen::Primary) {
            return;
        }
        let Ok(cursor_y) = terminal.cursor_y() else {
            return;
        };
        let Ok(tracked) = terminal.track_grid_ref(Point::Active(PointCoordinate {
            x: 0,
            y: u32::from(cursor_y),
        })) else {
            return;
        };
        let new_y = tracked
            .point(PointSpace::Screen)
            .ok()
            .flatten()
            .map(|c| c.y);
        let last_y = self
            .blocks
            .last()
            .and_then(|b| b.start.point(PointSpace::Screen).ok().flatten())
            .map(|c| c.y);

        if new_y.is_some() && new_y == last_y {
            if let Some(last) = self.blocks.last_mut() {
                last.command = trimmed.to_string();
                last.cwd = cwd;
                last.failed = false;
                self.active_block_id = Some(last.id);
            }
            return;
        }

        let id = self.next_id;
        self.next_id += 1;
        self.active_block_id = Some(id);
        self.blocks.push(CommandBlock {
            id,
            command: trimmed.to_string(),
            cwd,
            failed: false,
            start: tracked,
        });
    }

    fn finish_active_block(&mut self, exit_code: i32) {
        let Some(active_id) = self.active_block_id.take() else {
            return;
        };
        if let Some(block) = self.blocks.iter_mut().rev().find(|b| b.id == active_id) {
            block.failed = exit_code != 0;
        }
    }

    fn resolve(&mut self) -> Vec<ResolvedBlock> {
        let mut resolved = Vec::with_capacity(self.blocks.len());
        self.blocks.retain(|block| {
            if let Ok(Some(coord)) = block.start.point(PointSpace::Screen) {
                resolved.push(ResolvedBlock {
                    start_y: u64::from(coord.y),
                    id: block.id,
                    command: block.command.clone(),
                    cwd: block.cwd.clone(),
                    failed: block.failed,
                });
                true
            } else {
                false
            }
        });
        resolved.sort_by_key(|b| (b.start_y, b.id));

        let mut deduped: Vec<ResolvedBlock> = Vec::with_capacity(resolved.len());
        for block in resolved {
            if let Some(last) = deduped.last_mut()
                && last.start_y == block.start_y
            {
                last.id = block.id;
                last.command = block.command;
                last.cwd = block.cwd;
                last.failed = block.failed;
            } else {
                deduped.push(block);
            }
        }
        deduped
    }
}

fn row_block_info<'a>(
    resolved: &'a [ResolvedBlock],
    row_screen_y: u64,
    last_output_screen_y: u64,
    cursor_x: u16,
) -> RowBlockInfo<'a> {
    if resolved.is_empty() {
        return RowBlockInfo {
            block_id: None,
            prev_block_id: None,
            header_command: None,
            failed: false,
        };
    }

    let idx = resolved.partition_point(|b| b.start_y <= row_screen_y);
    if idx == 0 {
        let block_id = (resolved[0].id > 0).then_some(resolved[0].id - 1);
        return RowBlockInfo {
            block_id,
            prev_block_id: None,
            header_command: None,
            failed: false,
        };
    }

    let block = &resolved[idx - 1];
    let is_header = row_screen_y == block.start_y;
    let is_active_row = row_screen_y < last_output_screen_y
        || (row_screen_y == last_output_screen_y && (cursor_x > 0 || is_header));

    if !is_active_row {
        return RowBlockInfo {
            block_id: None,
            prev_block_id: None,
            header_command: None,
            failed: false,
        };
    }

    let prev_block_id = if is_header {
        if idx >= 2 {
            Some(resolved[idx - 2].id)
        } else if block.id > 0 {
            Some(block.id - 1)
        } else {
            None
        }
    } else {
        None
    };

    RowBlockInfo {
        block_id: Some(block.id),
        prev_block_id,
        header_command: is_header.then_some(block.command.as_str()),
        failed: block.failed,
    }
}

fn block_bg(block_id: Option<usize>, default_bg: RgbColor) -> RgbColor {
    match block_id {
        Some(id) if id % 2 == 1 => ODD_BLOCK_BG,
        Some(_) => EVEN_BLOCK_BG,
        None => default_bg,
    }
}

fn truncate_command_label(cmd: &str, max_chars: usize) -> String {
    let single_line = cmd.trim().replace(['\r', '\n'], " ");
    if max_chars == 0 {
        return String::new();
    }
    if single_line.chars().count() <= max_chars {
        return single_line;
    }
    if max_chars == 1 {
        return "…".to_string();
    }
    let mut out: String = single_line.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PromptSignal {
    CommandStarted,
    PromptReady,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct OscBatchSignals {
    prompt_signal: Option<PromptSignal>,
    exit_code: Option<i32>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum OscParseState {
    #[default]
    Idle,
    Esc,
    OscPayload,
    OscEsc,
}

#[derive(Default)]
struct OscPromptTracker {
    state: OscParseState,
    prefix: Vec<u8>,
}

impl OscPromptTracker {
    fn feed(&mut self, bytes: &[u8]) -> OscBatchSignals {
        let mut out = OscBatchSignals::default();
        for &b in bytes {
            match self.state {
                OscParseState::Idle => {
                    if b == 0x1B {
                        self.state = OscParseState::Esc;
                    }
                }
                OscParseState::Esc => {
                    if b == b']' {
                        self.prefix.clear();
                        self.state = OscParseState::OscPayload;
                    } else if b == 0x1B {
                        self.state = OscParseState::Esc;
                    } else {
                        self.state = OscParseState::Idle;
                    }
                }
                OscParseState::OscPayload => match b {
                    0x07 => {
                        apply_osc_prefix(&self.prefix, &mut out);
                        self.prefix.clear();
                        self.state = OscParseState::Idle;
                    }
                    0x1B => {
                        self.state = OscParseState::OscEsc;
                    }
                    0x18 | 0x1A => {
                        self.prefix.clear();
                        self.state = OscParseState::Idle;
                    }
                    _ => {
                        if self.prefix.len() < 32 {
                            self.prefix.push(b);
                        }
                    }
                },
                OscParseState::OscEsc => {
                    if b == b'\\' {
                        apply_osc_prefix(&self.prefix, &mut out);
                        self.prefix.clear();
                        self.state = OscParseState::Idle;
                    } else if b == b']' {
                        self.prefix.clear();
                        self.state = OscParseState::OscPayload;
                    } else if b == 0x1B {
                        self.prefix.clear();
                        self.state = OscParseState::Esc;
                    } else {
                        self.prefix.clear();
                        self.state = OscParseState::Idle;
                    }
                }
            }
        }
        out
    }
}

fn apply_osc_prefix(prefix: &[u8], out: &mut OscBatchSignals) {
    if prefix == b"133;C" || prefix.starts_with(b"133;C;") {
        out.prompt_signal = Some(PromptSignal::CommandStarted);
    } else if prefix == b"133;D" {
        out.prompt_signal = Some(PromptSignal::PromptReady);
    } else if let Some(rest) = prefix.strip_prefix(b"133;D;") {
        out.prompt_signal = Some(PromptSignal::PromptReady);
        let code_bytes = rest.split(|&b| b == b';').next().unwrap_or(rest);
        if let Ok(code_str) = std::str::from_utf8(code_bytes)
            && let Ok(code) = code_str.trim().parse::<i32>()
        {
            out.exit_code = Some(code);
        }
    } else if prefix == b"133;A"
        || prefix.starts_with(b"133;A;")
        || prefix.starts_with(b"7;")
    {
        out.prompt_signal = Some(PromptSignal::PromptReady);
    }
}

struct TerminalTab {
    id: usize,
    selection_gesture: Gesture<'static>,
    terminal: Terminal<'static, 'static>,
    pty: Option<PtySession>,
    blocks: CommandBlocks,
    last_title: String,
    last_pwd: String,
    initial_cwd: PathBuf,
    custom_title: Option<String>,
    readline_dirty: bool,
    awaiting_tab_sync: bool,
    last_tab_state: Option<(String, usize)>,
    active_popup: Option<ActivePopup>,
    osc_tracker: OscPromptTracker,
    command_running: bool,
    selecting: bool,
    pending_click_action: Option<(f32, f32, click_action::ClickAction)>,
}

impl Drop for TerminalTab {
    fn drop(&mut self) {
        self.selection_gesture.reset(&self.terminal);
    }
}

impl TerminalTab {
    fn new(
        id: usize,
        cols: u16,
        rows: u16,
        initial_cwd: PathBuf,
        custom_title: Option<String>,
    ) -> anyhow::Result<Self> {
        let mut terminal = Terminal::new(TerminalOptions {
            cols,
            rows,
            max_scrollback: 10_000,
        })?;
        apply_dark_theme(&mut terminal)?;

        Ok(Self {
            id,
            selection_gesture: Gesture::new()?,
            terminal,
            pty: None,
            blocks: CommandBlocks::default(),
            last_title: String::new(),
            last_pwd: String::new(),
            initial_cwd,
            custom_title,
            readline_dirty: false,
            awaiting_tab_sync: false,
            last_tab_state: None,
            active_popup: None,
            osc_tracker: OscPromptTracker::default(),
            command_running: false,
            selecting: false,
            pending_click_action: None,
        })
    }

    fn selected_text(&self) -> Option<String> {
        let bytes = self
            .terminal
            .format_selection_alloc(
                None,
                FormatOptions::new()
                    .with_emit_format(Format::Plain)
                    .with_unwrap(true)
                    .with_trim(true),
            )
            .ok()??;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        (!text.is_empty()).then_some(text)
    }

    fn has_selection(&self) -> bool {
        self.selected_text().is_some()
    }

    fn clear_selection(&mut self) {
        let _ = self.terminal.set_selection(None);
        self.selection_gesture.reset(&self.terminal);
        self.selecting = false;
        self.pending_click_action = None;
    }

    fn start_pty(
        &mut self,
        entity: Entity,
        mut pty_proxy: ContextProxy,
        cols: u16,
        rows: u16,
        cell_w_px: u16,
        cell_h_px: u16,
    ) -> anyhow::Result<()> {
        let tab_id = self.id;
        let pty = PtySession::spawn_in_dir(
            cols,
            rows,
            cell_w_px,
            cell_h_px,
            Some(&self.initial_cwd),
            move || {
                let _ = pty_proxy.emit_to(entity, TerminalEvent::PtyWake(tab_id));
            },
        )?;

        let writer = pty.writer_handle();
        self.terminal.on_pty_write(move |_term, data| {
            if let Ok(mut w) = writer.try_borrow_mut() {
                let _ = w.write_all(data);
                let _ = w.flush();
            }
        })?;

        self.pty = Some(pty);
        Ok(())
    }

    fn write_pty(&self, data: &[u8]) {
        if !data.is_empty()
            && let Some(pty) = &self.pty
        {
            pty.write_all(data);
        }
    }

    fn current_cwd(&self) -> PathBuf {
        completion::path_from_osc7(&self.last_pwd)
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| self.initial_cwd.clone())
    }

    fn prompt_label(&self) -> String {
        input_bar::format_prompt_from_pwd(&self.last_pwd)
            .unwrap_or_else(|| input_bar::format_prompt_from_path(&self.initial_cwd))
    }

    fn tab_title(&self) -> String {
        if let Some(title) = self.custom_title.as_deref()
            && !title.trim().is_empty()
        {
            return title.to_owned();
        }
        dir_basename(&self.current_cwd())
    }
}

fn dir_basename(path: &std::path::Path) -> String {
    if let Some(name) = path.file_name().and_then(|n| n.to_str())
        && !name.is_empty()
    {
        return name.to_owned();
    }
    let fallback = path.to_string_lossy().replace('\\', "/");
    if fallback.is_empty() {
        "/".to_owned()
    } else {
        fallback
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct HoveredLink {
    row: u16,
    start_col: u16,
    end_col: u16,
    action: click_action::ClickAction,
}

fn selection_drag_x(x: f32, cell_w: f32, geometry_cell_w: u32) -> f64 {
    f64::from(x) / f64::from(cell_w) * f64::from(geometry_cell_w)
}

struct TerminalCore {
    tabs: Vec<TerminalTab>,
    active_tab: usize,
    next_tab_id: usize,
    render_state: RenderState<'static>,
    row_iter: RowIterator<'static>,
    cell_iter: CellIterator<'static>,
    key_encoder: key::Encoder<'static>,
    key_event: key::Event<'static>,
    press_event: PressEvent<'static>,
    drag_event: DragEvent<'static>,
    release_event: ReleaseEvent<'static>,
    start_instant: Instant,
    click_router: click_action::ClickRouter,
    hovered_link: Option<HoveredLink>,
    file_menu: Option<file_menu::FileContextMenu>,
    tab_menu: Option<tab_bar::TabContextMenu>,
    search: search::SearchState,
    self_entity: Option<Entity>,
    ui_proxy: Option<ContextProxy>,
    tab_bar_entity: Option<Entity>,
    sidebar_entity: Option<Entity>,
    divider_entity: Option<Entity>,
    input_entity: Option<Entity>,
    cols: u16,
    rows: u16,
    cell_w_px: u16,
    cell_h_px: u16,
    grapheme_buf: String,
    run_buf: String,
    fonts: MonoFonts,
    ui_font: fonts::UiFont,
    config: config::Config,
    persist_config: bool,
    base_font_size: f32,
    focused: bool,
}

impl Drop for TerminalCore {
    fn drop(&mut self) {
        if self.persist_config && !self.tabs.is_empty() {
            self.save_session_config();
        }
    }
}

impl TerminalCore {
    #[cfg(test)]
    fn new() -> anyhow::Result<Self> {
        Self::new_with_config(config::Config::default(), false)
    }

    fn new_with_config(cfg: config::Config, persist_config: bool) -> anyhow::Result<Self> {
        let fallback_cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let (resolved_tabs, active_tab) = cfg.resolved_tabs(&fallback_cwd);
        let font_size = config::clamp_font_size(cfg.font_size);

        let mut tabs = Vec::with_capacity(resolved_tabs.len());
        for (id, tab_cfg) in resolved_tabs.into_iter().enumerate() {
            tabs.push(TerminalTab::new(
                id,
                DEFAULT_COLS,
                DEFAULT_ROWS,
                tab_cfg.cwd,
                tab_cfg.title,
            )?);
        }
        let next_tab_id = tabs.len();

        let mut normalized_cfg = cfg;
        normalized_cfg.font_size = font_size;

        Ok(Self {
            tabs,
            active_tab,
            next_tab_id,
            render_state: RenderState::new()?,
            row_iter: RowIterator::new()?,
            cell_iter: CellIterator::new()?,
            key_encoder: key::Encoder::new()?,
            key_event: key::Event::new()?,
            press_event: PressEvent::new()?,
            drag_event: DragEvent::new()?,
            release_event: ReleaseEvent::new()?,
            start_instant: Instant::now(),
            click_router: click_action::ClickRouter::with_defaults(),
            hovered_link: None,
            file_menu: None,
            tab_menu: None,
            search: search::SearchState::default(),
            self_entity: None,
            ui_proxy: None,
            tab_bar_entity: None,
            sidebar_entity: None,
            divider_entity: None,
            input_entity: None,
            cols: DEFAULT_COLS,
            rows: DEFAULT_ROWS,
            cell_w_px: 9,
            cell_h_px: 18,
            grapheme_buf: String::with_capacity(16),
            run_buf: String::with_capacity(128),
            fonts: MonoFonts::load(),
            ui_font: fonts::UiFont::load(),
            config: normalized_cfg,
            persist_config,
            base_font_size: font_size,
            focused: false,
        })
    }

    fn snapshot_config(&self) -> config::Config {
        config::Config {
            font_size: self.base_font_size,
            tabs: self
                .tabs
                .iter()
                .map(|tab| config::TabConfig {
                    cwd: tab.current_cwd().to_string_lossy().into_owned(),
                    title: tab.custom_title.clone(),
                })
                .collect(),
            active_tab: self.active_tab.min(self.tabs.len().saturating_sub(1)),
        }
    }

    fn save_session_config(&mut self) {
        if !self.persist_config {
            return;
        }
        self.config = self.snapshot_config();
        self.config.save();
    }

    fn active(&self) -> &TerminalTab {
        &self.tabs[self.active_tab]
    }

    fn active_mut(&mut self) -> &mut TerminalTab {
        &mut self.tabs[self.active_tab]
    }

    fn start_initial_pty(
        &mut self,
        entity: Entity,
        pty_proxy: ContextProxy,
        ui_proxy: ContextProxy,
    ) -> anyhow::Result<()> {
        self.self_entity = Some(entity);
        self.ui_proxy = Some(ui_proxy);
        let cols = self.cols;
        let rows = self.rows;
        let cw = self.cell_w_px;
        let ch = self.cell_h_px;
        let mut first_err: Option<anyhow::Error> = None;
        for tab in &mut self.tabs {
            if let Err(err) = tab.start_pty(entity, pty_proxy.clone(), cols, rows, cw, ch)
                && first_err.is_none()
            {
                first_err = Some(err);
            }
        }
        match first_err {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    fn emit_wake(&mut self, tab_id: usize) {
        if let (Some(entity), Some(proxy)) = (self.self_entity, self.ui_proxy.as_mut()) {
            let _ = proxy.emit_to(entity, TerminalEvent::PtyWake(tab_id));
        }
    }

    fn release_wake_and_rewake_tab(&mut self, tab_idx: usize) {
        let Some(tab) = self.tabs.get(tab_idx) else {
            return;
        };
        let tab_id = tab.id;
        let should_rewake = tab
            .pty
            .as_ref()
            .is_some_and(PtySession::release_wake_and_should_rewake);
        if should_rewake {
            self.emit_wake(tab_id);
        }
    }

    fn resize_to_bounds(&mut self, width: f32, height: f32, cell_w: f32, cell_h: f32) -> bool {
        if width <= 0.0 || height <= 0.0 {
            return false;
        }
        let new_cols = ((width / cell_w).floor() as i32).max(2) as u16;
        let new_rows = ((height / cell_h).floor() as i32).max(2) as u16;
        if new_cols == self.cols && new_rows == self.rows {
            return false;
        }

        self.cols = new_cols;
        self.rows = new_rows;
        let cw_px = cell_w.round().max(1.0) as u32;
        let ch_px = cell_h.round().max(1.0) as u32;
        self.cell_w_px = cw_px as u16;
        self.cell_h_px = ch_px as u16;
        for tab in &mut self.tabs {
            let _ = tab.terminal.resize(new_cols, new_rows, cw_px, ch_px);
            if let Some(pty) = &tab.pty {
                pty.resize(new_cols, new_rows, cw_px as u16, ch_px as u16);
            }
        }
        true
    }

    fn write_pty(&self, data: &[u8]) {
        self.active().write_pty(data);
    }

    fn copy_selection(&self, cx: &mut EventContext) -> bool {
        if let Some(text) = self.active().selected_text() {
            let _ = cx.set_clipboard(text);
            true
        } else {
            false
        }
    }

    fn clamp_viewport_coord(
        &mut self,
        bounds: BoundingBox,
        scale: f32,
        mx: f32,
        my: f32,
    ) -> (u16, u32, f32, f32) {
        let size_px = self.base_font_size * scale;
        let (_, _, _, _, cell_w, cell_h, _) = self.fonts.fonts_for_size(size_px);
        let max_col = i32::from(self.cols.saturating_sub(1));
        let max_row = i32::from(self.rows.saturating_sub(1));
        let col = (((mx - bounds.x) / cell_w).floor() as i32).clamp(0, max_col) as u16;
        let row = (((my - bounds.y) / cell_h).floor() as i32).clamp(0, max_row) as u32;
        (col, row, cell_w, cell_h)
    }

    fn begin_selection_press(
        &mut self,
        bounds: BoundingBox,
        scale: f32,
        mx: f32,
        my: f32,
        click_hint: u8,
    ) {
        let (col, row, _, _) = self.clamp_viewport_coord(bounds, scale, mx, my);
        let active_idx = self.active_tab;
        let tab = &mut self.tabs[active_idx];
        let _ = self
            .press_event
            .set_position((mx - bounds.x) as f64, (my - bounds.y) as f64)
            .and_then(|ev| ev.set_time(self.start_instant.elapsed()))
            .and_then(|ev| ev.set_repeat_interval(Duration::from_millis(600)))
            .and_then(|ev| ev.set_repeat_distance(16.0 * f64::from(scale)));

        let point = Point::Viewport(PointCoordinate { x: col, y: row });
        if let Ok(grid_ref) = tab.terminal.grid_ref(point) {
            let mut sel = self
                .press_event
                .apply(&mut tab.selection_gesture, &tab.terminal, grid_ref)
                .ok()
                .flatten();

            let count = tab.selection_gesture.click_count(&tab.terminal).unwrap_or(0);
            if click_hint == 2 && (sel.is_none() || count < 2) {
                if let Ok(g2) = tab.terminal.grid_ref(point) {
                    sel = tab
                        .terminal
                        .select_word(SelectWordOptions::new(g2))
                        .ok()
                        .flatten();
                }
            } else if click_hint >= 3 && (sel.is_none() || count < 3) {
                if let Ok(g2) = tab.terminal.grid_ref(point) {
                    sel = tab
                        .terminal
                        .select_line(SelectLineOptions::new(g2))
                        .ok()
                        .flatten();
                }
            }
            let _ = tab.terminal.set_selection(sel.as_ref());
        }
        tab.selecting = true;
    }

    fn update_selection_drag(
        &mut self,
        bounds: BoundingBox,
        scale: f32,
        mx: f32,
        my: f32,
        rectangle: bool,
    ) {
        let (col, row, cell_w, _) = self.clamp_viewport_coord(bounds, scale, mx, my);
        let active_idx = self.active_tab;
        let tab = &mut self.tabs[active_idx];
        if let Some((px, py, _)) = tab.pending_click_action.as_ref()
            && (mx - px).hypot(my - py) >= 3.0 * scale
        {
            tab.pending_click_action = None;
        }
        if tab.pending_click_action.is_some() {
            return;
        }

        let geometry = Geometry {
            columns: u32::from(self.cols.max(1)),
            cell_width: cell_w.round().max(1.0) as u32,
            padding_left: 0,
            screen_height: bounds.h.round().max(1.0) as u32,
        };
        let _ = self
            .drag_event
            .set_position(
                selection_drag_x(mx - bounds.x, cell_w, geometry.cell_width),
                (my - bounds.y) as f64,
            )
            .and_then(|ev| ev.set_rectangle(rectangle));

        if let Ok(grid_ref) = tab
            .terminal
            .grid_ref(Point::Viewport(PointCoordinate { x: col, y: row }))
            && let Ok(sel) =
                self.drag_event
                    .apply(&mut tab.selection_gesture, &tab.terminal, grid_ref, geometry)
        {
            let _ = tab.terminal.set_selection(sel.as_ref());
        }
    }

    fn finish_selection_release(
        &mut self,
        bounds: BoundingBox,
        scale: f32,
        mx: f32,
        my: f32,
    ) -> Option<click_action::ClickAction> {
        let (col, row, _, _) = self.clamp_viewport_coord(bounds, scale, mx, my);
        let active_idx = self.active_tab;
        let tab = &mut self.tabs[active_idx];
        tab.selecting = false;
        let grid_ref = tab
            .terminal
            .grid_ref(Point::Viewport(PointCoordinate { x: col, y: row }))
            .ok();
        let _ = self
            .release_event
            .apply(&mut tab.selection_gesture, &tab.terminal, grid_ref);

        let did_drag = tab.selection_gesture.dragged(&tab.terminal).unwrap_or(false);
        let click_count = tab.selection_gesture.click_count(&tab.terminal).unwrap_or(1);
        let pending = tab.pending_click_action.take();
        if !did_drag && click_count <= 1 {
            pending.map(|(_, _, action)| action)
        } else {
            None
        }
    }

    fn set_tab_running(&mut self, cx: &mut EventContext, tab_idx: usize, running: bool) {
        let Some(tab) = self.tabs.get_mut(tab_idx) else {
            return;
        };
        if tab.command_running != running {
            tab.command_running = running;
            if tab_idx == self.active_tab
                && let Some(input_entity) = self.input_entity
            {
                cx.emit_to(input_entity, input_bar::InputBarEvent::SetRunning(running));
            }
            self.sync_tab_bar(cx);
        }
    }

    fn close_file_menu(&mut self, cx: &mut EventContext, restore_input_focus: bool) {
        if self.file_menu.take().is_some() {
            cx.emit(WindowEvent::SetCursor(CursorIcon::Default));
            cx.needs_redraw();
        }
        if restore_input_focus && let Some(input_entity) = self.input_entity {
            cx.emit_to(input_entity, input_bar::InputBarEvent::Focus);
        }
    }

    fn close_tab_menu(&mut self, cx: &mut EventContext, restore_input_focus: bool) {
        if self.tab_menu.take().is_some() {
            cx.emit(WindowEvent::SetCursor(CursorIcon::Default));
            cx.needs_redraw();
        }
        if restore_input_focus && let Some(input_entity) = self.input_entity {
            cx.emit_to(input_entity, input_bar::InputBarEvent::Focus);
        }
    }

    fn begin_tab_rename(&mut self, cx: &mut EventContext, tab_idx: usize) {
        self.close_tab_menu(cx, false);
        if let Some(tab) = self.tabs.get(tab_idx)
            && let Some(tab_bar_entity) = self.tab_bar_entity
        {
            cx.emit_to(
                tab_bar_entity,
                tab_bar::TabBarEvent::BeginRename {
                    tab_idx,
                    current_title: tab.tab_title(),
                },
            );
        }
    }

    fn rename_tab(&mut self, cx: &mut EventContext, tab_idx: usize, name: Option<String>) {
        if let Some(tab) = self.tabs.get_mut(tab_idx) {
            tab.custom_title = name.and_then(|s| {
                let trimmed = s.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_owned())
            });
            self.save_session_config();
            self.sync_tab_bar(cx);
        }
        if let Some(input_entity) = self.input_entity {
            cx.emit_to(input_entity, input_bar::InputBarEvent::Focus);
        }
    }

    fn execute_file_menu_item(
        &mut self,
        cx: &mut EventContext,
        item: file_menu::FileMenuItem,
        path: PathBuf,
        sidebar_kind: Option<click_action::SidebarKind>,
    ) {
        match item {
            file_menu::FileMenuItem::OpenFile => {
                if let Some(kind) = sidebar_kind {
                    if let Some(sidebar_entity) = self.sidebar_entity {
                        cx.emit_to(sidebar_entity, sidebar::SidebarEvent::OpenFile { path, kind });
                    }
                    cx.needs_redraw();
                } else {
                    file_menu::open_in_default_app(&path);
                }
            }
            file_menu::FileMenuItem::OpenInDefaultApp => {
                file_menu::open_in_default_app(&path);
            }
            file_menu::FileMenuItem::RevealInFileManager => {
                file_menu::reveal_in_file_manager(&path);
            }
            file_menu::FileMenuItem::CopyPath => {
                let _ = cx.set_clipboard(path.to_string_lossy().into_owned());
            }
        }
    }

    fn set_active_popup(&mut self, cx: &mut EventContext, popup: Option<ActivePopup>) {
        let is_open = popup.is_some();
        if is_open {
            self.close_file_menu(cx, false);
            self.close_tab_menu(cx, false);
        }
        self.active_mut().active_popup = popup;
        if let Some(input_entity) = self.input_entity {
            cx.emit_to(
                input_entity,
                input_bar::InputBarEvent::SetCompletionOpen(is_open),
            );
        }
    }

    fn scroll_to_screen_y(&mut self, target_y: u64) {
        scroll_terminal_to_screen_y(&mut self.active_mut().terminal, target_y);
    }

    fn scroll_to_search_match(&mut self, screen_y: u64) {
        let context_rows = u64::from(self.rows / 3);
        let target = screen_y.saturating_sub(context_rows);
        self.scroll_to_screen_y(target);
    }

    fn set_search_open(&mut self, cx: &mut EventContext, open: bool) {
        if open {
            self.close_file_menu(cx, false);
            self.close_tab_menu(cx, false);
            self.set_active_popup(cx, None);
            let active_idx = self.active_tab;
            let matched_y = self.search.open(&self.tabs[active_idx].terminal);
            if let Some(y) = matched_y {
                self.scroll_to_search_match(y);
            }
        } else {
            self.search.close();
        }
        if let Some(input_entity) = self.input_entity {
            cx.emit_to(input_entity, input_bar::InputBarEvent::SetSearchOpen(open));
        }
        cx.needs_redraw();
    }

    fn set_font_size(&mut self, cx: &mut EventContext, new_size: f32) {
        let clamped = config::clamp_font_size(new_size);
        if (clamped - self.base_font_size).abs() < f32::EPSILON {
            return;
        }
        self.base_font_size = clamped;
        self.save_session_config();
        self.hovered_link = None;
        if let Some(input_entity) = self.input_entity {
            cx.emit_to(
                input_entity,
                input_bar::InputBarEvent::SetFontSize(clamped),
            );
        }
        if let Some(sidebar_entity) = self.sidebar_entity {
            cx.emit_to(sidebar_entity, sidebar::SidebarEvent::SetFontSize(clamped));
        }
        cx.needs_redraw();
    }

    fn sync_tab_bar(&self, cx: &mut EventContext) {
        if let Some(tab_bar) = self.tab_bar_entity {
            let summaries = self
                .tabs
                .iter()
                .map(|tab| tab_bar::TabSummary {
                    title: tab.tab_title(),
                    running: tab.command_running,
                })
                .collect();
            cx.emit_to(
                tab_bar,
                tab_bar::TabBarEvent::Sync {
                    tabs: summaries,
                    active: self.active_tab,
                },
            );
        }
    }

    fn sync_ui_for_active_tab(&mut self, cx: &mut EventContext) {
        self.hovered_link = None;
        for tab in &mut self.tabs {
            tab.selecting = false;
            tab.pending_click_action = None;
        }
        self.close_file_menu(cx, false);
        cx.emit(WindowEvent::SetCursor(CursorIcon::Default));
        let tab = self.active();
        if let Some(divider) = self.divider_entity {
            cx.emit_to(divider, input_bar::PromptEvent::SetPrompt(tab.prompt_label()));
        }
        if let Some(input_entity) = self.input_entity {
            cx.emit_to(
                input_entity,
                input_bar::InputBarEvent::SetRunning(tab.command_running),
            );
            cx.emit_to(
                input_entity,
                input_bar::InputBarEvent::SetCompletionOpen(tab.active_popup.is_some()),
            );
        }
        let win_title = if tab.last_title.is_empty() {
            "NewTerm — bash".to_owned()
        } else {
            format!("NewTerm — {}", tab.last_title)
        };
        cx.emit(WindowEvent::SetTitle(win_title));
        self.sync_tab_bar(cx);
        cx.needs_redraw();
    }

    fn submit_command(&mut self, cx: &mut EventContext, cmd: &str) {
        self.close_file_menu(cx, false);
        self.set_active_popup(cx, None);
        self.hovered_link = None;
        let active_idx = self.active_tab;
        let mut bytes = Vec::with_capacity(cmd.len() + 3);
        let non_empty = !cmd.trim().is_empty();
        {
            let tab = &mut self.tabs[active_idx];
            tab.terminal.scroll_viewport(ScrollViewport::Bottom);
            if tab.readline_dirty {
                bytes.extend_from_slice(b"\x01\x0b");
                tab.readline_dirty = false;
                tab.awaiting_tab_sync = false;
                tab.last_tab_state = None;
            }
            if non_empty {
                let cwd = tab.current_cwd();
                tab.blocks.record_start(&tab.terminal, cmd, cwd);
            }
        }
        if non_empty {
            self.set_tab_running(cx, active_idx, true);
        }
        bytes.extend_from_slice(cmd.as_bytes());
        bytes.push(b'\r');
        self.write_pty(&bytes);
        cx.needs_redraw();
    }

    fn viewport_cell_and_base_dir(
        &mut self,
        bounds: BoundingBox,
        scale: f32,
        mx: f32,
        my: f32,
    ) -> Option<(u16, usize, PathBuf, PathBuf)> {
        if mx < bounds.x
            || my < bounds.y
            || mx >= bounds.x + bounds.w
            || my >= bounds.y + bounds.h
        {
            return None;
        }
        if self.active().active_popup.is_some() {
            return None;
        }
        if self.active().terminal.active_screen().ok() != Some(Screen::Primary) {
            return None;
        }

        let size_px = self.base_font_size * scale;
        let (_, _, _, _, cell_w, cell_h, _) = self.fonts.fonts_for_size(size_px);
        let col = ((mx - bounds.x) / cell_w).floor() as usize;
        let row = ((my - bounds.y) / cell_h).floor() as u16;
        if row >= self.rows || col >= usize::from(self.cols) {
            return None;
        }

        let active_idx = self.active_tab;
        let active_cwd = self.tabs[active_idx].current_cwd();
        let viewport_top = self.tabs[active_idx]
            .terminal
            .scrollbar()
            .map(|s| s.offset)
            .unwrap_or(0);
        let row_screen_y = viewport_top + u64::from(row);

        // Determine the working directory of the command block containing this row,
        // and skip centered command header rows.
        let resolved_blocks = self.tabs[active_idx].blocks.resolve();
        let base_dir = if resolved_blocks.is_empty() {
            active_cwd.clone()
        } else {
            let idx = resolved_blocks.partition_point(|b| b.start_y <= row_screen_y);
            if idx > 0 {
                let block = &resolved_blocks[idx - 1];
                if block.start_y == row_screen_y {
                    return None;
                }
                block.cwd.clone()
            } else {
                active_cwd.clone()
            }
        };

        Some((row, col, base_dir, active_cwd))
    }

    fn resolve_hover(
        &mut self,
        bounds: BoundingBox,
        scale: f32,
        mx: f32,
        my: f32,
    ) -> Option<HoveredLink> {
        let (row, col, base_dir, active_cwd) =
            self.viewport_cell_and_base_dir(bounds, scale, mx, my)?;
        let active_idx = self.active_tab;
        let row_cells = extract_viewport_row_chars(&self.tabs[active_idx].terminal, row)?;
        let resolved = self
            .click_router
            .resolve_at_col(&row_cells, col, &base_dir, &active_cwd)?;
        Some(HoveredLink {
            row,
            start_col: resolved.start_col,
            end_col: resolved.end_col,
            action: resolved.action,
        })
    }

    fn resolve_file_at_cursor(
        &mut self,
        bounds: BoundingBox,
        scale: f32,
        mx: f32,
        my: f32,
    ) -> Option<(u16, click_action::ResolvedFile)> {
        let (row, col, base_dir, _) =
            self.viewport_cell_and_base_dir(bounds, scale, mx, my)?;
        let active_idx = self.active_tab;
        let row_cells = extract_viewport_row_chars(&self.tabs[active_idx].terminal, row)?;
        let resolved = click_action::resolve_file_at_col(&row_cells, col, &base_dir)?;
        Some((row, resolved))
    }

    fn open_new_tab(&mut self, cx: &mut EventContext) {
        self.close_tab_menu(cx, false);
        let cwd = self.active().current_cwd();
        let tab_id = self.next_tab_id;
        self.next_tab_id += 1;

        let mut tab = match TerminalTab::new(tab_id, self.cols, self.rows, cwd, None) {
            Ok(t) => t,
            Err(err) => {
                eprintln!("failed to create new terminal tab: {err:#}");
                return;
            }
        };

        if let (Some(entity), Some(proxy)) = (self.self_entity, self.ui_proxy.clone())
            && let Err(err) = tab.start_pty(
                entity,
                proxy,
                self.cols,
                self.rows,
                self.cell_w_px,
                self.cell_h_px,
            )
        {
            eprintln!("failed to start bash PTY for new tab: {err:#}");
            return;
        }

        self.tabs.push(tab);
        self.active_tab = self.tabs.len() - 1;
        self.sync_ui_for_active_tab(cx);
    }

    fn select_tab(&mut self, cx: &mut EventContext, idx: usize) {
        self.close_tab_menu(cx, false);
        if idx < self.tabs.len() && idx != self.active_tab {
            self.active_tab = idx;
            self.sync_ui_for_active_tab(cx);
        }
    }

    fn close_tab(&mut self, cx: &mut EventContext, idx: usize) -> bool {
        self.close_tab_menu(cx, false);
        if idx >= self.tabs.len() {
            return false;
        }
        if self.tabs.len() == 1 {
            // Persist the last remaining tab's directory before closing the window.
            self.save_session_config();
        }
        self.tabs.remove(idx);
        if self.tabs.is_empty() {
            return true;
        }
        if idx < self.active_tab || self.active_tab >= self.tabs.len() {
            self.active_tab = self.active_tab.saturating_sub(1).min(self.tabs.len() - 1);
        }
        self.sync_ui_for_active_tab(cx);
        false
    }
}

fn scroll_terminal_to_screen_y(terminal: &mut Terminal<'_, '_>, target_y: u64) {
    if let Ok(sb) = terminal.scrollbar() {
        let delta = target_y as isize - sb.offset as isize;
        if delta != 0 {
            terminal.scroll_viewport(ScrollViewport::Delta(delta));
        }
    }
}

pub struct TerminalView {
    core: RefCell<TerminalCore>,
}

impl TerminalView {
    pub fn new(cx: &mut Context, cfg: config::Config) -> Handle<'_, Self> {
        let core = TerminalCore::new_with_config(cfg, true)
            .expect("failed to initialize libghostty-vt terminal");
        let pty_proxy = cx.get_proxy();
        let ui_proxy = cx.get_proxy();
        let handle = Self {
            core: RefCell::new(core),
        }
        .build(cx, |cx| {
            cx.add_listener(|view: &mut TerminalView, cx, event| {
                event.map(|window_event, meta| {
                    if matches!(window_event, WindowEvent::KeyDown(Code::Tab, _))
                        && cx.focused() == cx.current()
                    {
                        let mut core = view.core.borrow_mut();
                        if core.file_menu.is_some() {
                            core.close_file_menu(cx, true);
                            meta.consume();
                            return;
                        }
                        if core.tab_menu.is_some() {
                            core.close_tab_menu(cx, true);
                            meta.consume();
                            return;
                        }
                        let mods = *cx.modifiers();
                        if mods.ctrl() {
                            let len = core.tabs.len();
                            if len > 1 {
                                let next = if mods.shift() {
                                    (core.active_tab + len - 1) % len
                                } else {
                                    (core.active_tab + 1) % len
                                };
                                core.select_tab(cx, next);
                            }
                            meta.consume();
                            return;
                        }
                        let active_idx = core.active_tab;
                        let core_ref = &mut *core;
                        let encoded = input::encode_key_down(
                            Code::Tab,
                            mods,
                            &mut core_ref.tabs[active_idx].terminal,
                            &mut core_ref.key_encoder,
                            &mut core_ref.key_event,
                        );
                        core_ref.tabs[active_idx].write_pty(&encoded);
                        meta.consume();
                    }
                });
            });
        })
        .width(Stretch(1.0))
        .height(Stretch(1.0))
        .focusable(true);

        let entity = handle.entity();
        handle.modify(|view| {
            if let Err(err) = view
                .core
                .borrow_mut()
                .start_initial_pty(entity, pty_proxy, ui_proxy)
            {
                eprintln!("failed to start bash PTY: {err:#}");
            }
        })
    }
}

impl View for TerminalView {
    fn element(&self) -> Option<&'static str> {
        Some("terminal")
    }

    fn event(&mut self, cx: &mut EventContext, event: &mut Event) {
        event.map(|terminal_event, _| match terminal_event {
            TerminalEvent::PtyWake(tab_id) => {
                let mut core = self.core.borrow_mut();
                let Some(tab_idx) = core.tabs.iter().position(|t| t.id == *tab_id) else {
                    return;
                };
                let is_active = tab_idx == core.active_tab;
                let mut got_output = false;
                let mut should_close = false;
                let mut drained_bytes = 0usize;
                let mut last_prompt_signal = None;
                let mut last_exit_code = None;
                let drain_start = Instant::now();

                {
                    let tab = &mut core.tabs[tab_idx];
                    loop {
                        let recv = tab.pty.as_ref().map(PtySession::try_recv);
                        match recv {
                            Some(Ok(PtyEvent::Output(bytes))) => {
                                drained_bytes += bytes.len();
                                let osc = tab.osc_tracker.feed(&bytes);
                                if let Some(sig) = osc.prompt_signal {
                                    last_prompt_signal = Some(sig);
                                }
                                if let Some(code) = osc.exit_code {
                                    last_exit_code = Some(code);
                                }
                                tab.terminal.vt_write(&bytes);
                                got_output = true;
                                if drained_bytes >= MAX_PTY_BYTES_PER_FRAME
                                    || drain_start.elapsed() >= MAX_PTY_DRAIN_TIME
                                {
                                    break;
                                }
                            }
                            Some(Ok(PtyEvent::Exited)) | Some(Err(TryRecvError::Disconnected)) => {
                                should_close = true;
                                break;
                            }
                            Some(Err(TryRecvError::Empty)) | None => break,
                        }
                    }
                }

                if got_output {
                    if let Some(code) = last_exit_code {
                        core.tabs[tab_idx].blocks.finish_active_block(code);
                    }
                    if is_active {
                        cx.needs_redraw();
                    }
                    match last_prompt_signal {
                        Some(PromptSignal::CommandStarted) => core.set_tab_running(cx, tab_idx, true),
                        Some(PromptSignal::PromptReady) => core.set_tab_running(cx, tab_idx, false),
                        None => {}
                    }

                    let mut tab_bar_dirty = false;
                    let new_title = core.tabs[tab_idx]
                        .terminal
                        .title()
                        .ok()
                        .filter(|t| !t.is_empty() && *t != core.tabs[tab_idx].last_title)
                        .map(str::to_owned);
                    if let Some(title) = new_title {
                        core.tabs[tab_idx].last_title = title.clone();
                        tab_bar_dirty = true;
                        if is_active {
                            cx.emit(WindowEvent::SetTitle(format!("NewTerm — {title}")));
                        }
                    }

                    let new_pwd = core.tabs[tab_idx]
                        .terminal
                        .pwd()
                        .ok()
                        .filter(|p| !p.is_empty() && *p != core.tabs[tab_idx].last_pwd)
                        .map(str::to_owned);
                    if let Some(pwd) = new_pwd {
                        core.tabs[tab_idx].last_pwd = pwd.clone();
                        tab_bar_dirty = true;
                        if is_active
                            && let (Some(divider), Some(prompt)) = (
                                core.divider_entity,
                                input_bar::format_prompt_from_pwd(&pwd),
                            )
                        {
                            cx.emit_to(divider, input_bar::PromptEvent::SetPrompt(prompt));
                        }
                    }

                    if tab_bar_dirty {
                        core.sync_tab_bar(cx);
                    }

                    if is_active
                        && core.tabs[tab_idx].awaiting_tab_sync
                        && let Some((line, cursor_chars)) =
                            extract_active_line(&core.tabs[tab_idx].terminal)
                        && !line.is_empty()
                    {
                        let cursor_byte = line
                            .char_indices()
                            .nth(cursor_chars)
                            .map(|(b, _)| b)
                            .unwrap_or(line.len());
                        if core.tabs[tab_idx].last_tab_state.as_ref()
                            != Some(&(line.clone(), cursor_byte))
                        {
                            core.tabs[tab_idx].last_tab_state = Some((line.clone(), cursor_byte));
                            if let Some(input_entity) = core.input_entity {
                                cx.emit_to(
                                    input_entity,
                                    input_bar::InputBarEvent::SyncCompletedLine {
                                        text: line,
                                        cursor_chars,
                                    },
                                );
                            }
                        }
                    }

                    if !is_active && !should_close {
                        core.release_wake_and_rewake_tab(tab_idx);
                    }
                } else if !should_close {
                    core.release_wake_and_rewake_tab(tab_idx);
                }

                if should_close && core.close_tab(cx, tab_idx) {
                    cx.emit(WindowEvent::WindowClose);
                }
            }
            TerminalEvent::SendInput(bytes) => {
                let mut core = self.core.borrow_mut();
                let tab = core.active_mut();
                if bytes.contains(&0x03) || bytes.contains(&0x04) {
                    tab.readline_dirty = false;
                    tab.awaiting_tab_sync = false;
                    tab.last_tab_state = None;
                }
                tab.terminal.scroll_viewport(ScrollViewport::Bottom);
                tab.write_pty(bytes);
                cx.needs_redraw();
            }
            TerminalEvent::SubmitCommand(cmd) => {
                self.core.borrow_mut().submit_command(cx, cmd);
            }
            TerminalEvent::CopySelection => {
                self.core.borrow().copy_selection(cx);
            }
            TerminalEvent::CompleteInput { text, cursor } => {
                let mut core = self.core.borrow_mut();
                let cwd = core.active().current_cwd();
                match completion::CompletionPopup::open(text, *cursor, &cwd) {
                    completion::CompletionAction::None => {
                        core.set_active_popup(cx, None);
                    }
                    completion::CompletionAction::Immediate { text, cursor_chars } => {
                        core.set_active_popup(cx, None);
                        if let Some(input_entity) = core.input_entity {
                            cx.emit_to(
                                input_entity,
                                input_bar::InputBarEvent::SyncCompletedLine { text, cursor_chars },
                            );
                        }
                    }
                    completion::CompletionAction::ShowPopup(popup) => {
                        core.set_active_popup(cx, Some(ActivePopup::Completion(popup)));
                    }
                }
                cx.needs_redraw();
            }
            TerminalEvent::OpenHistory => {
                let mut core = self.core.borrow_mut();
                if matches!(core.active().active_popup, Some(ActivePopup::History(_))) {
                    core.set_active_popup(cx, None);
                    cx.needs_redraw();
                    return;
                }
                let entries: Vec<completion::HistoryEntry> = core
                    .active_mut()
                    .blocks
                    .resolve()
                    .into_iter()
                    .rev()
                    .map(|b| completion::HistoryEntry {
                        command: b.command,
                        start_y: b.start_y,
                    })
                    .collect();
                if let Some(popup) = completion::HistoryPopup::new(entries) {
                    if let Some(selected) = popup.selected_entry() {
                        core.scroll_to_screen_y(selected.start_y);
                    }
                    core.set_active_popup(cx, Some(ActivePopup::History(popup)));
                } else {
                    core.set_active_popup(cx, None);
                }
                cx.needs_redraw();
            }
            TerminalEvent::PopupMoveUp => {
                let mut core = self.core.borrow_mut();
                let scroll_target = match core.active_mut().active_popup.as_mut() {
                    Some(ActivePopup::Completion(popup)) => {
                        popup.move_up();
                        None
                    }
                    Some(ActivePopup::History(popup)) => {
                        popup.move_up();
                        popup.selected_entry().map(|e| e.start_y)
                    }
                    None => return,
                };
                if let Some(target_y) = scroll_target {
                    core.scroll_to_screen_y(target_y);
                }
                cx.needs_redraw();
            }
            TerminalEvent::PopupMoveDown => {
                let mut core = self.core.borrow_mut();
                let scroll_target = match core.active_mut().active_popup.as_mut() {
                    Some(ActivePopup::Completion(popup)) => {
                        popup.move_down();
                        None
                    }
                    Some(ActivePopup::History(popup)) => {
                        popup.move_down();
                        popup.selected_entry().map(|e| e.start_y)
                    }
                    None => return,
                };
                if let Some(target_y) = scroll_target {
                    core.scroll_to_screen_y(target_y);
                }
                cx.needs_redraw();
            }
            TerminalEvent::PopupAccept => {
                let mut core = self.core.borrow_mut();
                let selection = match core.active().active_popup.as_ref() {
                    Some(ActivePopup::Completion(popup)) => popup.apply_selection(),
                    Some(ActivePopup::History(popup)) => popup.selected_entry().map(|e| {
                        let cursor_chars = e.command.chars().count();
                        (e.command.clone(), cursor_chars)
                    }),
                    None => None,
                };
                core.set_active_popup(cx, None);
                if let (Some((text, cursor_chars)), Some(input_entity)) =
                    (selection, core.input_entity)
                {
                    cx.emit_to(
                        input_entity,
                        input_bar::InputBarEvent::SyncCompletedLine { text, cursor_chars },
                    );
                }
                cx.needs_redraw();
            }
            TerminalEvent::PopupCancel => {
                let mut core = self.core.borrow_mut();
                core.set_active_popup(cx, None);
                cx.needs_redraw();
            }
            TerminalEvent::OpenSearch => {
                let mut core = self.core.borrow_mut();
                let should_open = !core.search.is_open();
                core.set_search_open(cx, should_open);
            }
            TerminalEvent::CloseSearch => {
                self.core.borrow_mut().set_search_open(cx, false);
            }
            TerminalEvent::SearchChar(ch) => {
                let mut core = self.core.borrow_mut();
                let active_idx = core.active_tab;
                let core_ref = &mut *core;
                let matched_y = core_ref
                    .search
                    .push_char(*ch, &core_ref.tabs[active_idx].terminal);
                if let Some(y) = matched_y {
                    core_ref.scroll_to_search_match(y);
                }
                cx.needs_redraw();
            }
            TerminalEvent::SearchPaste(text) => {
                let mut core = self.core.borrow_mut();
                let active_idx = core.active_tab;
                let core_ref = &mut *core;
                let matched_y = core_ref
                    .search
                    .push_str(text, &core_ref.tabs[active_idx].terminal);
                if let Some(y) = matched_y {
                    core_ref.scroll_to_search_match(y);
                }
                cx.needs_redraw();
            }
            TerminalEvent::SearchBackspace => {
                let mut core = self.core.borrow_mut();
                let active_idx = core.active_tab;
                let core_ref = &mut *core;
                let matched_y = core_ref
                    .search
                    .backspace(&core_ref.tabs[active_idx].terminal);
                if let Some(y) = matched_y {
                    core_ref.scroll_to_search_match(y);
                }
                cx.needs_redraw();
            }
            TerminalEvent::SearchNext => {
                let mut core = self.core.borrow_mut();
                if let Some(y) = core.search.next_match() {
                    core.scroll_to_search_match(y);
                }
                cx.needs_redraw();
            }
            TerminalEvent::SearchPrev => {
                let mut core = self.core.borrow_mut();
                if let Some(y) = core.search.prev_match() {
                    core.scroll_to_search_match(y);
                }
                cx.needs_redraw();
            }
            TerminalEvent::AdjustFontSize(delta) => {
                let mut core = self.core.borrow_mut();
                let next = core.base_font_size + *delta;
                core.set_font_size(cx, next);
            }
            TerminalEvent::ResetFontSize => {
                self.core
                    .borrow_mut()
                    .set_font_size(cx, config::DEFAULT_FONT_SIZE);
            }
            TerminalEvent::NewTab => {
                self.core.borrow_mut().open_new_tab(cx);
            }
            TerminalEvent::SelectTab(idx) => {
                self.core.borrow_mut().select_tab(cx, *idx);
            }
            TerminalEvent::NextTab => {
                let mut core = self.core.borrow_mut();
                let len = core.tabs.len();
                if len > 1 {
                    let next = (core.active_tab + 1) % len;
                    core.select_tab(cx, next);
                }
            }
            TerminalEvent::PrevTab => {
                let mut core = self.core.borrow_mut();
                let len = core.tabs.len();
                if len > 1 {
                    let prev = (core.active_tab + len - 1) % len;
                    core.select_tab(cx, prev);
                }
            }
            TerminalEvent::CloseTab(idx) => {
                let should_close = self.core.borrow_mut().close_tab(cx, *idx);
                if should_close {
                    cx.emit(WindowEvent::WindowClose);
                }
            }
            TerminalEvent::CloseActiveTab => {
                let mut core = self.core.borrow_mut();
                let idx = core.active_tab;
                if core.close_tab(cx, idx) {
                    cx.emit(WindowEvent::WindowClose);
                }
            }
            TerminalEvent::OpenTabMenu { tab_idx, anchor_x } => {
                let mut core = self.core.borrow_mut();
                if *tab_idx < core.tabs.len() {
                    core.close_file_menu(cx, false);
                    core.set_active_popup(cx, None);
                    core.hovered_link = None;
                    core.tab_menu = Some(tab_bar::TabContextMenu::new(*tab_idx, *anchor_x));
                    core.focused = true;
                    drop(core);
                    cx.focus();
                    cx.emit(WindowEvent::SetCursor(CursorIcon::Default));
                    cx.needs_redraw();
                }
            }
            TerminalEvent::RenameTab { tab_idx, name } => {
                self.core
                    .borrow_mut()
                    .rename_tab(cx, *tab_idx, name.clone());
            }
            TerminalEvent::CancelTabRename => {
                if let Some(input_entity) = self.core.borrow().input_entity {
                    cx.emit_to(input_entity, input_bar::InputBarEvent::Focus);
                }
            }
            TerminalEvent::SetTabBarEntity(entity) => {
                let mut core = self.core.borrow_mut();
                core.tab_bar_entity = Some(*entity);
                core.sync_tab_bar(cx);
            }
            TerminalEvent::SetSidebarEntity(entity) => {
                self.core.borrow_mut().sidebar_entity = Some(*entity);
            }
            TerminalEvent::SetDividerEntity(entity) => {
                self.core.borrow_mut().divider_entity = Some(*entity);
            }
            TerminalEvent::SetInputEntity(entity) => {
                let mut core = self.core.borrow_mut();
                core.input_entity = Some(*entity);
                if core.active().command_running {
                    cx.emit_to(*entity, input_bar::InputBarEvent::SetRunning(true));
                }
            }
        });

        event.map(|window_event, _| match window_event {
            WindowEvent::WindowClose => {
                let mut core = self.core.borrow_mut();
                if !core.tabs.is_empty() {
                    core.save_session_config();
                }
            }
            WindowEvent::FocusIn => {
                self.core.borrow_mut().focused = true;
                cx.needs_redraw();
            }
            WindowEvent::FocusOut => {
                let mut core = self.core.borrow_mut();
                core.focused = false;
                if core.active().selecting {
                    let tab = core.active_mut();
                    tab.selecting = false;
                    tab.pending_click_action = None;
                    cx.release();
                }
                core.close_file_menu(cx, false);
                core.close_tab_menu(cx, false);
                cx.needs_redraw();
            }
            WindowEvent::MouseMove(mx, my) => {
                let bounds = cx.bounds();
                let scale = cx.scale_factor().max(1.0);
                let mut core = self.core.borrow_mut();
                if core.active().selecting {
                    let rectangle = cx.modifiers().alt();
                    core.update_selection_drag(bounds, scale, *mx, *my, rectangle);
                    if core.active().pending_click_action.is_none()
                        && core.hovered_link.take().is_some()
                    {
                        cx.emit(WindowEvent::SetCursor(CursorIcon::Text));
                    }
                    cx.needs_redraw();
                    return;
                }
                let core_ref = &mut *core;
                if let Some(menu) = core_ref.tab_menu.as_mut() {
                    let new_hovered = menu.is_rename_at(bounds, scale, &core_ref.ui_font, *mx, *my);
                    if menu.hovered != new_hovered {
                        menu.hovered = new_hovered;
                        cx.emit(WindowEvent::SetCursor(if new_hovered {
                            CursorIcon::Hand
                        } else {
                            CursorIcon::Default
                        }));
                        cx.needs_redraw();
                    }
                    return;
                }
                if let Some(menu) = core_ref.file_menu.as_mut() {
                    let new_hovered = menu.item_at(bounds, scale, &core_ref.ui_font, *mx, *my);
                    if menu.hovered != new_hovered {
                        menu.hovered = new_hovered;
                        cx.emit(WindowEvent::SetCursor(if new_hovered.is_some() {
                            CursorIcon::Hand
                        } else {
                            CursorIcon::Default
                        }));
                        cx.needs_redraw();
                    }
                    return;
                }
                let new_hover = core.resolve_hover(bounds, scale, *mx, *my);
                if core.hovered_link != new_hover {
                    let has_hover = new_hover.is_some();
                    core.hovered_link = new_hover;
                    cx.emit(WindowEvent::SetCursor(if has_hover {
                        CursorIcon::Hand
                    } else {
                        CursorIcon::Default
                    }));
                    cx.needs_redraw();
                }
            }
            WindowEvent::MouseOut => {
                let mut core = self.core.borrow_mut();
                if let Some(menu) = core.tab_menu.as_mut() {
                    if menu.hovered {
                        menu.hovered = false;
                        cx.emit(WindowEvent::SetCursor(CursorIcon::Default));
                        cx.needs_redraw();
                    }
                    return;
                }
                if let Some(menu) = core.file_menu.as_mut() {
                    if menu.hovered.take().is_some() {
                        cx.emit(WindowEvent::SetCursor(CursorIcon::Default));
                        cx.needs_redraw();
                    }
                    return;
                }
                if core.hovered_link.take().is_some() {
                    cx.emit(WindowEvent::SetCursor(CursorIcon::Default));
                    cx.needs_redraw();
                }
            }
            WindowEvent::MouseDown(button) => {
                let bounds = cx.bounds();
                let scale = cx.scale_factor().max(1.0);
                let mx = cx.mouse().cursor_x;
                let my = cx.mouse().cursor_y;

                if *button == MouseButton::Right {
                    let mut core = self.core.borrow_mut();
                    core.close_tab_menu(cx, false);
                    if let Some((row, resolved)) = core.resolve_file_at_cursor(bounds, scale, mx, my)
                    {
                        core.set_active_popup(cx, None);
                        core.hovered_link = None;
                        core.file_menu = Some(file_menu::FileContextMenu::new(
                            resolved.path,
                            resolved.sidebar_kind,
                            (row, resolved.start_col, resolved.end_col),
                            (mx - bounds.x) / scale,
                            (my - bounds.y) / scale,
                        ));
                        core.focused = true;
                        drop(core);
                        cx.focus();
                        cx.emit(WindowEvent::SetCursor(CursorIcon::Default));
                        cx.needs_redraw();
                        return;
                    }
                    if core.file_menu.is_some() {
                        core.close_file_menu(cx, true);
                        return;
                    }
                    if core.copy_selection(cx) {
                        core.active_mut().clear_selection();
                        cx.needs_redraw();
                    }
                    return;
                }

                if *button == MouseButton::Left {
                    let mut core = self.core.borrow_mut();
                    if let Some(menu) = core.tab_menu.as_ref() {
                        if menu.is_rename_at(bounds, scale, &core.ui_font, mx, my) {
                            let tab_idx = menu.tab_idx;
                            core.begin_tab_rename(cx, tab_idx);
                            return;
                        }
                        if menu.contains_point(bounds, scale, &core.ui_font, mx, my) {
                            return;
                        }
                        core.close_tab_menu(cx, true);
                        return;
                    }
                    if let Some(menu) = core.file_menu.as_ref() {
                        if let Some(idx) = menu.item_at(bounds, scale, &core.ui_font, mx, my) {
                            let menu = core.file_menu.take().unwrap();
                            let item = file_menu::FileMenuItem::ALL[idx];
                            cx.emit(WindowEvent::SetCursor(CursorIcon::Default));
                            core.execute_file_menu_item(cx, item, menu.path, menu.sidebar_kind);
                            if let Some(input_entity) = core.input_entity {
                                cx.emit_to(input_entity, input_bar::InputBarEvent::Focus);
                            }
                            cx.needs_redraw();
                            return;
                        }
                        if menu.contains_point(bounds, scale, &core.ui_font, mx, my) {
                            return;
                        }
                        core.close_file_menu(cx, true);
                        return;
                    }

                    if core.active().active_popup.is_some() {
                        core.set_active_popup(cx, None);
                    }
                    let pending_action = core
                        .resolve_hover(bounds, scale, mx, my)
                        .map(|h| (mx, my, h.action));
                    core.active_mut().pending_click_action = pending_action;
                    core.begin_selection_press(bounds, scale, mx, my, 1);
                    core.focused = true;
                    drop(core);
                    cx.focus();
                    cx.capture();
                    cx.needs_redraw();
                    return;
                }
                cx.focus();
                self.core.borrow_mut().focused = true;
                cx.needs_redraw();
            }
            WindowEvent::MouseDoubleClick(button) => {
                if *button == MouseButton::Left {
                    let bounds = cx.bounds();
                    let scale = cx.scale_factor().max(1.0);
                    let mx = cx.mouse().cursor_x;
                    let my = cx.mouse().cursor_y;
                    let mut core = self.core.borrow_mut();
                    if core.file_menu.is_some() || core.tab_menu.is_some() {
                        return;
                    }
                    core.hovered_link = None;
                    core.active_mut().pending_click_action = None;
                    core.begin_selection_press(bounds, scale, mx, my, 2);
                    core.focused = true;
                    drop(core);
                    cx.focus();
                    cx.capture();
                    cx.needs_redraw();
                }
            }
            WindowEvent::MouseTripleClick(button) => {
                if *button == MouseButton::Left {
                    let bounds = cx.bounds();
                    let scale = cx.scale_factor().max(1.0);
                    let mx = cx.mouse().cursor_x;
                    let my = cx.mouse().cursor_y;
                    let mut core = self.core.borrow_mut();
                    if core.file_menu.is_some() || core.tab_menu.is_some() {
                        return;
                    }
                    core.hovered_link = None;
                    core.active_mut().pending_click_action = None;
                    core.begin_selection_press(bounds, scale, mx, my, 3);
                    core.focused = true;
                    drop(core);
                    cx.focus();
                    cx.capture();
                    cx.needs_redraw();
                }
            }
            WindowEvent::MouseUp(button) => {
                if *button == MouseButton::Left {
                    let bounds = cx.bounds();
                    let scale = cx.scale_factor().max(1.0);
                    let mx = cx.mouse().cursor_x;
                    let my = cx.mouse().cursor_y;
                    let mut core = self.core.borrow_mut();
                    if core.active().selecting {
                        let action = core.finish_selection_release(bounds, scale, mx, my);
                        if let Some(action) = action {
                            core.hovered_link = None;
                            cx.emit(WindowEvent::SetCursor(CursorIcon::Default));
                            match action {
                                click_action::ClickAction::RunCommand(cmd) => {
                                    core.submit_command(cx, &cmd);
                                }
                                click_action::ClickAction::OpenSidebar { path, kind } => {
                                    if let Some(sidebar_entity) = core.sidebar_entity {
                                        cx.emit_to(
                                            sidebar_entity,
                                            sidebar::SidebarEvent::OpenFile { path, kind },
                                        );
                                    }
                                    cx.needs_redraw();
                                }
                            }
                        }
                        drop(core);
                        cx.release();
                        cx.needs_redraw();
                    }
                }
            }
            WindowEvent::GeometryChanged(_) => {
                let bounds = cx.bounds();
                let scale = cx.scale_factor().max(1.0);
                let mut core = self.core.borrow_mut();
                let size_px = core.base_font_size * scale;
                let (_, _, _, _, cell_w, cell_h, _) = core.fonts.fonts_for_size(size_px);
                if core.resize_to_bounds(bounds.w, bounds.h, cell_w, cell_h) {
                    cx.needs_redraw();
                }
            }
            WindowEvent::MouseScroll(_dx, dy) => {
                if *dy != 0.0 {
                    let mut lines = -(dy * 3.0).round() as isize;
                    if lines == 0 {
                        lines = if *dy > 0.0 { -1 } else { 1 };
                    }
                    let mut core = self.core.borrow_mut();
                    core.close_file_menu(cx, false);
                    core.close_tab_menu(cx, false);
                    if core.hovered_link.take().is_some() {
                        cx.emit(WindowEvent::SetCursor(CursorIcon::Default));
                    }
                    core.active_mut()
                        .terminal
                        .scroll_viewport(ScrollViewport::Delta(lines));
                    cx.needs_redraw();
                }
            }
            WindowEvent::KeyDown(code, _key) => {
                {
                    let mut core = self.core.borrow_mut();
                    if core.tab_menu.is_some() {
                        match code {
                            Code::Escape => core.close_tab_menu(cx, true),
                            Code::ArrowDown | Code::ArrowUp => {
                                if let Some(menu) = core.tab_menu.as_mut() {
                                    menu.hovered = true;
                                }
                                cx.needs_redraw();
                            }
                            Code::Enter | Code::NumpadEnter => {
                                if let Some(tab_idx) = core.tab_menu.as_ref().map(|m| m.tab_idx) {
                                    core.begin_tab_rename(cx, tab_idx);
                                }
                            }
                            _ => core.close_tab_menu(cx, true),
                        }
                        return;
                    }
                    if core.file_menu.is_some() {
                        match code {
                            Code::Escape => core.close_file_menu(cx, true),
                            Code::ArrowDown => {
                                if let Some(menu) = core.file_menu.as_mut() {
                                    menu.move_down();
                                }
                                cx.needs_redraw();
                            }
                            Code::ArrowUp => {
                                if let Some(menu) = core.file_menu.as_mut() {
                                    menu.move_up();
                                }
                                cx.needs_redraw();
                            }
                            Code::Enter | Code::NumpadEnter => {
                                let selected = core.file_menu.as_ref().and_then(|m| m.hovered);
                                if let Some(idx) = selected {
                                    let menu = core.file_menu.take().unwrap();
                                    let item = file_menu::FileMenuItem::ALL[idx];
                                    cx.emit(WindowEvent::SetCursor(CursorIcon::Default));
                                    core.execute_file_menu_item(
                                        cx,
                                        item,
                                        menu.path,
                                        menu.sidebar_kind,
                                    );
                                    if let Some(input_entity) = core.input_entity {
                                        cx.emit_to(input_entity, input_bar::InputBarEvent::Focus);
                                    }
                                    cx.needs_redraw();
                                }
                            }
                            _ => core.close_file_menu(cx, true),
                        }
                        return;
                    }
                }
                let mods = *cx.modifiers();
                if mods.ctrl() && !mods.alt() && !mods.logo() {
                    match code {
                        Code::Equal | Code::NumpadAdd => {
                            let mut core = self.core.borrow_mut();
                            let next = core.base_font_size + config::FONT_SIZE_STEP;
                            core.set_font_size(cx, next);
                            return;
                        }
                        Code::Minus | Code::NumpadSubtract => {
                            let mut core = self.core.borrow_mut();
                            let next = core.base_font_size - config::FONT_SIZE_STEP;
                            core.set_font_size(cx, next);
                            return;
                        }
                        Code::Digit0 | Code::Numpad0 => {
                            self.core
                                .borrow_mut()
                                .set_font_size(cx, config::DEFAULT_FONT_SIZE);
                            return;
                        }
                        _ => {}
                    }
                    if *code == Code::KeyF {
                        let mut core = self.core.borrow_mut();
                        let should_open = !core.search.is_open();
                        core.set_search_open(cx, should_open);
                        return;
                    }
                    if *code == Code::KeyT {
                        self.core.borrow_mut().open_new_tab(cx);
                        return;
                    }
                    if mods.shift() && *code == Code::KeyW {
                        let mut core = self.core.borrow_mut();
                        let idx = core.active_tab;
                        if core.close_tab(cx, idx) {
                            cx.emit(WindowEvent::WindowClose);
                        }
                        return;
                    }
                }

                let is_copy_shift = (mods.ctrl() && mods.shift() && *code == Code::KeyC)
                    || (cfg!(target_os = "macos") && mods.logo() && *code == Code::KeyC);
                if is_copy_shift {
                    self.core.borrow().copy_selection(cx);
                    return;
                }

                if mods.ctrl() && !mods.shift() && !mods.alt() && !mods.logo() && *code == Code::KeyC
                {
                    let mut core = self.core.borrow_mut();
                    if core.copy_selection(cx) {
                        core.active_mut().clear_selection();
                        cx.needs_redraw();
                        return;
                    }
                }

                let is_select_all = (mods.ctrl() && mods.shift() && *code == Code::KeyA)
                    || (cfg!(target_os = "macos") && mods.logo() && *code == Code::KeyA);
                if is_select_all {
                    let core = self.core.borrow();
                    let tab = core.active();
                    if let Ok(Some(sel)) = tab.terminal.select_all() {
                        let _ = tab.terminal.set_selection(Some(&sel));
                        cx.needs_redraw();
                    }
                    return;
                }

                if !mods.ctrl() && !mods.alt() && !mods.logo() && *code == Code::Escape {
                    let mut core = self.core.borrow_mut();
                    if core.active().has_selection() {
                        core.active_mut().clear_selection();
                        cx.needs_redraw();
                        return;
                    }
                }

                let is_paste = (mods.ctrl() && !mods.alt() && !mods.logo() && *code == Code::KeyV)
                    || (cfg!(target_os = "macos") && mods.logo() && *code == Code::KeyV);
                if is_paste {
                    if let Ok(text) = cx.get_clipboard() {
                        let mut core = self.core.borrow_mut();
                        let tab = core.active_mut();
                        let encoded = input::encode_paste(&text, &mut tab.terminal);
                        tab.write_pty(&encoded);
                        cx.needs_redraw();
                    }
                    return;
                }

                let mut core = self.core.borrow_mut();
                let active_idx = core.active_tab;
                let core_ref = &mut *core;
                let encoded = input::encode_key_down(
                    *code,
                    mods,
                    &mut core_ref.tabs[active_idx].terminal,
                    &mut core_ref.key_encoder,
                    &mut core_ref.key_event,
                );
                core_ref.tabs[active_idx].write_pty(&encoded);
            }
            WindowEvent::CharInput(ch) => {
                let mods = *cx.modifiers();
                let mut core = self.core.borrow_mut();
                let tab = core.active_mut();
                let encoded = input::encode_char_input(*ch, mods, &mut tab.terminal);
                tab.write_pty(&encoded);
            }
            WindowEvent::ImeCommit(text) => {
                if !text.is_empty() {
                    let mut core = self.core.borrow_mut();
                    let tab = core.active_mut();
                    tab.terminal.scroll_viewport(ScrollViewport::Bottom);
                    tab.write_pty(text.as_bytes());
                }
            }
            _ => {}
        });
    }

    fn draw(&self, cx: &mut DrawContext, canvas: &Canvas) {
        self.core
            .borrow_mut()
            .draw_into(canvas, cx.bounds(), cx.scale_factor().max(1.0));
    }
}

impl TerminalCore {
    fn draw_into(&mut self, canvas: &Canvas, bounds: BoundingBox, scale: f32) {
        if bounds.w <= 0.0 || bounds.h <= 0.0 {
            return;
        }

        let size_px = self.base_font_size * scale;
        let (regular, bold, italic, bold_italic, cell_w, cell_h, baseline) =
            self.fonts.fonts_for_size(size_px);

        self.resize_to_bounds(bounds.w, bounds.h, cell_w, cell_h);

        let active_idx = self.active_tab;
        let core_ref = self;
        let active_tab = &mut core_ref.tabs[active_idx];
        let is_primary =
            active_tab.terminal.active_screen().unwrap_or(Screen::Primary) == Screen::Primary;
        let (resolved_blocks, viewport_top_y, last_output_screen_y, cursor_x) = if is_primary {
            let resolved = active_tab.blocks.resolve();
            let viewport_top = active_tab
                .terminal
                .scrollbar()
                .map(|s| s.offset)
                .unwrap_or(0);
            let scrollback_rows = active_tab.terminal.scrollback_rows().unwrap_or(0) as u64;
            let cursor_y = u64::from(active_tab.terminal.cursor_y().unwrap_or(0));
            let cursor_x = active_tab.terminal.cursor_x().unwrap_or(0);
            (resolved, viewport_top, scrollback_rows + cursor_y, cursor_x)
        } else {
            (Vec::new(), 0, 0, 0)
        };

        let Ok(snapshot) = core_ref.render_state.update(&active_tab.terminal) else {
            core_ref.release_wake_and_rewake_tab(active_idx);
            return;
        };
        let Ok(colors) = snapshot.colors() else {
            drop(snapshot);
            core_ref.release_wake_and_rewake_tab(active_idx);
            return;
        };

        canvas.save();
        let clip_rect = vg::Rect::from_xywh(bounds.x, bounds.y, bounds.w, bounds.h);
        canvas.clip_rect(clip_rect, None, Some(false));

        let mut paint = vg::Paint::default();
        paint.set_anti_alias(true);
        paint.set_color(to_vg_color(colors.background, 255));
        canvas.draw_rect(clip_rect, &paint);

        if let Ok(mut row_iter) = core_ref.row_iter.update(&snapshot) {
            let mut row_idx = 0usize;
            while let Some(row) = row_iter.next() {
                let y = bounds.y + row_idx as f32 * cell_h;
                let block_info = if is_primary {
                    row_block_info(
                        &resolved_blocks,
                        viewport_top_y + row_idx as u64,
                        last_output_screen_y,
                        cursor_x,
                    )
                } else {
                    RowBlockInfo {
                        block_id: None,
                        prev_block_id: None,
                        header_command: None,
                        failed: false,
                    }
                };
                let row_bg = block_bg(block_info.block_id, colors.background);

                if let Some(cmd_label) = block_info.header_command {
                    let top_bg = block_bg(block_info.prev_block_id, colors.background);
                    let half_h = cell_h * 0.5;
                    if top_bg != colors.background {
                        paint.set_style(vg::PaintStyle::Fill);
                        paint.set_color(to_vg_color(top_bg, 255));
                        canvas.draw_rect(
                            vg::Rect::from_xywh(bounds.x, y, bounds.w, half_h),
                            &paint,
                        );
                    }
                    if row_bg != colors.background {
                        paint.set_style(vg::PaintStyle::Fill);
                        paint.set_color(to_vg_color(row_bg, 255));
                        canvas.draw_rect(
                            vg::Rect::from_xywh(bounds.x, y + half_h, bounds.w, cell_h - half_h),
                            &paint,
                        );
                    }

                    let side_pad = (cell_w * 2.0).max(8.0 * scale);
                    let text_pad = (cell_w * 1.0).max(6.0 * scale);
                    let max_text_w = (bounds.w - 2.0 * (side_pad + text_pad)).max(cell_w * 4.0);
                    let max_chars = ((max_text_w / cell_w).floor() as usize).max(1);
                    let label = truncate_command_label(cmd_label, max_chars);
                    let label_w = bold.measure_str(&label, None).0;
                    let label_x = bounds.x + ((bounds.w - label_w) * 0.5).max(side_pad);
                    let mid_y = y + half_h;

                    paint.set_style(vg::PaintStyle::Stroke);
                    paint.set_stroke_width((1.0 * scale).max(1.0));
                    paint.set_color(BLOCK_SEPARATOR_COLOR);
                    let left_line_end = (label_x - text_pad).max(bounds.x);
                    if left_line_end > bounds.x {
                        canvas.draw_line((bounds.x, mid_y), (left_line_end, mid_y), &paint);
                    }
                    let right_line_start = (label_x + label_w + text_pad).min(bounds.x + bounds.w);
                    if right_line_start < bounds.x + bounds.w {
                        canvas.draw_line(
                            (right_line_start, mid_y),
                            (bounds.x + bounds.w, mid_y),
                            &paint,
                        );
                    }

                    paint.set_style(vg::PaintStyle::Fill);
                    paint.set_color(if block_info.failed {
                        to_vg_color(ERROR_TEXT_FG, 255)
                    } else {
                        vg::Color::from_rgb(0x89, 0xB4, 0xFA)
                    });
                    canvas.draw_str(&label, (label_x, y + baseline), &bold, &paint);

                    let _ = row.set_dirty(false);
                    row_idx += 1;
                    continue;
                }

                if row_bg != colors.background {
                    paint.set_style(vg::PaintStyle::Fill);
                    paint.set_color(to_vg_color(row_bg, 255));
                    canvas.draw_rect(vg::Rect::from_xywh(bounds.x, y, bounds.w, cell_h), &paint);
                }

                let row_sel = row.selection().ok().flatten();
                if let Some(sel) = row_sel {
                    let sx = bounds.x + f32::from(sel.start_x) * cell_w;
                    let sw = f32::from(sel.end_x.saturating_sub(sel.start_x) + 1) * cell_w;
                    paint.set_style(vg::PaintStyle::Fill);
                    paint.set_color(to_vg_color(SELECTION_BG, 255));
                    canvas.draw_rect(vg::Rect::from_xywh(sx, y, sw, cell_h), &paint);
                }

                core_ref.run_buf.clear();
                let mut run_start_x: Option<f32> = None;
                let mut run_fg = vg::Color::TRANSPARENT;
                let mut run_bold = false;
                let mut run_italic = false;

                if let Ok(mut cell_iter) = core_ref.cell_iter.update(&row) {
                    let mut col_idx = 0usize;
                    while let Some(cell) = cell_iter.next() {
                        let wide = cell
                            .raw_cell()
                            .and_then(|raw| raw.wide())
                            .unwrap_or(CellWide::Narrow);

                        if wide == CellWide::SpacerTail {
                            flush_text_run(
                                canvas,
                                &mut paint,
                                &mut core_ref.run_buf,
                                &mut run_start_x,
                                y + baseline,
                                run_fg,
                                run_bold,
                                run_italic,
                                &regular,
                                &bold,
                                &italic,
                                &bold_italic,
                            );
                            col_idx += 1;
                            continue;
                        }

                        let width_cells = if wide == CellWide::Wide { 2.0 } else { 1.0 };
                        let x = bounds.x + col_idx as f32 * cell_w;

                        let has_styling = cell.has_styling().unwrap_or(true);
                        let style = if has_styling {
                            cell.style().unwrap_or_default()
                        } else {
                            Style::default()
                        };
                        let mut fg = if block_info.failed {
                            ERROR_TEXT_FG
                        } else {
                            cell.fg_color().ok().flatten().unwrap_or(colors.foreground)
                        };
                        let mut bg = cell.bg_color().ok().flatten().unwrap_or(row_bg);

                        if style.inverse {
                            std::mem::swap(&mut fg, &mut bg);
                        }

                        let cell_selected = row_sel.is_some_and(|s| {
                            col_idx >= usize::from(s.start_x) && col_idx <= usize::from(s.end_x)
                        });
                        if !cell_selected && bg != row_bg {
                            paint.set_style(vg::PaintStyle::Fill);
                            paint.set_color(to_vg_color(bg, 255));
                            canvas.draw_rect(
                                vg::Rect::from_xywh(x, y, cell_w * width_cells, cell_h),
                                &paint,
                            );
                        }

                        let fg_rgb = if style.faint {
                            RgbColor {
                                r: fg.r / 2,
                                g: fg.g / 2,
                                b: fg.b / 2,
                            }
                        } else {
                            fg
                        };
                        let fg_color = to_vg_color(fg_rgb, 255);

                        if !style.invisible {
                            core_ref.grapheme_buf.clear();
                            if cell.graphemes_utf8(&mut core_ref.grapheme_buf).is_ok()
                                && !core_ref.grapheme_buf.is_empty()
                            {
                                let is_ascii_single = wide == CellWide::Narrow
                                    && core_ref.grapheme_buf.len() == 1
                                    && core_ref.grapheme_buf.as_bytes()[0].is_ascii();
                                if is_ascii_single {
                                    if run_start_x.is_some()
                                        && (run_fg != fg_color
                                            || run_bold != style.bold
                                            || run_italic != style.italic)
                                    {
                                        flush_text_run(
                                            canvas,
                                            &mut paint,
                                            &mut core_ref.run_buf,
                                            &mut run_start_x,
                                            y + baseline,
                                            run_fg,
                                            run_bold,
                                            run_italic,
                                            &regular,
                                            &bold,
                                            &italic,
                                            &bold_italic,
                                        );
                                    }
                                    if run_start_x.is_none() {
                                        run_start_x = Some(x);
                                        run_fg = fg_color;
                                        run_bold = style.bold;
                                        run_italic = style.italic;
                                    }
                                    core_ref.run_buf.push_str(&core_ref.grapheme_buf);
                                } else {
                                    flush_text_run(
                                        canvas,
                                        &mut paint,
                                        &mut core_ref.run_buf,
                                        &mut run_start_x,
                                        y + baseline,
                                        run_fg,
                                        run_bold,
                                        run_italic,
                                        &regular,
                                        &bold,
                                        &italic,
                                        &bold_italic,
                                    );
                                    let font = match (style.bold, style.italic) {
                                        (true, true) => &bold_italic,
                                        (true, false) => &bold,
                                        (false, true) => &italic,
                                        (false, false) => &regular,
                                    };
                                    paint.set_style(vg::PaintStyle::Fill);
                                    paint.set_color(fg_color);
                                    canvas.draw_str(
                                        &core_ref.grapheme_buf,
                                        (x, y + baseline),
                                        font,
                                        &paint,
                                    );
                                }
                            } else {
                                flush_text_run(
                                    canvas,
                                    &mut paint,
                                    &mut core_ref.run_buf,
                                    &mut run_start_x,
                                    y + baseline,
                                    run_fg,
                                    run_bold,
                                    run_italic,
                                    &regular,
                                    &bold,
                                    &italic,
                                    &bold_italic,
                                );
                            }
                        } else {
                            flush_text_run(
                                canvas,
                                &mut paint,
                                &mut core_ref.run_buf,
                                &mut run_start_x,
                                y + baseline,
                                run_fg,
                                run_bold,
                                run_italic,
                                &regular,
                                &bold,
                                &italic,
                                &bold_italic,
                            );
                        }

                        if style.underline != Underline::None {
                            let uy = y + cell_h - 1.5;
                            paint.set_style(vg::PaintStyle::Stroke);
                            paint.set_stroke_width(1.0);
                            paint.set_color(fg_color);
                            canvas.draw_line((x, uy), (x + cell_w * width_cells, uy), &paint);
                        }
                        if style.strikethrough {
                            let sy = y + cell_h * 0.5;
                            paint.set_style(vg::PaintStyle::Stroke);
                            paint.set_stroke_width(1.0);
                            paint.set_color(fg_color);
                            canvas.draw_line((x, sy), (x + cell_w * width_cells, sy), &paint);
                        }

                        col_idx += 1;
                    }
                }

                flush_text_run(
                    canvas,
                    &mut paint,
                    &mut core_ref.run_buf,
                    &mut run_start_x,
                    y + baseline,
                    run_fg,
                    run_bold,
                    run_italic,
                    &regular,
                    &bold,
                    &italic,
                    &bold_italic,
                );

                let _ = row.set_dirty(false);
                row_idx += 1;
            }
        }

        if core_ref.focused
            && snapshot.cursor_visible().unwrap_or(false)
            && let Ok(Some(cur)) = snapshot.cursor_viewport()
        {
            let cursor_rgb = snapshot
                .cursor_color()
                .ok()
                .flatten()
                .or(colors.cursor)
                .unwrap_or(RgbColor {
                    r: 0xF5,
                    g: 0xE0,
                    b: 0xDC,
                });
            let cx = bounds.x + f32::from(cur.x) * cell_w;
            let cy = bounds.y + f32::from(cur.y) * cell_h;
            let cursor_rect = vg::Rect::from_xywh(cx, cy, cell_w, cell_h);

            match snapshot
                .cursor_visual_style()
                .unwrap_or(CursorVisualStyle::Block)
            {
                CursorVisualStyle::Block => {
                    paint.set_style(vg::PaintStyle::Fill);
                    paint.set_color(to_vg_color(cursor_rgb, 140));
                    canvas.draw_rect(cursor_rect, &paint);
                }
                CursorVisualStyle::BlockHollow => {
                    paint.set_style(vg::PaintStyle::Stroke);
                    paint.set_stroke_width(1.5);
                    paint.set_color(to_vg_color(cursor_rgb, 255));
                    canvas.draw_rect(cursor_rect, &paint);
                }
                CursorVisualStyle::Underline => {
                    let uy = cy + cell_h - 1.5;
                    paint.set_style(vg::PaintStyle::Stroke);
                    paint.set_stroke_width(2.0);
                    paint.set_color(to_vg_color(cursor_rgb, 255));
                    canvas.draw_line((cx, uy), (cx + cell_w, uy), &paint);
                }
                CursorVisualStyle::Bar => {
                    let bx = cx + 1.0;
                    paint.set_style(vg::PaintStyle::Stroke);
                    paint.set_stroke_width(2.0);
                    paint.set_color(to_vg_color(cursor_rgb, 255));
                    canvas.draw_line((bx, cy), (bx, cy + cell_h), &paint);
                }
                _ => {
                    paint.set_style(vg::PaintStyle::Fill);
                    paint.set_color(to_vg_color(cursor_rgb, 140));
                    canvas.draw_rect(cursor_rect, &paint);
                }
            }
        }

        if core_ref.tabs[active_idx].active_popup.is_none()
            && let Some((row, start_col, end_col)) = core_ref
                .file_menu
                .as_ref()
                .map(|m| m.target_span)
                .or_else(|| {
                    core_ref
                        .hovered_link
                        .as_ref()
                        .map(|h| (h.row, h.start_col, h.end_col))
                })
        {
            let hx = bounds.x + f32::from(start_col) * cell_w;
            let hy = bounds.y + f32::from(row) * cell_h;
            let hw = f32::from(end_col.saturating_sub(start_col)) * cell_w;
            if hw > 0.0 {
                paint.set_style(vg::PaintStyle::Fill);
                paint.set_color(vg::Color::from_argb(28, 0x89, 0xB4, 0xFA));
                canvas.draw_rect(vg::Rect::from_xywh(hx, hy, hw, cell_h), &paint);

                let uy = hy + cell_h - 1.5;
                paint.set_style(vg::PaintStyle::Stroke);
                paint.set_stroke_width((1.5 * scale).max(1.0));
                paint.set_color(vg::Color::from_rgb(0x89, 0xB4, 0xFA));
                canvas.draw_line((hx, uy), (hx + hw, uy), &paint);
            }
        }

        let popup_buf = match core_ref.tabs[active_idx].active_popup.as_mut() {
            Some(ActivePopup::Completion(popup)) => {
                popup.render_buffer(core_ref.cols, core_ref.rows)
            }
            Some(ActivePopup::History(popup)) => popup.render_buffer(core_ref.cols, core_ref.rows),
            None => None,
        };
        if let Some(buf) = popup_buf {
            let origin_col = 1u16.min(core_ref.cols.saturating_sub(buf.area.width));
            let origin_row = core_ref.rows.saturating_sub(buf.area.height);
            let origin_x = bounds.x + f32::from(origin_col) * cell_w;
            let origin_y = bounds.y + f32::from(origin_row) * cell_h;
            draw_ratatui_buffer(
                canvas,
                &mut paint,
                &buf,
                origin_x,
                origin_y,
                cell_w,
                cell_h,
                baseline,
                &regular,
                &bold,
                &italic,
                &bold_italic,
            );
        }

        if core_ref.search.is_open() {
            let active_match_idx = core_ref.search.current_index();
            let viewport_end_y = viewport_top_y + u64::from(core_ref.rows);
            for (idx, m) in core_ref.search.matches().iter().enumerate() {
                if m.screen_y >= viewport_top_y && m.screen_y < viewport_end_y {
                    let row_in_vp = (m.screen_y - viewport_top_y) as f32;
                    let mx = bounds.x + f32::from(m.start_col) * cell_w;
                    let my = bounds.y + row_in_vp * cell_h;
                    let mw = f32::from(m.end_col.saturating_sub(m.start_col)) * cell_w;
                    if mw > 0.0 {
                        let rect = vg::Rect::from_xywh(mx, my, mw, cell_h);
                        paint.set_style(vg::PaintStyle::Fill);
                        if idx == active_match_idx {
                            paint.set_color(vg::Color::from_argb(130, 0xFA, 0xB3, 0x87));
                            canvas.draw_rect(rect, &paint);
                            paint.set_style(vg::PaintStyle::Stroke);
                            paint.set_stroke_width((1.5 * scale).max(1.0));
                            paint.set_color(vg::Color::from_rgb(0xFA, 0xB3, 0x87));
                            canvas.draw_rect(rect, &paint);
                        } else {
                            paint.set_color(vg::Color::from_argb(70, 0xF9, 0xE2, 0xAF));
                            canvas.draw_rect(rect, &paint);
                        }
                    }
                }
            }
            core_ref.search.draw_box(canvas, bounds, scale, &core_ref.fonts);
        }

        if let Some(menu) = &core_ref.file_menu {
            menu.draw(canvas, bounds, scale, &core_ref.ui_font);
        }

        if let Some(menu) = &core_ref.tab_menu {
            menu.draw(canvas, bounds, scale, &core_ref.ui_font);
        }

        let _ = snapshot.set_dirty(Dirty::Clean);
        drop(snapshot);
        canvas.restore();
        core_ref.release_wake_and_rewake_tab(active_idx);
    }
}

fn extract_viewport_row_chars(terminal: &Terminal<'_, '_>, row: u16) -> Option<Vec<char>> {
    let cols = terminal.cols().ok()?;
    let rows = terminal.rows().ok()?;
    if row >= rows {
        return None;
    }

    let mut cells = Vec::with_capacity(usize::from(cols));
    let mut buf = ['\0'; 16];
    for x in 0..cols {
        let Ok(grid_ref) = terminal.grid_ref(Point::Viewport(PointCoordinate {
            x,
            y: u32::from(row),
        })) else {
            cells.push(' ');
            continue;
        };
        if let Ok(cell) = grid_ref.cell()
            && cell.wide().ok() == Some(CellWide::SpacerTail)
        {
            cells.push(' ');
            continue;
        }
        match grid_ref.graphemes(&mut buf) {
            Ok(n) if n > 0 => cells.push(buf[0]),
            _ => cells.push(' '),
        }
    }
    Some(cells)
}

fn extract_active_line(terminal: &Terminal<'_, '_>) -> Option<(String, usize)> {
    let cols = terminal.cols().ok()?;
    let rows = terminal.rows().ok()?;
    let cursor_y = u32::from(terminal.cursor_y().ok()?);
    let cursor_x = terminal.cursor_x().ok()?;

    let mut start_row = cursor_y;
    while start_row > 0 {
        let is_cont = terminal
            .grid_ref(Point::Active(PointCoordinate { x: 0, y: start_row }))
            .ok()
            .and_then(|gr| gr.row().ok())
            .and_then(|r| r.is_wrap_continuation().ok())
            .unwrap_or(false);
        if !is_cont {
            break;
        }
        start_row -= 1;
    }

    let max_row = u32::from(rows).saturating_sub(1);
    let mut end_row = cursor_y;
    while end_row < max_row {
        let is_wrapped = terminal
            .grid_ref(Point::Active(PointCoordinate { x: 0, y: end_row }))
            .ok()
            .and_then(|gr| gr.row().ok())
            .and_then(|r| r.is_wrapped().ok())
            .unwrap_or(false);
        if !is_wrapped {
            break;
        }
        end_row += 1;
    }

    let mut chars = Vec::new();
    let mut last_non_space = 0usize;
    let mut cursor_char_idx = None;
    let mut buf = ['\0'; 16];

    for y in start_row..=end_row {
        for x in 0..cols {
            let Ok(grid_ref) = terminal.grid_ref(Point::Active(PointCoordinate { x, y })) else {
                continue;
            };
            let Ok(cell) = grid_ref.cell() else {
                continue;
            };
            if cell.wide().ok() == Some(CellWide::SpacerTail) {
                continue;
            }
            if y == cursor_y && x == cursor_x {
                cursor_char_idx = Some(chars.len());
            }

            match grid_ref.graphemes(&mut buf) {
                Ok(0) => chars.push(' '),
                Ok(n) => {
                    for &ch in &buf[..n] {
                        chars.push(ch);
                    }
                    if buf[..n].iter().any(|&c| c != ' ') {
                        last_non_space = chars.len();
                    }
                }
                Err(libghostty_vt::Error::OutOfSpace { required }) => {
                    let mut big = vec!['\0'; required];
                    if let Ok(n) = grid_ref.graphemes(&mut big)
                        && n > 0
                    {
                        for &ch in &big[..n] {
                            chars.push(ch);
                        }
                        if big[..n].iter().any(|&c| c != ' ') {
                            last_non_space = chars.len();
                        }
                    } else {
                        chars.push(' ');
                    }
                }
                Err(_) => chars.push(' '),
            }
        }
    }

    let cursor_chars = cursor_char_idx.unwrap_or(chars.len());
    let keep_len = last_non_space.max(cursor_chars).min(chars.len());
    let text: String = chars[..keep_len].iter().collect();
    Some((text, cursor_chars.min(keep_len)))
}

#[allow(clippy::too_many_arguments)]
fn flush_text_run(
    canvas: &Canvas,
    paint: &mut vg::Paint,
    run_buf: &mut String,
    run_start_x: &mut Option<f32>,
    run_y: f32,
    run_fg: vg::Color,
    run_bold: bool,
    run_italic: bool,
    regular: &vg::Font,
    bold: &vg::Font,
    italic: &vg::Font,
    bold_italic: &vg::Font,
) {
    if let Some(sx) = run_start_x.take()
        && !run_buf.is_empty()
    {
        let font = match (run_bold, run_italic) {
            (true, true) => bold_italic,
            (true, false) => bold,
            (false, true) => italic,
            (false, false) => regular,
        };
        paint.set_style(vg::PaintStyle::Fill);
        paint.set_color(run_fg);
        canvas.draw_str(run_buf.as_str(), (sx, run_y), font, paint);
        run_buf.clear();
    }
}

fn to_vg_color(rgb: RgbColor, alpha: u8) -> vg::Color {
    vg::Color::from_argb(alpha, rgb.r, rgb.g, rgb.b)
}

#[allow(clippy::too_many_arguments)]
fn draw_ratatui_buffer(
    canvas: &Canvas,
    paint: &mut vg::Paint,
    buf: &ratatui::buffer::Buffer,
    origin_x: f32,
    origin_y: f32,
    cell_w: f32,
    cell_h: f32,
    baseline: f32,
    regular: &vg::Font,
    bold: &vg::Font,
    italic: &vg::Font,
    bold_italic: &vg::Font,
) {
    let default_fg = vg::Color::from_rgb(0xCD, 0xD6, 0xF4);
    let default_bg = vg::Color::from_rgb(0x18, 0x18, 0x25);

    for row in 0..buf.area.height {
        let y = origin_y + f32::from(row) * cell_h;
        for col in 0..buf.area.width {
            let x = origin_x + f32::from(col) * cell_w;
            let cell = &buf[(col, row)];

            let mut fg = ratatui_color_to_vg(cell.fg).unwrap_or(default_fg);
            let mut bg = ratatui_color_to_vg(cell.bg).unwrap_or(default_bg);
            if cell.modifier.contains(ratatui::style::Modifier::REVERSED) {
                std::mem::swap(&mut fg, &mut bg);
            }

            paint.set_style(vg::PaintStyle::Fill);
            paint.set_color(bg);
            canvas.draw_rect(vg::Rect::from_xywh(x, y, cell_w + 0.5, cell_h + 0.5), paint);

            let sym = cell.symbol();
            if !sym.is_empty() && sym != " " {
                let is_bold = cell.modifier.contains(ratatui::style::Modifier::BOLD);
                let is_italic = cell.modifier.contains(ratatui::style::Modifier::ITALIC);
                let font = match (is_bold, is_italic) {
                    (true, true) => bold_italic,
                    (true, false) => bold,
                    (false, true) => italic,
                    (false, false) => regular,
                };
                paint.set_color(fg);
                canvas.draw_str(sym, (x, y + baseline), font, paint);
            }
        }
    }
}

fn ratatui_color_to_vg(color: ratatui::style::Color) -> Option<vg::Color> {
    use ratatui::style::Color as RColor;
    match color {
        RColor::Reset => None,
        RColor::Rgb(r, g, b) => Some(vg::Color::from_rgb(r, g, b)),
        RColor::Black => Some(vg::Color::from_rgb(0x45, 0x47, 0x5A)),
        RColor::Red => Some(vg::Color::from_rgb(0xF3, 0x8B, 0xA8)),
        RColor::Green => Some(vg::Color::from_rgb(0xA6, 0xE3, 0xA1)),
        RColor::Yellow => Some(vg::Color::from_rgb(0xF9, 0xE2, 0xAF)),
        RColor::Blue => Some(vg::Color::from_rgb(0x89, 0xB4, 0xFA)),
        RColor::Magenta => Some(vg::Color::from_rgb(0xF5, 0xC2, 0xE7)),
        RColor::Cyan => Some(vg::Color::from_rgb(0x94, 0xE2, 0xD5)),
        RColor::Gray | RColor::White => Some(vg::Color::from_rgb(0xCD, 0xD6, 0xF4)),
        RColor::DarkGray => Some(vg::Color::from_rgb(0x6C, 0x70, 0x86)),
        RColor::LightRed => Some(vg::Color::from_rgb(0xF3, 0x8B, 0xA8)),
        RColor::LightGreen => Some(vg::Color::from_rgb(0xA6, 0xE3, 0xA1)),
        RColor::LightYellow => Some(vg::Color::from_rgb(0xF9, 0xE2, 0xAF)),
        RColor::LightBlue => Some(vg::Color::from_rgb(0x89, 0xB4, 0xFA)),
        RColor::LightMagenta => Some(vg::Color::from_rgb(0xF5, 0xC2, 0xE7)),
        RColor::LightCyan => Some(vg::Color::from_rgb(0x94, 0xE2, 0xD5)),
        RColor::Indexed(_) => None,
    }
}

fn apply_dark_theme(terminal: &mut Terminal<'_, '_>) -> anyhow::Result<()> {
    terminal
        .set_default_fg_color(Some(RgbColor {
            r: 0xCD,
            g: 0xD6,
            b: 0xF4,
        }))?
        .set_default_bg_color(Some(RgbColor {
            r: 0x1E,
            g: 0x1E,
            b: 0x2E,
        }))?
        .set_default_cursor_color(Some(RgbColor {
            r: 0xF5,
            g: 0xE0,
            b: 0xDC,
        }))?;

    let mut palette = terminal.default_color_palette()?;
    let colors = [
        (PaletteIndex::BLACK, (0x45, 0x47, 0x5A)),
        (PaletteIndex::RED, (0xF3, 0x8B, 0xA8)),
        (PaletteIndex::GREEN, (0xA6, 0xE3, 0xA1)),
        (PaletteIndex::YELLOW, (0xF9, 0xE2, 0xAF)),
        (PaletteIndex::BLUE, (0x89, 0xB4, 0xFA)),
        (PaletteIndex::MAGENTA, (0xF5, 0xC2, 0xE7)),
        (PaletteIndex::CYAN, (0x94, 0xE2, 0xD5)),
        (PaletteIndex::WHITE, (0xBA, 0xC2, 0xDE)),
        (PaletteIndex::BRIGHT_BLACK, (0x58, 0x5B, 0x70)),
        (PaletteIndex::BRIGHT_RED, (0xF3, 0x8B, 0xA8)),
        (PaletteIndex::BRIGHT_GREEN, (0xA6, 0xE3, 0xA1)),
        (PaletteIndex::BRIGHT_YELLOW, (0xF9, 0xE2, 0xAF)),
        (PaletteIndex::BRIGHT_BLUE, (0x89, 0xB4, 0xFA)),
        (PaletteIndex::BRIGHT_MAGENTA, (0xF5, 0xC2, 0xE7)),
        (PaletteIndex::BRIGHT_CYAN, (0x94, 0xE2, 0xD5)),
        (PaletteIndex::BRIGHT_WHITE, (0xA6, 0xAD, 0xC8)),
    ];
    for (idx, (r, g, b)) in colors {
        palette.set(idx, RgbColor { r, g, b });
    }
    terminal.set_default_color_palette(Some(palette))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn extract_visible_lines<'alloc, 'cb>(
        terminal: &Terminal<'alloc, 'cb>,
        render_state: &mut RenderState<'alloc>,
        row_iter: &mut RowIterator<'alloc>,
        cell_iter: &mut CellIterator<'alloc>,
    ) -> Vec<String> {
        let snapshot = render_state.update(terminal).unwrap();
        let mut rows = row_iter.update(&snapshot).unwrap();
        let mut lines = Vec::new();
        let mut buf = String::new();
        while let Some(row) = rows.next() {
            let mut line = String::new();
            let mut cells = cell_iter.update(&row).unwrap();
            while let Some(cell) = cells.next() {
                buf.clear();
                cell.graphemes_utf8(&mut buf).unwrap();
                if buf.is_empty() {
                    line.push(' ');
                } else {
                    line.push_str(&buf);
                }
            }
            lines.push(line.trim_end().to_owned());
        }
        lines
    }

    #[test]
    fn vt_render_state_parses_ansi() {
        let mut terminal = Terminal::new(TerminalOptions {
            cols: 40,
            rows: 5,
            max_scrollback: 100,
        })
        .unwrap();
        let mut render_state = RenderState::new().unwrap();
        let mut row_iter = RowIterator::new().unwrap();
        let mut cell_iter = CellIterator::new().unwrap();

        terminal.vt_write(b"\x1b[38;2;255;128;0mHello\x1b[0m VT\r\n");

        let snapshot = render_state.update(&terminal).unwrap();
        let mut rows = row_iter.update(&snapshot).unwrap();
        let first_row = rows.next().expect("first row exists");
        let mut cells = cell_iter.update(first_row).unwrap();
        let first_cell = cells.next().expect("first cell exists");
        assert_eq!(first_cell.graphemes().unwrap(), vec!['H']);
        assert_eq!(
            first_cell.fg_color().unwrap(),
            Some(RgbColor {
                r: 255,
                g: 128,
                b: 0
            })
        );
        drop(rows);
        drop(snapshot);

        let lines = extract_visible_lines(&terminal, &mut render_state, &mut row_iter, &mut cell_iter);
        assert_eq!(lines[0], "Hello VT");
    }

    #[test]
    fn bash_pty_roundtrip_through_libghostty_vt() {
        let mut terminal = Terminal::new(TerminalOptions {
            cols: 80,
            rows: 24,
            max_scrollback: 100,
        })
        .unwrap();
        let mut render_state = RenderState::new().unwrap();
        let mut row_iter = RowIterator::new().unwrap();
        let mut cell_iter = CellIterator::new().unwrap();

        let pty = PtySession::spawn(80, 24, 9, 18, || {}).expect("spawn bash PTY");
        let writer = pty.writer_handle();
        terminal
            .on_pty_write(move |_term, data| {
                if let Ok(mut w) = writer.try_borrow_mut() {
                    let _ = w.write_all(data);
                    let _ = w.flush();
                }
            })
            .unwrap();

        pty.write_all(b"echo GHOSTTY_VT_READY\r\nexit\r\n");

        let deadline = Instant::now() + Duration::from_secs(10);
        let mut saw_marker = false;
        while Instant::now() < deadline {
            while let Ok(ev) = pty.try_recv() {
                match ev {
                    PtyEvent::Output(bytes) => terminal.vt_write(&bytes),
                    PtyEvent::Exited => break,
                }
            }

            let lines = extract_visible_lines(
                &terminal,
                &mut render_state,
                &mut row_iter,
                &mut cell_iter,
            );
            if lines.iter().any(|l| l.contains("GHOSTTY_VT_READY")) {
                saw_marker = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }

        assert!(saw_marker, "did not observe GHOSTTY_VT_READY in bash PTY output");
    }

    #[test]
    fn command_block_alternating_and_separators() {
        let resolved = vec![
            ResolvedBlock {
                start_y: 0,
                id: 0,
                command: "echo zero".to_string(),
                cwd: PathBuf::from("."),
                failed: false,
            },
            ResolvedBlock {
                start_y: 3,
                id: 1,
                command: "echo one".to_string(),
                cwd: PathBuf::from("."),
                failed: true,
            },
            ResolvedBlock {
                start_y: 6,
                id: 2,
                command: "echo two".to_string(),
                cwd: PathBuf::from("."),
                failed: false,
            },
        ];
        // Command 0 (even): header on row 0 (no previous block)
        assert_eq!(
            row_block_info(&resolved, 0, 8, 0),
            RowBlockInfo {
                block_id: Some(0),
                prev_block_id: None,
                header_command: Some("echo zero"),
                failed: false,
            }
        );
        assert_eq!(
            row_block_info(&resolved, 2, 8, 0),
            RowBlockInfo {
                block_id: Some(0),
                prev_block_id: None,
                header_command: None,
                failed: false,
            }
        );
        // Command 1 (odd, failed): header at row 3, prev block 0
        assert_eq!(
            row_block_info(&resolved, 3, 8, 0),
            RowBlockInfo {
                block_id: Some(1),
                prev_block_id: Some(0),
                header_command: Some("echo one"),
                failed: true,
            }
        );
        assert_eq!(
            row_block_info(&resolved, 5, 8, 0),
            RowBlockInfo {
                block_id: Some(1),
                prev_block_id: None,
                header_command: None,
                failed: true,
            }
        );
        // Command 2 (even): header at row 6, prev block 1
        assert_eq!(
            row_block_info(&resolved, 6, 8, 0),
            RowBlockInfo {
                block_id: Some(2),
                prev_block_id: Some(1),
                header_command: Some("echo two"),
                failed: false,
            }
        );
        assert_eq!(
            row_block_info(&resolved, 7, 8, 0),
            RowBlockInfo {
                block_id: Some(2),
                prev_block_id: None,
                header_command: None,
                failed: false,
            }
        );
        // Empty trailing rows below last_output_screen_y (with cursor_x == 0)
        assert_eq!(
            row_block_info(&resolved, 8, 8, 0),
            RowBlockInfo {
                block_id: None,
                prev_block_id: None,
                header_command: None,
                failed: false,
            }
        );
        assert_eq!(
            row_block_info(&resolved, 9, 8, 0),
            RowBlockInfo {
                block_id: None,
                prev_block_id: None,
                header_command: None,
                failed: false,
            }
        );

        // Pruned scrollback preserves parity of rows before the oldest surviving block
        let pruned = vec![
            ResolvedBlock {
                start_y: 5,
                id: 3,
                command: "echo three".to_string(),
                cwd: PathBuf::from("."),
                failed: false,
            },
            ResolvedBlock {
                start_y: 8,
                id: 4,
                command: "echo four".to_string(),
                cwd: PathBuf::from("."),
                failed: false,
            },
        ];
        assert_eq!(
            row_block_info(&pruned, 2, 10, 0),
            RowBlockInfo {
                block_id: Some(2),
                prev_block_id: None,
                header_command: None,
                failed: false,
            }
        );
        assert_eq!(
            row_block_info(&pruned, 5, 10, 0),
            RowBlockInfo {
                block_id: Some(3),
                prev_block_id: Some(2),
                header_command: Some("echo three"),
                failed: false,
            }
        );
    }

    #[test]
    fn command_blocks_track_across_scrollback() {
        let mut terminal = Terminal::new(TerminalOptions {
            cols: 40,
            rows: 5,
            max_scrollback: 100,
        })
        .unwrap();
        let mut blocks = CommandBlocks::default();

        blocks.record_start(&terminal, "cmd0", PathBuf::from("."));
        terminal.vt_write(b"cmd0 line1\r\ncmd0 line2\r\n");
        blocks.finish_active_block(0);

        blocks.record_start(&terminal, "cmd1", PathBuf::from("."));
        terminal.vt_write(b"cmd1 line1\r\ncmd1 line2\r\ncmd1 line3\r\n");
        blocks.finish_active_block(1);
        // Subsequent stray 0 exit code does not clear cmd1's failed flag.
        blocks.finish_active_block(0);

        blocks.record_start(&terminal, "cmd2", PathBuf::from("."));
        terminal.vt_write(b"cmd2 line1\r\ncmd2 line2\r\ncmd2 line3\r\n");
        blocks.finish_active_block(0);

        let resolved = blocks.resolve();
        assert_eq!(
            resolved,
            vec![
                ResolvedBlock {
                    start_y: 0,
                    id: 0,
                    command: "cmd0".to_string(),
                    cwd: PathBuf::from("."),
                    failed: false,
                },
                ResolvedBlock {
                    start_y: 2,
                    id: 1,
                    command: "cmd1".to_string(),
                    cwd: PathBuf::from("."),
                    failed: true,
                },
                ResolvedBlock {
                    start_y: 5,
                    id: 2,
                    command: "cmd2".to_string(),
                    cwd: PathBuf::from("."),
                    failed: false,
                },
            ]
        );
    }

    #[test]
    fn history_selection_scrolls_terminal_to_command_output() {
        let mut terminal = Terminal::new(TerminalOptions {
            cols: 40,
            rows: 5,
            max_scrollback: 100,
        })
        .unwrap();
        let mut blocks = CommandBlocks::default();

        blocks.record_start(&terminal, "first_cmd", PathBuf::from("."));
        terminal.vt_write(b"first_cmd\r\nout1\r\nout2\r\nout3\r\n");

        blocks.record_start(&terminal, "second_cmd", PathBuf::from("."));
        terminal.vt_write(b"second_cmd\r\nout4\r\nout5\r\nout6\r\n");

        blocks.record_start(&terminal, "third_cmd", PathBuf::from("."));
        terminal.vt_write(b"third_cmd\r\nout7\r\nout8\r\nout9\r\n");

        let resolved = blocks.resolve();
        assert_eq!(resolved.len(), 3);
        let first_y = resolved[0].start_y;
        let second_y = resolved[1].start_y;
        assert!(terminal.scrollbar().unwrap().offset > first_y);

        // Selecting the first command scrolls the viewport up to its start row.
        scroll_terminal_to_screen_y(&mut terminal, first_y);
        assert_eq!(terminal.scrollbar().unwrap().offset, first_y);

        // Moving to the second command scrolls down to its start row.
        scroll_terminal_to_screen_y(&mut terminal, second_y);
        assert_eq!(terminal.scrollbar().unwrap().offset, second_y);
    }

    #[test]
    fn truncate_command_label_handles_short_and_long() {
        assert_eq!(truncate_command_label("ls -la", 6), "ls -la");
        assert_eq!(truncate_command_label("  ls -la  ", 10), "ls -la");
        assert_eq!(truncate_command_label("cargo test --release", 10), "cargo tes…");
        assert_eq!(truncate_command_label("cargo", 1), "…");
        assert_eq!(truncate_command_label("cargo", 0), "");
    }

    #[test]
    fn pty_streams_progressive_chunks_and_coalesces_wakes() {
        let mut terminal = Terminal::new(TerminalOptions {
            cols: 80,
            rows: 24,
            max_scrollback: 100,
        })
        .unwrap();
        let mut render_state = RenderState::new().unwrap();
        let mut row_iter = RowIterator::new().unwrap();
        let mut cell_iter = CellIterator::new().unwrap();

        let wake_count = Arc::new(AtomicUsize::new(0));
        let wake_counter = Arc::clone(&wake_count);
        let pty = PtySession::spawn(80, 24, 9, 18, move || {
            wake_counter.fetch_add(1, Ordering::SeqCst);
        })
        .expect("spawn bash PTY");

        let writer = pty.writer_handle();
        terminal
            .on_pty_write(move |_term, data| {
                if let Ok(mut w) = writer.try_borrow_mut() {
                    let _ = w.write_all(data);
                    let _ = w.flush();
                }
            })
            .unwrap();

        pty.write_all(b"for i in 1 2 3; do echo PROG_$i; sleep 0.15; done; exit\r");

        let deadline = Instant::now() + Duration::from_secs(10);
        let mut first_prog_1: Option<Instant> = None;
        let mut first_prog_3: Option<Instant> = None;
        let mut batches_with_output = 0usize;
        let mut exited = false;

        while Instant::now() < deadline {
            let mut got = false;
            while let Ok(ev) = pty.try_recv() {
                match ev {
                    PtyEvent::Output(bytes) => {
                        terminal.vt_write(&bytes);
                        got = true;
                    }
                    PtyEvent::Exited => {
                        exited = true;
                        break;
                    }
                }
            }
            let _ = pty.release_wake_and_should_rewake();

            if got {
                batches_with_output += 1;
                let lines = extract_visible_lines(
                    &terminal,
                    &mut render_state,
                    &mut row_iter,
                    &mut cell_iter,
                );
                if first_prog_1.is_none() && lines.iter().any(|l| l.contains("PROG_1")) {
                    first_prog_1 = Some(Instant::now());
                }
                if first_prog_3.is_none() && lines.iter().any(|l| l.contains("PROG_3")) {
                    first_prog_3 = Some(Instant::now());
                }
            }

            if exited && first_prog_3.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }

        let t1 = first_prog_1.expect("should observe PROG_1 progressively");
        let t3 = first_prog_3.expect("should observe PROG_3 progressively");
        assert!(exited, "bash process should exit cleanly");
        assert!(
            batches_with_output >= 2,
            "expected progressive batches, got {batches_with_output}"
        );
        assert!(
            t3.saturating_duration_since(t1) >= Duration::from_millis(100),
            "PROG_1 and PROG_3 arrived together instead of progressively"
        );
        assert!(
            wake_count.load(Ordering::SeqCst) >= 1,
            "expected at least one coalesced wake notification"
        );
    }

    #[test]
    fn bash_tab_completion_shows_candidates_and_completes() {
        let mut terminal = Terminal::new(TerminalOptions {
            cols: 80,
            rows: 24,
            max_scrollback: 100,
        })
        .unwrap();
        let mut render_state = RenderState::new().unwrap();
        let mut row_iter = RowIterator::new().unwrap();
        let mut cell_iter = CellIterator::new().unwrap();

        let pty = PtySession::spawn(80, 24, 9, 18, || {}).expect("spawn bash PTY");
        let writer = pty.writer_handle();
        terminal
            .on_pty_write(move |_term, data| {
                if let Ok(mut w) = writer.try_borrow_mut() {
                    let _ = w.write_all(data);
                    let _ = w.flush();
                }
            })
            .unwrap();

        // Wait until bash finishes initialization (indicated by OSC 7 pwd).
        let init_deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < init_deadline {
            while let Ok(ev) = pty.try_recv() {
                if let PtyEvent::Output(bytes) = ev {
                    terminal.vt_write(&bytes);
                }
            }
            if terminal.pwd().is_ok_and(|p| !p.is_empty()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        // Test 1: unique completion ("Cargo.t" -> "Cargo.toml").
        pty.write_all(b"ls Cargo.t\t");
        let comp_deadline = Instant::now() + Duration::from_secs(5);
        let mut completed_line = String::new();
        while Instant::now() < comp_deadline {
            while let Ok(ev) = pty.try_recv() {
                if let PtyEvent::Output(bytes) = ev {
                    terminal.vt_write(&bytes);
                }
            }
            if let Some((line, _)) = extract_active_line(&terminal)
                && line.contains("Cargo.toml")
            {
                completed_line = line;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            completed_line.contains("Cargo.toml"),
            "expected Tab completion to Cargo.toml, active line was {completed_line:?}"
        );

        // Test 2: ambiguous completion ("src/" -> shows main.rs, pty.rs, etc.).
        pty.write_all(b"\x01\x0bls src/\t");
        let cand_deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_candidates = false;
        while Instant::now() < cand_deadline {
            while let Ok(ev) = pty.try_recv() {
                if let PtyEvent::Output(bytes) = ev {
                    terminal.vt_write(&bytes);
                }
            }
            let lines = extract_visible_lines(
                &terminal,
                &mut render_state,
                &mut row_iter,
                &mut cell_iter,
            );
            let joined = lines.join("\n");
            if joined.contains("main.rs") && joined.contains("pty.rs") {
                saw_candidates = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            saw_candidates,
            "expected Tab on 'ls src/' to list completion candidates in output area"
        );

        pty.write_all(b"\x03exit\r");
    }

    #[test]
    fn osc_prompt_tracker_detects_split_sequences() {
        let mut tracker = OscPromptTracker::default();

        // 1-byte chunk splits across BEL and ST terminators.
        let mut signals = Vec::new();
        let mut exit_codes = Vec::new();
        for &b in b"hello\x1b]133;C\x07world\x1b]133;D;42\x1b\\\x1b]7;file://host/dir\x07\x1b]133;A\x1b\\" {
            let batch = tracker.feed(&[b]);
            if let Some(sig) = batch.prompt_signal {
                signals.push(sig);
            }
            if let Some(code) = batch.exit_code {
                exit_codes.push(code);
            }
        }
        assert_eq!(
            signals,
            vec![
                PromptSignal::CommandStarted,
                PromptSignal::PromptReady,
                PromptSignal::PromptReady,
                PromptSignal::PromptReady,
            ]
        );
        assert_eq!(exit_codes, vec![42]);

        // Same-chunk start + finish preserves exit code even when followed by OSC 7 and 133;A.
        let batch = tracker.feed(b"\x1b]133;C\x07fast\x1b]133;D;2\x07\x1b]7;file://h/d\x07\x1b]133;A\x07");
        assert_eq!(batch.prompt_signal, Some(PromptSignal::PromptReady));
        assert_eq!(batch.exit_code, Some(2));
    }

    #[test]
    fn bash_command_running_state_tracks_execution_lifecycle() {
        let mut terminal = Terminal::new(TerminalOptions {
            cols: 80,
            rows: 24,
            max_scrollback: 100,
        })
        .unwrap();
        let mut render_state = RenderState::new().unwrap();
        let mut row_iter = RowIterator::new().unwrap();
        let mut cell_iter = CellIterator::new().unwrap();
        let pty = PtySession::spawn(80, 24, 9, 18, || {}).expect("failed to spawn bash PTY");
        let writer = pty.writer_handle();
        terminal
            .on_pty_write(move |_term, data| {
                if let Ok(mut w) = writer.try_borrow_mut() {
                    let _ = w.write_all(data);
                    let _ = w.flush();
                }
            })
            .unwrap();
        let mut tracker = OscPromptTracker::default();
        let mut raw_init = Vec::new();

        // Wait for initial prompt readiness.
        let init_deadline = Instant::now() + Duration::from_secs(6);
        let mut initial_ready = false;
        while Instant::now() < init_deadline {
            while let Ok(ev) = pty.try_recv() {
                if let PtyEvent::Output(bytes) = ev {
                    raw_init.extend_from_slice(&bytes);
                    if matches!(
                        tracker.feed(&bytes).prompt_signal,
                        Some(PromptSignal::PromptReady)
                    ) {
                        initial_ready = true;
                    }
                    terminal.vt_write(&bytes);
                }
            }
            if initial_ready {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(
            initial_ready,
            "expected initial PromptReady from bash; pwd={:?}; raw={:?}",
            terminal.pwd(),
            String::from_utf8_lossy(&raw_init)
        );

        // Run a command that does not change PWD and wait for output + PromptReady.
        pty.write_all(b"sleep 0.35; echo RUN_DONE_42\r");
        let cmd_deadline = Instant::now() + Duration::from_secs(6);
        let mut saw_output = false;
        let mut ready_after_output = false;
        while Instant::now() < cmd_deadline {
            while let Ok(ev) = pty.try_recv() {
                if let PtyEvent::Output(bytes) = ev {
                    let batch = tracker.feed(&bytes);
                    terminal.vt_write(&bytes);
                    if !saw_output {
                        let lines = extract_visible_lines(
                            &terminal,
                            &mut render_state,
                            &mut row_iter,
                            &mut cell_iter,
                        );
                        if lines.iter().any(|l| l.contains("RUN_DONE_42")) {
                            saw_output = true;
                        }
                    }
                    if saw_output && matches!(batch.prompt_signal, Some(PromptSignal::PromptReady))
                    {
                        ready_after_output = true;
                    }
                }
            }
            if saw_output && ready_after_output {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        assert!(saw_output, "expected RUN_DONE_42 output from bash");
        assert!(
            ready_after_output,
            "expected PromptReady signal after command finished without cd"
        );
        pty.write_all(b"exit\r");
    }

    #[test]
    fn bash_nonzero_exit_code_marks_command_block_failed() {
        let mut terminal = Terminal::new(TerminalOptions {
            cols: 80,
            rows: 24,
            max_scrollback: 100,
        })
        .unwrap();
        let pty = PtySession::spawn(80, 24, 9, 18, || {}).expect("spawn bash PTY");
        let writer = pty.writer_handle();
        terminal
            .on_pty_write(move |_term, data| {
                if let Ok(mut w) = writer.try_borrow_mut() {
                    let _ = w.write_all(data);
                    let _ = w.flush();
                }
            })
            .unwrap();
        let mut tracker = OscPromptTracker::default();
        let mut blocks = CommandBlocks::default();

        // Wait for initial prompt readiness.
        let init_deadline = Instant::now() + Duration::from_secs(6);
        while Instant::now() < init_deadline {
            let mut ready = false;
            while let Ok(ev) = pty.try_recv() {
                if let PtyEvent::Output(bytes) = ev {
                    if matches!(tracker.feed(&bytes).prompt_signal, Some(PromptSignal::PromptReady)) {
                        ready = true;
                    }
                    terminal.vt_write(&bytes);
                }
            }
            if ready {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        // Run a failing command and verify its exit code marks the block as failed.
        blocks.record_start(&terminal, "false", PathBuf::from("."));
        pty.write_all(b"false\r");
        let deadline = Instant::now() + Duration::from_secs(6);
        let mut observed_code = None;
        while Instant::now() < deadline {
            while let Ok(ev) = pty.try_recv() {
                if let PtyEvent::Output(bytes) = ev {
                    let batch = tracker.feed(&bytes);
                    if let Some(code) = batch.exit_code {
                        blocks.finish_active_block(code);
                        observed_code = Some(code);
                    }
                    terminal.vt_write(&bytes);
                }
            }
            if observed_code.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        assert_eq!(observed_code, Some(1));
        let resolved = blocks.resolve();
        assert_eq!(resolved.len(), 1);
        assert!(resolved[0].failed, "expected failed block for exit code 1");
        pty.write_all(b"exit\r");
    }

    #[test]
    fn new_tab_spawns_pty_in_same_directory() {
        let sub_dir = std::env::current_dir().unwrap().join("src");
        assert!(sub_dir.is_dir());

        let mut tab = TerminalTab::new(1, 80, 24, sub_dir.clone(), None).unwrap();
        assert_eq!(tab.current_cwd(), sub_dir);
        assert_eq!(tab.tab_title(), "src");

        let pty = PtySession::spawn_in_dir(80, 24, 9, 18, Some(&sub_dir), || {})
            .expect("spawn bash PTY in subdirectory");
        let writer = pty.writer_handle();
        tab.terminal
            .on_pty_write(move |_term, data| {
                if let Ok(mut w) = writer.try_borrow_mut() {
                    let _ = w.write_all(data);
                    let _ = w.flush();
                }
            })
            .unwrap();

        let deadline = Instant::now() + Duration::from_secs(6);
        let mut observed_pwd = String::new();
        while Instant::now() < deadline {
            while let Ok(ev) = pty.try_recv() {
                if let PtyEvent::Output(bytes) = ev {
                    tab.terminal.vt_write(&bytes);
                }
            }
            if let Ok(pwd) = tab.terminal.pwd()
                && !pwd.is_empty()
            {
                observed_pwd = pwd.to_owned();
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        assert!(
            observed_pwd.ends_with("/src"),
            "expected new tab PTY to start in src directory, got OSC 7 pwd={observed_pwd:?}"
        );
        pty.write_all(b"exit\r");
    }

    #[test]
    fn session_config_saves_and_restores_multiple_tabs_and_cwds() {
        let root_dir = std::env::current_dir().unwrap();
        let src_dir = root_dir.join("src");
        let docs_dir = root_dir.join("docs");
        assert!(src_dir.is_dir() && docs_dir.is_dir());

        let saved = config::Config {
            font_size: 17.0,
            tabs: vec![
                config::TabConfig {
                    cwd: root_dir.to_string_lossy().into_owned(),
                    title: None,
                },
                config::TabConfig {
                    cwd: src_dir.to_string_lossy().into_owned(),
                    title: Some("Backend".to_string()),
                },
                config::TabConfig {
                    cwd: docs_dir.to_string_lossy().into_owned(),
                    title: Some("Docs".to_string()),
                },
            ],
            active_tab: 2,
        };

        let mut core = TerminalCore::new_with_config(saved.clone(), false).unwrap();
        assert_eq!(core.tabs.len(), 3);
        assert_eq!(core.active_tab, 2);
        assert_eq!(core.base_font_size, 17.0);
        assert_eq!(core.tabs[0].current_cwd(), root_dir);
        assert_eq!(core.tabs[1].current_cwd(), src_dir);
        assert_eq!(core.tabs[2].current_cwd(), docs_dir);
        assert_eq!(core.tabs[0].tab_title(), dir_basename(&root_dir));
        assert_eq!(core.tabs[1].tab_title(), "Backend");
        assert_eq!(core.tabs[2].tab_title(), "Docs");

        let snap = core.snapshot_config();
        assert_eq!(snap, saved);

        // Clearing a custom title resets back to the directory basename.
        core.tabs[1].custom_title = None;
        assert_eq!(core.tabs[1].tab_title(), "src");
        assert_eq!(core.snapshot_config().tabs[1].title, None);
    }

    #[test]
    fn load_window_icon_decodes_embedded_png() {
        let (w, h, rgba) = load_window_icon().expect("embedded icon.png should decode");
        assert_eq!(w, 512);
        assert_eq!(h, 512);
        assert_eq!(rgba.len(), (w * h * 4) as usize);
        // Corner pixel should be transparent and center pixel opaque.
        assert_eq!(rgba[3], 0, "top-left corner should be transparent");
        let center_alpha = rgba[((256 * 512 + 256) * 4 + 3) as usize];
        assert_eq!(center_alpha, 255, "center pixel should be opaque");
    }

    #[test]
    fn hover_resolves_clickable_directory_in_viewport() {
        let mut core = TerminalCore::new().unwrap();
        let cwd = core.active().current_cwd();
        let tab = core.active_mut();
        tab.blocks.record_start(&tab.terminal, "ls -la", cwd);
        tab.terminal
            .vt_write(b"ls -la\r\ndrwxr-xr-x 1 user 0 Nov 25 17:32 src\r\n-rw-r--r-- 1 user 344 Nov 25 17:08 Cargo.toml\r\n");

        let bounds = BoundingBox::from_min_max(0.0, 0.0, 900.0, 500.0);
        let (_, _, _, _, cell_w, cell_h, _) = core.fonts.fonts_for_size(core.base_font_size);

        // Row 0 is the command header -> not clickable.
        assert!(core.resolve_hover(bounds, 1.0, cell_w * 1.0, cell_h * 0.5).is_none());

        // Row 1 ends with "src" at columns 33..36 -> clickable directory.
        let hover = core
            .resolve_hover(bounds, 1.0, cell_w * 34.5, cell_h * 1.5)
            .expect("hovering over 'src' should resolve");
        assert_eq!(hover.row, 1);
        assert_eq!(hover.start_col, 33);
        assert_eq!(hover.end_col, 36);
        assert_eq!(
            hover.action,
            click_action::ClickAction::RunCommand("cd src".to_owned())
        );

        // Row 2 ends with "Cargo.toml" (a text file) -> clickable to open sidebar.
        let file_hover = core
            .resolve_hover(bounds, 1.0, cell_w * 38.0, cell_h * 2.5)
            .expect("hovering over 'Cargo.toml' should resolve");
        assert_eq!(file_hover.row, 2);
        assert_eq!(
            file_hover.action,
            click_action::ClickAction::OpenSidebar {
                path: core.active().current_cwd().join("Cargo.toml"),
                kind: click_action::SidebarKind::Text,
            }
        );

        // Non-existent token ("drwxr-xr-x") is not clickable.
        assert!(
            core.resolve_hover(bounds, 1.0, cell_w * 2.0, cell_h * 1.5)
                .is_none()
        );
    }

    #[test]
    fn resolve_file_at_cursor_resolves_files_and_ignores_headers_and_dirs() {
        let mut core = TerminalCore::new().unwrap();
        let cwd = core.active().current_cwd();
        let tab = core.active_mut();
        tab.blocks.record_start(&tab.terminal, "ls -la", cwd);
        tab.terminal
            .vt_write(b"ls -la\r\ndrwxr-xr-x 1 user 0 Nov 25 17:32 src\r\n-rw-r--r-- 1 user 344 Nov 25 17:08 Cargo.toml\r\n");

        let bounds = BoundingBox::from_min_max(0.0, 0.0, 900.0, 500.0);
        let (_, _, _, _, cell_w, cell_h, _) = core.fonts.fonts_for_size(core.base_font_size);

        // Row 0 is the command header -> None.
        assert!(
            core.resolve_file_at_cursor(bounds, 1.0, cell_w * 1.0, cell_h * 0.5)
                .is_none()
        );

        // Row 1 ends with "src" (directory) -> None.
        assert!(
            core.resolve_file_at_cursor(bounds, 1.0, cell_w * 34.5, cell_h * 1.5)
                .is_none()
        );

        // Row 2 ends with "Cargo.toml" (file) -> resolves.
        let (row, resolved) = core
            .resolve_file_at_cursor(bounds, 1.0, cell_w * 38.0, cell_h * 2.5)
            .expect("right-clicking 'Cargo.toml' should resolve");
        assert_eq!(row, 2);
        assert_eq!(resolved.path, core.active().current_cwd().join("Cargo.toml"));
        assert_eq!(resolved.sidebar_kind, Some(click_action::SidebarKind::Text));
    }

    #[test]
    #[ignore]
    fn generate_readme_screenshots() {
        let out_dir = PathBuf::from("docs").join("screenshots");
        std::fs::create_dir_all(&out_dir).expect("create docs/screenshots");

        let width: i32 = 920;
        let height: i32 = 560;
        let scale: f32 = 1.0;

        let render_png_with_sidebar = |core: &mut TerminalCore,
                                       sidebar: Option<&sidebar::FileSidebarView>,
                                       input_text: &str,
                                       running: bool,
                                       elapsed: f32,
                                       file_name: &str| {
            let mut surface = vg::surfaces::raster_n32_premul((width, height))
                .expect("create Skia raster surface");
            let canvas = surface.canvas();

            let tab_h = 28.0 * scale;
            let div_h = 22.0 * scale;
            let input_h = 42.0 * scale;
            let term_h = height as f32 - tab_h - div_h - input_h;

            let summaries: Vec<tab_bar::TabSummary> = core
                .tabs
                .iter()
                .map(|t| tab_bar::TabSummary {
                    title: t.tab_title(),
                    running: t.command_running,
                })
                .collect();
            let tab_bar = tab_bar::TabBarView::new_for_render(summaries, core.active_tab);
            tab_bar.draw_into(
                canvas,
                BoundingBox::from_min_max(0.0, 0.0, width as f32, tab_h),
                scale,
            );

            let sidebar_w = if sidebar.is_some() {
                (width as f32 * 0.42).round()
            } else {
                0.0
            };
            let term_w = width as f32 - sidebar_w;

            core.draw_into(
                canvas,
                BoundingBox::from_min_max(0.0, tab_h, term_w, tab_h + term_h),
                scale,
            );

            if let Some(sb) = sidebar {
                sb.draw_into(
                    canvas,
                    BoundingBox::from_min_max(term_w, tab_h, width as f32, tab_h + term_h),
                    scale,
                );
            }

            let divider = input_bar::PromptDividerView::new_for_render(core.active().prompt_label());
            divider.draw_into(
                canvas,
                BoundingBox::from_min_max(0.0, tab_h + term_h, width as f32, tab_h + term_h + div_h),
                scale,
            );

            input_bar::TerminalInputView::draw_snapshot(
                canvas,
                BoundingBox::from_min_max(
                    0.0,
                    tab_h + term_h + div_h,
                    width as f32,
                    height as f32,
                ),
                scale,
                input_text,
                running,
                elapsed,
            );

            let img = surface.image_snapshot();
            let data = img
                .encode(None, vg::EncodedImageFormat::PNG, None)
                .expect("encode PNG");
            std::fs::write(out_dir.join(file_name), data.as_bytes()).expect("write PNG");
        };

        let render_png = |core: &mut TerminalCore,
                          input_text: &str,
                          running: bool,
                          elapsed: f32,
                          file_name: &str| {
            render_png_with_sidebar(core, None, input_text, running, elapsed, file_name);
        };

        let drain_until_ready = |tab: &mut TerminalTab, wait_for_cmd_done: bool| {
            let deadline = Instant::now() + Duration::from_secs(8);
            let mut saw_ready = false;
            let mut saw_started = !wait_for_cmd_done;
            while Instant::now() < deadline {
                while let Some(Ok(ev)) = tab.pty.as_ref().map(PtySession::try_recv) {
                    if let PtyEvent::Output(bytes) = ev {
                        let osc = tab.osc_tracker.feed(&bytes);
                        if let Some(code) = osc.exit_code {
                            tab.blocks.finish_active_block(code);
                        }
                        if let Some(sig) = osc.prompt_signal {
                            match sig {
                                PromptSignal::CommandStarted => saw_started = true,
                                PromptSignal::PromptReady if saw_started => saw_ready = true,
                                _ => {}
                            }
                        }
                        tab.terminal.vt_write(&bytes);
                    }
                }
                if let Ok(pwd) = tab.terminal.pwd()
                    && !pwd.is_empty()
                {
                    tab.last_pwd = pwd.to_owned();
                }
                if saw_ready {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        };

        let run_cmd = |core: &mut TerminalCore, cmd: &str| {
            let tab = core.active_mut();
            let cwd = tab.current_cwd();
            tab.blocks.record_start(&tab.terminal, cmd, cwd);
            let mut bytes = cmd.as_bytes().to_vec();
            bytes.push(b'\r');
            tab.write_pty(&bytes);
            drain_until_ready(tab, true);
        };

        let mut core = TerminalCore::new().unwrap();
        let cwd = core.active().current_cwd();
        let pty = PtySession::spawn_in_dir(100, 26, 9, 18, Some(&cwd), || {}).unwrap();
        let writer = pty.writer_handle();
        core.active_mut()
            .terminal
            .on_pty_write(move |_term, data| {
                if let Ok(mut w) = writer.try_borrow_mut() {
                    let _ = w.write_all(data);
                    let _ = w.flush();
                }
            })
            .unwrap();
        core.active_mut().pty = Some(pty);
        core.resize_to_bounds(width as f32, 468.0, 9.0, 18.0);
        drain_until_ready(core.active_mut(), false);

        // 1. Overview: alternating command blocks, centered headers, divider + cwd, input bar
        run_cmd(&mut core, "ls -la");
        run_cmd(&mut core, "git log --oneline -n 6");
        render_png(&mut core, "", false, 0.0, "overview-blocks.png");

        // 1b. Ctrl-F search box with highlighted matches
        let active_idx = core.active_tab;
        core.search.open(&core.tabs[active_idx].terminal);
        if let Some(y) = core.search.push_str("Nov 25", &core.tabs[active_idx].terminal) {
            core.scroll_to_search_match(y);
        }
        render_png(&mut core, "", false, 0.0, "search-find.png");
        core.search.close();
        core.active_mut()
            .terminal
            .scroll_viewport(ScrollViewport::Bottom);

        // 1c. Failed command (non-zero exit code) rendered in red
        run_cmd(&mut core, "ls nonexistent_file");
        render_png(&mut core, "", false, 0.0, "error-output.png");

        // 2. Smart TAB completion popup
        let tab_cwd = core.active().current_cwd();
        if let completion::CompletionAction::ShowPopup(mut popup) =
            completion::CompletionPopup::open("ls src/", 7, &tab_cwd)
        {
            popup.move_down();
            core.active_mut().active_popup = Some(ActivePopup::Completion(popup));
        }
        render_png(&mut core, "ls src/", false, 0.0, "tab-completion.png");
        core.active_mut().active_popup = None;

        // 3. Ctrl-H history popup (scrolls to earlier command)
        let entries: Vec<completion::HistoryEntry> = core
            .active_mut()
            .blocks
            .resolve()
            .into_iter()
            .rev()
            .map(|b| completion::HistoryEntry {
                command: b.command,
                start_y: b.start_y,
            })
            .collect();
        if let Some(mut popup) = completion::HistoryPopup::new(entries) {
            popup.move_down();
            if let Some(sel) = popup.selected_entry() {
                core.scroll_to_screen_y(sel.start_y);
            }
            core.active_mut().active_popup = Some(ActivePopup::History(popup));
        }
        render_png(&mut core, "", false, 0.0, "history-popup.png");
        core.active_mut().active_popup = None;
        core.active_mut()
            .terminal
            .scroll_viewport(ScrollViewport::Bottom);

        // 4. Running command spinner
        core.active_mut().command_running = true;
        render_png(&mut core, "", true, 0.28, "running-spinner.png");
        core.active_mut().command_running = false;

        // 5. Multiple tabs (Ctrl-T -> new tab in same directory, then cd src)
        let sub_cwd = core.active().current_cwd();
        let mut tab2 = TerminalTab::new(1, core.cols, core.rows, sub_cwd.clone(), None).unwrap();
        let pty2 = PtySession::spawn_in_dir(core.cols, core.rows, 9, 18, Some(&sub_cwd), || {})
            .unwrap();
        let writer2 = pty2.writer_handle();
        tab2.terminal
            .on_pty_write(move |_term, data| {
                if let Ok(mut w) = writer2.try_borrow_mut() {
                    let _ = w.write_all(data);
                    let _ = w.flush();
                }
            })
            .unwrap();
        tab2.pty = Some(pty2);
        drain_until_ready(&mut tab2, false);
        core.tabs.push(tab2);
        core.active_tab = 1;
        run_cmd(&mut core, "cd src");
        run_cmd(&mut core, "ls -la");
        render_png(&mut core, "", false, 0.0, "multi-tab.png");

        // 5b. Right-click file context menu on a file in ls -la output
        let full_term_bounds = BoundingBox::from_min_max(0.0, 28.0, width as f32, 496.0);
        let (_, _, _, _, cell_w, cell_h, _) = core.fonts.fonts_for_size(core.base_font_size);
        for row in 0..core.rows {
            if let Some(cells) = extract_viewport_row_chars(&core.active().terminal, row) {
                let line_str: String = cells.iter().collect();
                let target_col = line_str.find("main.rs").or_else(|| line_str.find("fonts.rs"));
                if let Some(col) = target_col
                    && let Some((resolved_row, resolved)) = core.resolve_file_at_cursor(
                        full_term_bounds,
                        1.0,
                        (col as f32 + 1.5) * cell_w,
                        28.0 + (row as f32 + 0.5) * cell_h,
                    )
                {
                    let mut menu = file_menu::FileContextMenu::new(
                        resolved.path,
                        resolved.sidebar_kind,
                        (resolved_row, resolved.start_col, resolved.end_col),
                        (resolved.start_col as f32 + 2.0) * cell_w,
                        (resolved_row as f32 + 1.15) * cell_h,
                    );
                    menu.hovered = Some(0);
                    core.file_menu = Some(menu);
                    render_png(&mut core, "", false, 0.0, "file-context-menu.png");
                    core.file_menu = None;
                    break;
                }
            }
        }

        // 6. Clickable text file with syntax-highlighted resizable sidebar
        let fonts_rs = core.active().current_cwd().join("fonts.rs");
        let text_sidebar =
            sidebar::FileSidebarView::new_for_render(&fonts_rs, click_action::SidebarKind::Text);
        // Highlight "fonts.rs" in the terminal output to show hover feedback as well.
        let term_bounds = BoundingBox::from_min_max(0.0, 28.0, (width as f32 * 0.58).round(), 496.0);
        for row in 0..core.rows {
            if let Some(cells) = extract_viewport_row_chars(&core.active().terminal, row) {
                let line_str: String = cells.iter().collect();
                if let Some(col) = line_str.find("fonts.rs") {
                    core.hovered_link = core.resolve_hover(
                        term_bounds,
                        1.0,
                        (col as f32 + 1.5) * cell_w,
                        28.0 + (row as f32 + 0.5) * cell_h,
                    );
                    break;
                }
            }
        }
        render_png_with_sidebar(
            &mut core,
            Some(&text_sidebar),
            "",
            false,
            0.0,
            "sidebar-text.png",
        );
        core.hovered_link = None;

        // 7. Clickable image file (prince-ega.png) in resizable right sidebar
        let home_dir = std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .unwrap_or_default();
        let pics_dir = PathBuf::from(&home_dir).join("rust").join("eighty").join("pics");
        let prince_png = pics_dir.join("prince-ega.png");
        if prince_png.is_file() {
            let mut tab3 = TerminalTab::new(2, core.cols, core.rows, pics_dir.clone(), None).unwrap();
            let pty3 =
                PtySession::spawn_in_dir(core.cols, core.rows, 9, 18, Some(&pics_dir), || {})
                    .unwrap();
            let writer3 = pty3.writer_handle();
            tab3.terminal
                .on_pty_write(move |_term, data| {
                    if let Ok(mut w) = writer3.try_borrow_mut() {
                        let _ = w.write_all(data);
                        let _ = w.flush();
                    }
                })
                .unwrap();
            tab3.pty = Some(pty3);
            drain_until_ready(&mut tab3, false);
            core.tabs.push(tab3);
            core.active_tab = 2;
            run_cmd(&mut core, "ls -la");

            let img_sidebar = sidebar::FileSidebarView::new_for_render(
                &prince_png,
                click_action::SidebarKind::Image,
            );
            for row in 0..core.rows {
                if let Some(cells) = extract_viewport_row_chars(&core.active().terminal, row) {
                    let line_str: String = cells.iter().collect();
                    if let Some(col) = line_str.find("prince-ega.png") {
                        core.hovered_link = core.resolve_hover(
                            term_bounds,
                            1.0,
                            (col as f32 + 1.5) * cell_w,
                            28.0 + (row as f32 + 0.5) * cell_h,
                        );
                        break;
                    }
                }
            }
            render_png_with_sidebar(
                &mut core,
                Some(&img_sidebar),
                "",
                false,
                0.0,
                "sidebar-image.png",
            );
            core.hovered_link = None;
        }

        // 8. Cropped tab title area with right-click Rename context menu
        render_tab_rename_screenshot(&out_dir);

        for tab in &core.tabs {
            tab.write_pty(b"exit\r");
        }
    }

    fn render_tab_rename_screenshot(out_dir: &std::path::Path) {
        let width: i32 = 620;
        let height: i32 = 84;
        let scale: f32 = 1.0;
        let tab_h = 28.0 * scale;

        let mut surface = vg::surfaces::raster_n32_premul((width, height))
            .expect("create Skia raster surface");
        let canvas = surface.canvas();

        // Fill terminal area below the tab bar with the standard Catppuccin Mocha background.
        let mut bg_paint = vg::Paint::default();
        bg_paint.set_style(vg::PaintStyle::Fill);
        bg_paint.set_color(vg::Color::from_rgb(
            EVEN_BLOCK_BG.r,
            EVEN_BLOCK_BG.g,
            EVEN_BLOCK_BG.b,
        ));
        canvas.draw_rect(
            vg::Rect::from_xywh(0.0, 0.0, width as f32, height as f32),
            &bg_paint,
        );

        let tabs = vec![
            tab_bar::TabSummary {
                title: "Backend".to_string(),
                running: false,
            },
            tab_bar::TabSummary {
                title: "src".to_string(),
                running: false,
            },
            tab_bar::TabSummary {
                title: "docs".to_string(),
                running: false,
            },
        ];
        let tab_bar = tab_bar::TabBarView::new_for_render(tabs, 1);
        tab_bar.draw_into(
            canvas,
            BoundingBox::from_min_max(0.0, 0.0, width as f32, tab_h),
            scale,
        );

        let ui_font = fonts::UiFont::load();
        let mut menu = tab_bar::TabContextMenu::new(1, 224.0);
        menu.hovered = true;
        menu.draw(
            canvas,
            BoundingBox::from_min_max(0.0, tab_h, width as f32, height as f32),
            scale,
            &ui_font,
        );

        let img = surface.image_snapshot();
        let data = img
            .encode(None, vg::EncodedImageFormat::PNG, None)
            .expect("encode PNG");
        std::fs::write(out_dir.join("tab-rename-menu.png"), data.as_bytes())
            .expect("write PNG");
    }

    #[test]
    #[ignore]
    fn generate_tab_rename_screenshot() {
        let out_dir = PathBuf::from("docs").join("screenshots");
        std::fs::create_dir_all(&out_dir).expect("create docs/screenshots");
        render_tab_rename_screenshot(&out_dir);
    }

    #[test]
    fn selection_drag_x_preserves_cell_position_with_fractional_widths() {
        for cell_w in [8.4_f32, 8.6] {
            let geometry_cell_w = cell_w.round() as u32;
            for col in [0.0_f32, 10.0, 100.0] {
                for fraction in [0.25_f32, 0.75] {
                    let x = (col + fraction) * cell_w;
                    let actual = selection_drag_x(x, cell_w, geometry_cell_w);
                    let expected = f64::from(col + fraction) * f64::from(geometry_cell_w);
                    assert!((actual - expected).abs() < 0.001);
                }
            }
        }
    }

    #[test]
    fn terminal_selection_gesture_and_copy_text() {
        let mut core = TerminalCore::new().unwrap();
        let (_, _, _, _, cell_w, cell_h, _) = core.fonts.fonts_for_size(core.base_font_size);
        let bounds = BoundingBox {
            x: 0.0,
            y: 0.0,
            w: 40.0 * cell_w,
            h: 10.0 * cell_h,
        };
        core.resize_to_bounds(bounds.w, bounds.h, cell_w, cell_h);

        core.active_mut()
            .terminal
            .vt_write(b"hello worldfoo\r\nsecond line   \r\n");

        // Drag selection across "hello world"
        core.begin_selection_press(bounds, 1.0, cell_w * 0.5, cell_h * 0.5, 1);
        core.update_selection_drag(bounds, 1.0, cell_w * 10.25, cell_h * 0.5, false);
        assert_eq!(core.active().selected_text().as_deref(), Some("hello worl"));
        core.update_selection_drag(bounds, 1.0, cell_w * 10.75, cell_h * 0.5, false);
        assert!(core.finish_selection_release(bounds, 1.0, cell_w * 10.75, cell_h * 0.5).is_none());
        assert_eq!(core.active().selected_text().as_deref(), Some("hello world"));

        // RenderState exposes row.selection() on the selected row
        {
            let active_idx = core.active_tab;
            let snapshot = core.render_state.update(&core.tabs[active_idx].terminal).unwrap();
            let mut rows = core.row_iter.update(&snapshot).unwrap();
            let first_row = rows.next().unwrap();
            let sel = first_row.selection().unwrap().expect("expected row selection");
            assert_eq!(sel.start_x, 0);
            assert_eq!(sel.end_x, 10);
        }

        // Double-click word selection on "second"
        core.begin_selection_press(bounds, 1.0, cell_w * 2.5, cell_h * 1.5, 2);
        let _ = core.finish_selection_release(bounds, 1.0, cell_w * 2.5, cell_h * 1.5);
        assert_eq!(core.active().selected_text().as_deref(), Some("second"));

        // Triple-click line selection on row 1 (trimmed trailing spaces)
        core.begin_selection_press(bounds, 1.0, cell_w * 2.5, cell_h * 1.5, 3);
        let _ = core.finish_selection_release(bounds, 1.0, cell_w * 2.5, cell_h * 1.5);
        assert_eq!(
            core.active().selected_text().as_deref(),
            Some("second line")
        );

        // Select all & clear
        let all = core.active().terminal.select_all().unwrap().unwrap();
        core.active().terminal.set_selection(Some(&all)).unwrap();
        assert_eq!(
            core.active().selected_text().as_deref(),
            Some("hello worldfoo\nsecond line")
        );
        core.active_mut().clear_selection();
        assert!(!core.active().has_selection());
    }

    #[test]
    fn terminal_drag_across_link_cancels_pending_click_action() {
        let mut core = TerminalCore::new().unwrap();
        let (_, _, _, _, cell_w, cell_h, _) = core.fonts.fonts_for_size(core.base_font_size);
        let bounds = BoundingBox {
            x: 0.0,
            y: 0.0,
            w: 60.0 * cell_w,
            h: 10.0 * cell_h,
        };
        core.resize_to_bounds(bounds.w, bounds.h, cell_w, cell_h);

        core.active_mut().terminal.vt_write(b"open src/main.rs now\r\n");
        let start_x = cell_w * 6.5;
        let mid_y = cell_h * 0.5;
        let hover = core
            .resolve_hover(bounds, 1.0, start_x, mid_y)
            .expect("src/main.rs should resolve as clickable link");

        // Stationary click preserves pending action
        core.active_mut().pending_click_action = Some((start_x, mid_y, hover.action.clone()));
        core.begin_selection_press(bounds, 1.0, start_x, mid_y, 1);
        core.update_selection_drag(bounds, 1.0, start_x + 1.0, mid_y, false);
        let fired = core.finish_selection_release(bounds, 1.0, start_x + 1.0, mid_y);
        assert_eq!(fired, Some(hover.action.clone()));

        // Dragging >= 3px cancels pending action and produces text selection
        core.active_mut().pending_click_action = Some((start_x, mid_y, hover.action));
        core.begin_selection_press(bounds, 1.0, start_x, mid_y, 1);
        core.update_selection_drag(bounds, 1.0, start_x + cell_w * 6.0, mid_y, false);
        assert!(core.active().pending_click_action.is_none());
        let fired_after_drag =
            core.finish_selection_release(bounds, 1.0, start_x + cell_w * 6.0, mid_y);
        assert_eq!(fired_after_drag, None);
        assert!(core.active().selected_text().is_some());
    }
}
