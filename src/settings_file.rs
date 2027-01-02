//! Export and import of the settings as one JSON file (#127): Preferences → General → Settings file.
//!
//! What belongs to this machine or this moment is never exported and never taken from a file: the
//! geometry of every window (`*_window` fields), the time of the last update check and the version
//! the user skipped, the certificate thumbprint, the printer and the scanner. The recent files and
//! the folders last used travel only when the user asks for them.
//!
//! An import merges over the *current* settings field by field: a missing field keeps its value, an
//! unknown one is ignored and one of a wrong type is skipped and counted - a single bad value never
//! resets the rest to the defaults.

use crate::config::Config;
use serde_json::{Map, Value};
use std::path::Path;

/// Name of the program in the file, and the kind of file.
const PROGRAM: &str = "MMPdfEdit";
const KIND: &str = "settings";
/// A larger file is refused.
pub const MAX_SIZE: u64 = 1024 * 1024;
/// The name offered by the save dialog.
pub const FILE_NAME: &str = "MMPdfEdit-settings.json";

/// Top-level fields that belong to this machine or moment (besides the `*_window` ones).
const NEVER: [&str; 4] = [
    "update_last_check",
    "update_skipped",
    "print_printer",
    "scan_device",
];
/// Fields of the `sign` group that stay on this machine: the certificate, and the time stamp server, which
/// is contacted only when the user of this machine has entered it (#173).
const NEVER_SIGN: [&str; 3] = ["thumbprint", "time_stamp", "time_stamp_url"];
/// Paths of files and folders: only with the recent files.
const PATHS: [&str; 4] = [
    "recent_files",
    "find_folder",
    "scan_folder",
    "create_pdf_folder",
];
/// Paths inside the `sign` group.
const PATHS_SIGN: [&str; 1] = ["picture"];

/// A bare `config.json` is recognised by at least this many known keys.
const BARE_MIN_KEYS: usize = 3;

