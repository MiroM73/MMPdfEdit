//! The last session: the open documents (path, page, zoom, view mode), the windows they were in
//! (#130) and which one was active, kept in
//! `session.json` next to the settings. It is written while the program runs, not only at exit,
//! so a crash loses no tabs. The `running` flag tells the next start that the last run did not end
//! normally (see `App::new`).
//!
//! A separate file (not `config.json`) because it changes with every page turn and only the
//! instance that owns the single-instance listener writes it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};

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
    /// The window the tab is in: an index into `Session::windows` (0, also a session from before
    /// #130 = the first one).
    #[serde(deserialize_with = "lenient")]
    pub window: usize,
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
            window: 0,
        }
    }
}

/// One main window (#130). The place of the first window is in the settings (`Config::main_window`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionWindow {
    /// Its active tab: an index into `Session::tabs`, like `Session::active`.
    #[serde(deserialize_with = "lenient")]
    pub active: usize,
    /// The upper left corner in physical pixels of the whole desktop: logical ones depend on the
    /// monitor, which would have to be known first.
    #[serde(deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    pub pos: Option<[f32; 2]>,
    /// The size inside the borders in logical pixels, when not maximized.
    #[serde(deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    pub size: Option<[f32; 2]>,
    #[serde(deserialize_with = "lenient")]
    pub maximized: bool,
}

/// No desktop reaches this far, no window is this large (nor can it be drawn).
const FARTHEST: f32 = 100_000.0;
const LARGEST: f32 = 10_000.0;

impl SessionWindow {
    /// Forgets a position and a size that cannot be right.
    pub fn checked(&self) -> Self {
        let within = |low: f32, high: f32| {
            move |v: &[f32; 2]| v.iter().all(|x| x.is_finite() && (low..=high).contains(x))
        };
        Self {
            pos: self.pos.filter(within(-FARTHEST, FARTHEST)),
            size: self.size.filter(within(1.0, LARGEST)),
            ..self.clone()
        }
    }
}

/// A value that cannot be read is the default one: the session of the documents must not be lost
/// for the sake of their windows.
fn lenient<'de, D: Deserializer<'de>, T: DeserializeOwned + Default>(d: D) -> Result<T, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

/// `lenient` for each element, so that the others keep their places in the list.
fn lenient_list<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<SessionWindow>, D::Error> {
    let values: Vec<serde_json::Value> = lenient(d)?;
    let read = |v| serde_json::from_value(v).unwrap_or_default();
    Ok(values.into_iter().map(read).collect())
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub tabs: Vec<SessionEntry>,
    /// Index of the active tab (of the first window).
    pub active: usize,
    /// The windows (#130); none (also a session from before) = all tabs are in one.
    #[serde(deserialize_with = "lenient_list")]
    pub windows: Vec<SessionWindow>,
    /// The window used last, an index into `windows`.
    #[serde(deserialize_with = "lenient")]
    pub last_window: usize,
    /// Set while the program runs; cleared at a normal exit. Still set at start = crash.
    pub running: bool,
}

/// A window to make from the session. It has at least one tab.
#[derive(Clone, Debug, PartialEq)]
pub struct WindowTabs {
    /// Its index in `Session::windows`.
    pub index: usize,
    /// Its tabs as indices into `Session::tabs`, in their order.
    pub tabs: Vec<usize>,
    /// The one of them that is shown.
    pub active: usize,
    /// The window used last.
    pub last: bool,
}

/// All tabs in one window, where the system can show no more; the active one is that of the
/// window used last.
pub fn in_one_window(windows: &[WindowTabs]) -> Vec<WindowTabs> {
    let Some(last) = windows.iter().find(|w| w.last) else {
        return Vec::new();
    };
    let mut tabs: Vec<usize> = windows.iter().flat_map(|w| w.tabs.clone()).collect();
    tabs.sort_unstable();
    vec![WindowTabs {
        index: 0,
        tabs,
        active: last.active,
        last: true,
    }]
}

