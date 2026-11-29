use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const DEFAULT_FONT_SIZE: f32 = 15.0;
pub const MIN_FONT_SIZE: f32 = 8.0;
pub const MAX_FONT_SIZE: f32 = 40.0;
pub const FONT_SIZE_STEP: f32 = 1.0;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TabConfig {
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedTabConfig {
    pub cwd: PathBuf,
    pub title: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Config {
    #[serde(default = "default_font_size")]
    pub font_size: f32,
    #[serde(default)]
    pub tabs: Vec<TabConfig>,
    #[serde(default)]
    pub active_tab: usize,
}

fn default_font_size() -> f32 {
    DEFAULT_FONT_SIZE
}

impl Default for Config {
    fn default() -> Self {
        Self {
            font_size: DEFAULT_FONT_SIZE,
            tabs: Vec::new(),
            active_tab: 0,
        }
    }
}

impl Config {
    /// Resolve saved tabs into valid working directories (plus optional custom titles)
    /// and the clamped active tab index. Falls back to a single tab in `fallback_cwd`
    /// when no tabs are saved.
    pub fn resolved_tabs(&self, fallback_cwd: &Path) -> (Vec<ResolvedTabConfig>, usize) {
        if self.tabs.is_empty() {
            return (
                vec![ResolvedTabConfig {
                    cwd: fallback_cwd.to_path_buf(),
                    title: None,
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
                ResolvedTabConfig { cwd, title }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip_and_clamping() {
        let dir = std::env::temp_dir().join(format!("newterm-config-test-{}", std::process::id()));
        let path = dir.join("config.json");
        let _ = std::fs::remove_dir_all(&dir);

        // Missing file falls back to default.
        assert_eq!(Config::load_from(&path), Config::default());

        // Save and reload custom font size and tabs (including custom tab titles).
        let src_dir = std::env::current_dir().unwrap().join("src");
        let cfg = Config {
            font_size: 19.0,
            tabs: vec![
                TabConfig {
                    cwd: std::env::current_dir()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                    title: None,
                },
                TabConfig {
                    cwd: src_dir.to_string_lossy().into_owned(),
                    title: Some("Backend".to_owned()),
                },
            ],
            active_tab: 1,
        };
        cfg.save_to(&path).expect("save config.json");
        let loaded = Config::load_from(&path);
        assert_eq!(loaded, cfg);

        let fallback = std::env::current_dir().unwrap();
        let (tabs, active) = loaded.resolved_tabs(&fallback);
        assert_eq!(
            tabs,
            vec![
                ResolvedTabConfig {
                    cwd: fallback.clone(),
                    title: None,
                },
                ResolvedTabConfig {
                    cwd: src_dir,
                    title: Some("Backend".to_owned()),
                },
            ]
        );
        assert_eq!(active, 1);

        // Missing directory in saved tab falls back cleanly and clamps active_tab.
        let stale = Config {
            font_size: 15.0,
            tabs: vec![TabConfig {
                cwd: "/nonexistent/path/for/newterm/test".to_owned(),
                title: Some("   ".to_owned()),
            }],
            active_tab: 5,
        };
        let (stale_tabs, stale_active) = stale.resolved_tabs(&fallback);
        assert_eq!(
            stale_tabs,
            vec![ResolvedTabConfig {
                cwd: fallback,
                title: None,
            }]
        );
        assert_eq!(stale_active, 0);

        // Out-of-range values in JSON are clamped on load.
        std::fs::write(&path, r#"{"font_size": 200.0}"#).unwrap();
        assert_eq!(Config::load_from(&path).font_size, MAX_FONT_SIZE);

        std::fs::write(&path, r#"{"font_size": 2.0}"#).unwrap();
        assert_eq!(Config::load_from(&path).font_size, MIN_FONT_SIZE);

        // Invalid JSON falls back to default.
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(Config::load_from(&path), Config::default());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
