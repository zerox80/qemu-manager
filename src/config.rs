//! Einstellungen, gespeichert unter ~/.config/qemu-manager/config.json

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ViewMode {
    List,
    Cards,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Ordner, in denen nach VMs gesucht wird ("~" erlaubt)
    pub search_dirs: Vec<String>,
    /// Wie tief in die Suchordner hinabgestiegen wird
    pub scan_depth: usize,
    /// Aktualisierung der großen Vorschau (ausgewählte VM), Millisekunden
    pub preview_ms: u64,
    /// Aktualisierung der kleinen Vorschaubilder, Millisekunden
    pub thumb_ms: u64,
    /// Terminal für SSH, z. B. "kgx --" (leer = automatisch)
    pub terminal: String,
    /// Kennwort aus CREDENTIALS.txt per stdin an xfreerdp übergeben
    pub rdp_pass_password: bool,
    /// Zusätzliche xfreerdp-Argumente
    pub rdp_extra_args: String,
    pub view: ViewMode,
    pub show_activity: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            search_dirs: vec!["~/VMs".into()],
            scan_depth: 3,
            preview_ms: 700,
            thumb_ms: 2500,
            terminal: String::new(),
            rdp_pass_password: true,
            rdp_extra_args: String::new(),
            view: ViewMode::List,
            show_activity: false,
        }
    }
}

pub fn config_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("qemu-manager")
        .join("config.json")
}

impl Config {
    pub fn load() -> Config {
        let path = config_path();
        match std::fs::read_to_string(&path) {
            Ok(s) => serde_json::from_str(&s).unwrap_or_default(),
            Err(_) => Config::default(),
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let path = config_path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&path, json).map_err(|e| e.to_string())
    }

    pub fn search_paths(&self) -> Vec<PathBuf> {
        self.search_dirs.iter().map(|s| expand_tilde(s)).collect()
    }
}

pub fn expand_tilde(s: &str) -> PathBuf {
    let s = s.trim();
    if s == "~" {
        return dirs::home_dir().unwrap_or_default();
    }
    if let Some(rest) = s.strip_prefix("~/") {
        return dirs::home_dir().unwrap_or_default().join(rest);
    }
    PathBuf::from(s)
}

/// Pfad hübsch mit ~ anzeigen.
pub fn pretty_path(p: &Path) -> String {
    if let Some(home) = dirs::home_dir() {
        if let Ok(rest) = p.strip_prefix(&home) {
            if rest.as_os_str().is_empty() {
                return "~".into();
            }
            return format!("~/{}", rest.display());
        }
    }
    p.display().to_string()
}