impl Session {
    /// The windows with their tabs, the first window first, exactly one of them the last used.
    /// Whatever the file says, every document is in one of them: a tab of a window that does not
    /// exist is in the first one, a file that is there twice (the same `key`) where it comes
    /// first. A window without tabs is left out.
    pub fn layout(&self, key: impl Fn(&str) -> String) -> Vec<WindowTabs> {
        // The entry that stands for each entry: itself, or the first one of the same file.
        let mut seen: HashMap<String, usize> = HashMap::new();
        let owner: Vec<usize> = (self.tabs.iter().enumerate())
            .map(|(i, e)| *seen.entry(key(&e.path)).or_insert(i))
            .collect();
        let mut tabs = vec![Vec::new(); self.windows.len().max(1)];
        for (i, entry) in self.tabs.iter().enumerate() {
            if owner[i] == i {
                let known = entry.window < tabs.len();
                tabs[if known { entry.window } else { 0 }].push(i);
            }
        }
        let mut windows: Vec<WindowTabs> = Vec::new();
        for (index, tabs) in tabs.into_iter().enumerate() {
            let Some(&first) = tabs.first() else {
                continue;
            };
            // An older version of the program writes only `active`.
            let active = match index {
                0 => self.active,
                _ => self.windows[index].active,
            };
            let active = owner.get(active).filter(|i| tabs.contains(i));
            windows.push(WindowTabs {
                index,
                active: active.copied().unwrap_or(first),
                tabs,
                last: false,
            });
        }
        let last = windows.iter().position(|w| w.index == self.last_window);
        if let Some(window) = windows.get_mut(last.unwrap_or(0)) {
            window.last = true;
        }
        windows
    }

