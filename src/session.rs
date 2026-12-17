//! The last session: the open documents (path, page, zoom, view mode) and which one was active, kept in
//! `session.json` next to the settings. It is written while the program runs, not only at exit,
//! so a crash loses no tabs. The `running` flag tells the next start that the last run did not end
//! normally (see `App::new`).
//!
//! A separate file (not `config.json`) because it changes with every page turn and only the
//! instance that owns the single-instance listener writes it.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::Config;

/// One open document: enough to open it again where the user left it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionEntry {
    pub path: String,
    /// The page shown (0-based).
    pub page: usize,
    /// Zoom of the document, as `ZoomMode::to_config`.
    pub zoom_mode: String,
    pub zoom_percent: f32,
    /// Dark pages of the document, as `Dark::to_config`.
    pub dark: String,
    /// View mode of the document, as `ViewMode::to_config`; empty (a session from before #112) =
    /// the default of the settings.
    pub view_mode: String,
    /// Rotate View (#113), as `Turn::to_config` (degrees); 0 (also a session from before) = upright.
    pub view_turn: u16,
    /// Right-to-left spreads (#158): the choice of the user; `None` = what the document asks for.
    pub rtl: Option<bool>,
}

impl Default for SessionEntry {
    fn default() -> Self {
        Self {
            path: String::new(),
            page: 0,
            zoom_mode: "fit_width".into(),
            zoom_percent: 100.0,
            dark: "off".into(),
            view_mode: String::new(),
            view_turn: 0,
            rtl: None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub tabs: Vec<SessionEntry>,
    /// Index of the active tab.
    pub active: usize,
    /// Set while the program runs; cleared at a normal exit. Still set at start = crash.
    pub running: bool,
}

impl Session {
    pub fn path() -> Option<PathBuf> {
        Config::dir().map(|d| d.join("session.json"))
    }

    /// Reads the session; a missing or broken file gives an empty one.
    pub fn load() -> Self {
        Self::path()
            .map(|p| Self::load_from(&p))
            .unwrap_or_default()
    }

    pub fn load_from(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        match Self::path() {
            Some(p) => self.save_to(&p),
            None => Ok(()),
        }
    }

    /// Writes through a temporary file, so a crash never leaves half a file.
    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_defaults() {
        let dir = std::env::temp_dir().join(format!("mmpdfedit-session-{}", std::process::id()));
        let file = dir.join("session.json");
        let s = Session {
            tabs: vec![SessionEntry {
                path: "a.pdf".into(),
                page: 4,
                view_mode: "two_pages".into(),
                view_turn: 270,
                rtl: Some(true),
                ..Default::default()
            }],
            active: 0,
            running: true,
        };
        s.save_to(&file).unwrap();
        assert_eq!(Session::load_from(&file), s);
        // Missing fields get defaults, a broken file gives an empty session.
        std::fs::write(&file, r#"{ "tabs": [ { "path": "b.pdf" } ] }"#).unwrap();
        let loaded = Session::load_from(&file);
        assert_eq!(loaded.tabs[0].zoom_mode, "fit_width");
        assert_eq!(loaded.tabs[0].dark, "off");
        assert_eq!(loaded.tabs[0].rtl, None, "a session from before #158");
        assert_eq!(
            loaded.tabs[0].view_mode, "",
            "an old session: the default view mode"
        );
        assert_eq!(loaded.tabs[0].view_turn, 0, "an old session: upright");
        assert!(!loaded.running);
        std::fs::write(&file, "{ not json").unwrap();
        assert_eq!(Session::load_from(&file), Session::default());
        let _ = std::fs::remove_dir_all(dir);
    }
}
