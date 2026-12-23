use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const DEFAULT_FONT_SIZE: f32 = 15.0;
pub const MIN_FONT_SIZE: f32 = 8.0;
pub const MAX_FONT_SIZE: f32 = 40.0;
pub const FONT_SIZE_STEP: f32 = 1.0;
pub const DEFAULT_BASH_SHELL_ID: u32 = 1;
pub const DEFAULT_POWERSHELL_SHELL_ID: u32 = 2;
pub const MAX_SAVED_TAB_BYTES: usize = 4096;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ShellConfig {
    pub id: u32,
    pub name: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TabConfig {
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_id: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_output: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedTabConfig {
    pub cwd: PathBuf,
    pub title: Option<String>,
    pub shell_id: Option<u32>,
    pub saved_output: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Config {
    #[serde(default = "default_font_size")]
    pub font_size: f32,
    #[serde(default = "default_shells")]
    pub shells: Vec<ShellConfig>,
    #[serde(default = "default_shell_id", alias = "Default shell")]
    pub default_shell: u32,
    #[serde(default)]
    pub tabs: Vec<TabConfig>,
    #[serde(default)]
    pub active_tab: usize,
}

fn default_font_size() -> f32 {
    DEFAULT_FONT_SIZE
}

fn default_shell_id() -> u32 {
    DEFAULT_BASH_SHELL_ID
}

pub fn default_shells() -> Vec<ShellConfig> {
    let mut shells = vec![ShellConfig {
        id: DEFAULT_BASH_SHELL_ID,
        name: "bash".to_owned(),
        path: crate::pty::find_bash_executable()
            .to_string_lossy()
            .into_owned(),
    }];
    if let Some(ps) = crate::pty::find_powershell() {
        shells.push(ShellConfig {
            id: DEFAULT_POWERSHELL_SHELL_ID,
            name: "PowerShell".to_owned(),
            path: ps.to_string_lossy().into_owned(),
        });
    }
    shells
}

impl Default for Config {
    fn default() -> Self {
        Self {
            font_size: DEFAULT_FONT_SIZE,
            shells: default_shells(),
            default_shell: DEFAULT_BASH_SHELL_ID,
            tabs: Vec::new(),
            active_tab: 0,
        }
    }
}

impl Config {
    /// Return the configured default shell entry (falling back to the first entry
    /// with a non-empty path if `default_shell` does not match any entry).
    pub fn default_shell_entry(&self) -> Option<&ShellConfig> {
        self.shells
            .iter()
            .find(|s| s.id == self.default_shell && !s.path.trim().is_empty())
            .or_else(|| self.shells.iter().find(|s| !s.path.trim().is_empty()))
    }

    /// Resolve the executable path of the configured default shell.
    #[cfg(test)]
    pub fn default_shell_path(&self) -> Option<PathBuf> {
        self.default_shell_entry()
            .map(|s| PathBuf::from(s.path.trim()))
    }

    /// Return the configured shell entry matching `shell_id` (if present and non-empty),
    /// falling back to `default_shell_entry()`.
    pub fn shell_entry(&self, shell_id: Option<u32>) -> Option<&ShellConfig> {
        shell_id
            .and_then(|id| {
                self.shells
                    .iter()
                    .find(|s| s.id == id && !s.path.trim().is_empty())
            })
            .or_else(|| self.default_shell_entry())
    }

    /// Resolve the executable path of the shell for `shell_id` (or the default shell).
    pub fn shell_path(&self, shell_id: Option<u32>) -> Option<PathBuf> {
        self.shell_entry(shell_id)
            .map(|s| PathBuf::from(s.path.trim()))
    }

    /// Resolve saved tabs into valid working directories (plus optional custom titles and shell ids)
    /// and the clamped active tab index. Falls back to a single tab in `fallback_cwd`
    /// when no tabs are saved.
    pub fn resolved_tabs(&self, fallback_cwd: &Path) -> (Vec<ResolvedTabConfig>, usize) {
        if self.tabs.is_empty() {
            return (
                vec![ResolvedTabConfig {
                    cwd: fallback_cwd.to_path_buf(),
                    title: None,
                    shell_id: None,
                    saved_output: None,
                }],
                0,
            );
        }
        let tabs: Vec<ResolvedTabConfig> = self
            .tabs
            .iter()
            .map(|t| {
                let p = PathBuf::from(&t.cwd);
                let cwd = if p.is_dir() {
                    p
                } else {
                    fallback_cwd.to_path_buf()
                };
                let title = t
                    .title
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                let saved_output = t
                    .saved_output
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(|s| crate::vt::truncate_tail_utf8(s, MAX_SAVED_TAB_BYTES));
                ResolvedTabConfig {
                    cwd,
                    title,
                    shell_id: t.shell_id,
                    saved_output,
                }
            })
            .collect();
        let active = self.active_tab.min(tabs.len().saturating_sub(1));
        (tabs, active)
    }
}

pub fn clamp_font_size(size: f32) -> f32 {
    if !size.is_finite() {
        return DEFAULT_FONT_SIZE;
    }
    size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
}

impl Config {
    /// Returns the platform-appropriate path for `config.json` (e.g. `%APPDATA%\NewTerm\config.json`
    /// on Windows, `~/.config/NewTerm/config.json` on Linux,
    /// `~/Library/Application Support/NewTerm/config.json` on macOS).
    pub fn path() -> Option<PathBuf> {
        dirs::config_dir().map(|dir| dir.join("NewTerm").join("config.json"))
    }

    pub fn load() -> Self {
        Self::path()
            .map(|p| Self::load_from(&p))
            .unwrap_or_default()
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(contents) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let mut cfg: Self = serde_json::from_str(&contents).unwrap_or_default();
        cfg.font_size = clamp_font_size(cfg.font_size);
        cfg
    }

    pub fn save(&self) {
        if let Some(path) = Self::path()
            && let Err(err) = self.save_to(&path)
        {
            eprintln!("failed to save config to {}: {err}", path.display());
        }
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut normalized = self.clone();
        normalized.font_size = clamp_font_size(normalized.font_size);
        let json = serde_json::to_string_pretty(&normalized)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        std::fs::write(path, json)
    }
}