    /// Other documents are open than in `other`, or in other windows: worth writing at once.
    pub fn moved_since(&self, other: &Session) -> bool {
        self.tabs.len() != other.tabs.len()
            || (self.tabs.iter().zip(&other.tabs))
                .any(|(a, b)| a.path != b.path || a.window != b.window)
    }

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
            windows: vec![SessionWindow {
                active: 0,
                pos: Some([-1200.0, 33.0]),
                size: Some([800.3, 600.0]),
                maximized: true,
            }],
            last_window: 0,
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
        assert!(!loaded.running && loaded.windows.is_empty());
        std::fs::write(&file, "{ not json").unwrap();
        assert_eq!(Session::load_from(&file), Session::default());
        let _ = std::fs::remove_dir_all(dir);
    }

    fn entries(windows: &[usize]) -> Vec<SessionEntry> {
        let entry = |(i, window): (usize, &usize)| SessionEntry {
            path: format!("{}.pdf", (b'a' + i as u8) as char),
            window: *window,
            ..Default::default()
        };
        windows.iter().enumerate().map(entry).collect()
    }

    fn window(active: usize) -> SessionWindow {
        SessionWindow {
            active,
            ..Default::default()
        }
    }

    /// `index:tabs>active`, `!` = used last.
    fn text(windows: &[WindowTabs]) -> String {
        let one = |w: &WindowTabs| {
            let last = if w.last { "!" } else { "" };
            format!("{}:{:?}>{}{last}", w.index, w.tabs, w.active)
        };
        windows.iter().map(one).collect::<Vec<_>>().join(" ")
    }

    fn layout(session: &Session) -> String {
        text(&session.layout(str::to_owned))
    }

    #[test]
    fn the_tabs_go_to_their_windows() {
        let session = Session {
            tabs: entries(&[0, 1, 0, 2, 1]),
            active: 2,
            windows: vec![window(2), window(4), window(3)],
            last_window: 1,
            running: false,
        };
        assert_eq!(layout(&session), "0:[0, 2]>2 1:[1, 4]>4! 2:[3]>3");
        let one = in_one_window(&session.layout(str::to_owned));
        assert_eq!(text(&one), "0:[0, 1, 2, 3, 4]>4!");
        assert!(in_one_window(&[]).is_empty());
        assert_eq!(layout(&Session::default()), "");
    }

    #[test]
    fn an_old_session_is_one_window() {
        let old = r#"{ "tabs": [ { "path": "a" }, { "path": "b" } ], "active": 1 }"#;
        let session: Session = serde_json::from_str(old).unwrap();
        assert_eq!(layout(&session), "0:[0, 1]>1!");
    }

    /// The version before #130 read these fields only.
    #[test]
    fn an_older_program_reads_the_new_file() {
        #[derive(Deserialize)]
        struct Old {
            tabs: Vec<serde_json::Value>,
            active: usize,
        }
        let session = Session {
            tabs: entries(&[1, 0]),
            active: 1,
            windows: vec![window(1), window(0)],
            ..Default::default()
        };
        let old: Old = serde_json::from_str(&serde_json::to_string(&session).unwrap()).unwrap();
        assert_eq!((old.tabs.len(), old.active), (2, 1));
    }

    #[test]
    fn a_tab_is_never_lost() {
        let mut session = Session {
            tabs: entries(&[1, 7, usize::MAX]),
            active: 0,
            windows: vec![window(0), window(9)],
            last_window: 5,
            running: true,
        };
        // Windows that do not exist, active tabs of another window or of none.
        assert_eq!(layout(&session), "0:[1, 2]>1! 1:[0]>0");
        // The first window has no tabs: another one is the first.
        session.tabs = entries(&[1, 1]);
        assert_eq!(layout(&session), "1:[0, 1]>0!");
        // The same file twice: once, where it comes first; it stays the active one of its window.
        session.tabs = entries(&[0, 0, 0, 1]);
        session.tabs[2].path = "b.pdf".into();
        session.tabs[3].path = "a.pdf".into();
        session.active = 2;
        assert_eq!(layout(&session), "0:[0, 1]>1!");
        session.windows.clear();
        assert_eq!(layout(&session), "0:[0, 1]>1!");
    }

    #[test]
    fn values_that_cannot_be_read_cost_no_tab() {
        let broken = r#"{
            "tabs": [ { "path": "a", "window": -1 }, { "path": "b", "window": "x" },
                      { "path": "c", "window": 2 }, { "path": "d", "window": 1.5 } ],
            "active": 1,
            "windows": [ 7, { "active": -3, "pos": [null, 1], "size": "big", "maximized": 1 },
                         { "active": 2, "pos": [5, 6], "size": [1, 2, 3] } ],
            "last_window": null }"#;
        let session: Session = serde_json::from_str(broken).unwrap();
        assert_eq!(layout(&session), "0:[0, 1, 3]>1! 2:[2]>2");
        assert_eq!(session.windows[1], SessionWindow::default());
        assert_eq!(session.windows[2].pos, Some([5.0, 6.0]));
        assert_eq!(session.windows[2].size, None);
        let no_list = r#"{ "tabs": [ { "path": "a", "window": 3 } ], "windows": { "a": 1 } }"#;
        let session: Session = serde_json::from_str(no_list).unwrap();
        assert_eq!(layout(&session), "0:[0]>0!");
    }

    #[test]
    fn a_place_that_cannot_be_right_is_forgotten() {
        let place = |x, w| {
            let window = SessionWindow {
                pos: Some([x, 10.0]),
                size: Some([w, 600.0]),
                ..Default::default()
            };
            let checked = window.checked();
            (checked.pos.is_some(), checked.size.is_some())
        };
        assert_eq!(place(-1900.0, 800.0), (true, true));
        for bad in [f32::NAN, f32::INFINITY, -1e30, 1e30] {
            assert_eq!(place(bad, bad), (false, false), "{bad}");
        }
        assert_eq!(place(0.0, 0.0), (true, false));
    }

    #[test]
    fn a_tab_in_another_window_is_written_at_once() {
        let session = |windows: &[usize]| Session {
            tabs: entries(windows),
            ..Default::default()
        };
        let saved = session(&[0, 0]);
        assert!(session(&[0]).moved_since(&saved));
        assert!(session(&[0, 1]).moved_since(&saved));
        let mut same = session(&[0, 0]);
        same.tabs[0].page = 3;
        same.windows = vec![SessionWindow {
            pos: Some([1.0, 2.0]),
            ..Default::default()
        }];
        same.last_window = 1;
        assert!(!same.moved_since(&saved), "that can wait");
        same.tabs[1].path = "z.pdf".into();
        assert!(same.moved_since(&saved));
    }
}