/// The settings taken from a file.
#[derive(Debug)]
pub struct Imported {
    pub config: Config,
    /// Values that were taken.
    pub applied: usize,
    /// Values of a wrong type that were left as they were.
    pub skipped: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ImportError {
    TooLarge,
    NotJson,
    /// Valid JSON that is not a settings file of this program.
    Foreign,
}

/// A field that never travels.
fn is_machine_bound(key: &str) -> bool {
    key.ends_with("_window") || NEVER.contains(&key)
}

/// The settings file as text. `include_recent`: the recent files and the folders last used.
pub fn export(cfg: &Config, include_recent: bool) -> String {
    let mut settings = match serde_json::to_value(cfg) {
        Ok(Value::Object(m)) => m,
        _ => Map::new(),
    };
    settings
        .retain(|k, _| !is_machine_bound(k) && (include_recent || !PATHS.contains(&k.as_str())));
    if let Some(Value::Object(sign)) = settings.get_mut("sign") {
        sign.retain(|k, _| {
            !NEVER_SIGN.contains(&k.as_str())
                && (include_recent || !PATHS_SIGN.contains(&k.as_str()))
        });
    }
    let mut file = Map::new();
    file.insert("program".into(), PROGRAM.into());
    file.insert("kind".into(), KIND.into());
    file.insert("version".into(), env!("CARGO_PKG_VERSION").into());
    file.insert("settings".into(), Value::Object(settings));
    serde_json::to_string_pretty(&Value::Object(file)).unwrap_or_default()
}

/// Reads a settings file (an export, or a bare `config.json`) and merges it over `current`.
pub fn import(text: &str, current: &Config) -> Result<Imported, ImportError> {
    if text.len() as u64 > MAX_SIZE {
        return Err(ImportError::TooLarge);
    }
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(text) else {
        return Err(ImportError::NotJson);
    };
    let mut state = match serde_json::to_value(current) {
        Ok(Value::Object(m)) => m,
        _ => return Err(ImportError::Foreign),
    };
    let (settings, is_export) = if root.contains_key("program") || root.contains_key("kind") {
        let right = root.get("program").and_then(Value::as_str) == Some(PROGRAM)
            && root.get("kind").and_then(Value::as_str) == Some(KIND);
        match root.get("settings") {
            Some(Value::Object(s)) if right => (s, true),
            _ => return Err(ImportError::Foreign),
        }
    } else if root.keys().filter(|k| state.contains_key(*k)).count() >= BARE_MIN_KEYS {
        (&root, false)
    } else {
        return Err(ImportError::Foreign);
    };

    let (mut applied, mut skipped) = (0, 0);
    for (key, value) in settings {
        if !state.contains_key(key) || is_machine_bound(key) {
            continue;
        }
        let is_path = PATHS.contains(&key.as_str());
        if is_path && !is_export {
            continue;
        }
        let new = if key == "sign" {
            merge_sign(&state[key], value, is_export)
        } else {
            value.clone()
        };
        let old = state.insert(key.clone(), new);
        if serde_json::from_value::<Config>(Value::Object(state.clone())).is_ok() {
            applied += 1;
        } else {
            skipped += 1;
            if let Some(old) = old {
                state.insert(key.clone(), old);
            }
        }
    }
    let mut config: Config =
        serde_json::from_value(Value::Object(state)).map_err(|_| ImportError::Foreign)?;
    sanitize(&mut config);
    Ok(Imported {
        config,
        applied,
        skipped,
    })
}

/// The `sign` group of the file laid over the current one, without what stays on this machine.
fn merge_sign(current: &Value, new: &Value, is_export: bool) -> Value {
    let (Value::Object(cur), Value::Object(new)) = (current, new) else {
        // Not an object: the value fails to parse and is counted as skipped.
        return new.clone();
    };
    let mut merged = cur.clone();
    for (k, v) in new {
        let bound = NEVER_SIGN.contains(&k.as_str())
            || (PATHS_SIGN.contains(&k.as_str()) && !is_export)
            || !cur.contains_key(k);
        if !bound {
            merged.insert(k.clone(), v.clone());
        }
    }
    Value::Object(merged)
}

/// Brings numbers that other code uses as they are into a sane range (a hand-edited or hostile
/// file may hold anything).
pub fn sanitize(c: &mut Config) {
    let d = Config::default();
    let fin = |v: &mut f32, default: f32, lo: f32, hi: f32| {
        *v = if v.is_finite() {
            v.clamp(lo, hi)
        } else {
            default
        };
    };
    fin(
        &mut c.zoom_percent,
        d.zoom_percent,
        crate::view::ZOOM_MIN,
        crate::view::ZOOM_MAX,
    );
    fin(
        &mut c.zoom_new_percent,
        d.zoom_new_percent,
        crate::view::ZOOM_MIN,
        crate::view::ZOOM_MAX,
    );
    for z in [&mut c.zoom_interface, &mut c.zoom_pane, &mut c.zoom_windows] {
        *z = z.filter(|v| v.is_finite()).map(|v| v.clamp(0.5, 4.0));
    }
    fin(&mut c.loupe_zoom, d.loupe_zoom, 1.0, 16.0);
    fin(&mut c.side_pane_width, d.side_pane_width, 100.0, 2000.0);
    fin(&mut c.stamp_opacity, d.stamp_opacity, 0.0, 1.0);
    fin(&mut c.stamp_angle, d.stamp_angle, -360.0, 360.0);
    fin(&mut c.handwriting_width, d.handwriting_width, 1.0, 8.0);
    fin(&mut c.create_pdf_margin, d.create_pdf_margin, 0.0, 200.0);
    fin(&mut c.scan_custom_w, d.scan_custom_w, 1.0, 5000.0);
    fin(&mut c.scan_custom_h, d.scan_custom_h, 1.0, 5000.0);
    c.tile_cache_mb = c.tile_cache_mb.clamp(16, 2048);
    c.thumb_cache_mb = c.thumb_cache_mb.clamp(1, 2048);
    c.undo_budget_mb = c.undo_budget_mb.min(16_384);
    c.snapshot_dpi = c.snapshot_dpi.clamp(30, 1200);
    c.export_dpi = c.export_dpi.clamp(30, 1200);
    c.scan_dpi = c.scan_dpi.clamp(30, 2400);
    c.enhance.dpi = c.enhance.dpi.clamp(72, 600);
    c.stamp_max_px = c.stamp_max_px.min(20_000);
    c.pointer_size_percent = c.pointer_size_percent.clamp(75, 300);
    c.presentation_advance_secs = c.presentation_advance_secs.min(3600);
    c.max_recent_files = c
        .max_recent_files
        .min(crate::config::MAX_RECENT_FILES_LIMIT);
    c.view_history_max = c.view_history_limit();
    c.quick_access.truncate(100);
    c.mark_presets.truncate(500);
    c.trim_recent();
}

/// Writes `text` through a temporary file next to `path`, so a half-written file never appears.
pub fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    write_atomic_bytes(path, text.as_bytes())
}

/// [`write_atomic`] for a file that is not text.
pub fn write_atomic_bytes(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// Reads a settings file of at most [`MAX_SIZE`] bytes (a larger one is `TooLarge`).
pub fn read_limited(path: &Path) -> std::io::Result<Result<String, ImportError>> {
    use std::io::Read;
    let file = std::fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(MAX_SIZE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_SIZE {
        return Ok(Err(ImportError::TooLarge));
    }
    Ok(String::from_utf8(bytes).map_err(|_| ImportError::NotJson))
}

#[cfg(test)]
#[path = "settings_file_tests.rs"]
mod tests;
