#![allow(clippy::field_reassign_with_default)]

use super::*;
use serde_json::json;

fn changed() -> Config {
    let mut c = Config::default();
    c.theme = "dark".into();
    c.language = "sk".into();
    c.tile_cache_mb = 300;
    c.single_instance = !c.single_instance;
    c.zoom_interface = Some(1.25);
    c.quick_access = vec!["file.open".into()];
    c.recent_files = vec!["C:\\a.pdf".into()];
    c.find_folder = "C:\\docs".into();
    c.scan_folder = "C:\\scans".into();
    c.create_pdf_folder = "C:\\out".into();
    c.preferences_window.pos = Some([10.0, 20.0]);
    c.update_last_check = 12345;
    c.update_skipped = "9.9.9".into();
    c.print_printer = "HP".into();
    c.scan_device = "WIA".into();
    c.sign.thumbprint = "ABCDEF".into();
    c.sign.time_stamp = true;
    c.sign.time_stamp_url = "http://tsa.test/".into();
    c.sign.reason = "approved".into();
    c.sign.picture = "C:\\sig.png".into();
    c
}

/// The settings of the machine: what never travels is set back to what it was.
fn without_machine_data(mut c: Config, cur: &Config) -> Config {
    c.update_last_check = cur.update_last_check;
    c.update_skipped = cur.update_skipped.clone();
    c.print_printer = cur.print_printer.clone();
    c.scan_device = cur.scan_device.clone();
    c.sign.thumbprint = cur.sign.thumbprint.clone();
    c.sign.time_stamp = cur.sign.time_stamp;
    c.sign.time_stamp_url = cur.sign.time_stamp_url.clone();
    c
}

#[test]
fn export_then_import_gives_the_same_settings_except_the_machine_ones() {
    let src = changed();
    let target = Config::default();
    let got = import(&export(&src, false), &target).unwrap();
    assert_eq!(got.skipped, 0);
    let c = got.config;
    assert_eq!(c.theme, "dark");
    assert_eq!(c.tile_cache_mb, 300);
    assert_eq!(c.zoom_interface, Some(1.25));
    assert_eq!(c.sign.reason, "approved");
    // Never taken.
    assert_eq!(c.update_last_check, 0);
    assert_eq!(c.update_skipped, "");
    assert_eq!(c.print_printer, "");
    assert_eq!(c.scan_device, "");
    assert_eq!(c.sign.thumbprint, "");
    assert!(!c.sign.time_stamp && c.sign.time_stamp_url.is_empty());
    assert_eq!(c.preferences_window, target.preferences_window);
    // Not exported without the checkbox.
    assert!(c.recent_files.is_empty());
    assert_eq!(c.find_folder, "");
    assert_eq!(c.sign.picture, "");
}

#[test]
fn with_recent_files_they_travel() {
    let src = changed();
    let got = import(&export(&src, true), &Config::default())
        .unwrap()
        .config;
    assert_eq!(got.recent_files, src.recent_files);
    assert_eq!(got.find_folder, "C:\\docs");
    assert_eq!(got.scan_folder, "C:\\scans");
    assert_eq!(got.create_pdf_folder, "C:\\out");
    assert_eq!(got.sign.picture, "C:\\sig.png");
    // Everything else is the same as in the source, the machine data aside.
    let expected = without_machine_data(src.clone(), &Config::default());
    let mut expected = expected;
    expected.preferences_window = Default::default();
    assert_eq!(got, expected);
}

#[test]
fn the_file_holds_no_machine_data() {
    let text = export(&changed(), true);
    for secret in [
        "ABCDEF",
        "12345",
        "9.9.9",
        "HP",
        "WIA",
        "preferences_window",
    ] {
        assert!(!text.contains(secret), "{secret}");
    }
    assert!(text.contains("\"program\": \"MMPdfEdit\""));
}

/// A new window setting must be named `*_window`, or it would travel with the settings.
#[test]
fn every_window_geometry_field_follows_the_naming_rule() {
    let Value::Object(m) = serde_json::to_value(Config::default()).unwrap() else {
        panic!()
    };
    for (key, value) in &m {
        if let Value::Object(o) = value
            && o.len() == 2
            && o.contains_key("pos")
            && o.contains_key("size")
        {
            assert!(
                key.ends_with("_window"),
                "{key} looks like a window geometry"
            );
        }
    }
    assert!(m.keys().filter(|k| k.ends_with("_window")).count() > 20);
}

#[test]
fn a_value_of_a_wrong_type_is_skipped_and_the_rest_is_taken() {
    let text = json!({"program": "MMPdfEdit", "kind": "settings", "settings": {
        "theme": "dark", "tile_cache_mb": "many", "undo_budget_mb": 99, "future_option": 1,
        "sign": { "reason": "r", "visible": "yes", "unknown": 1 }
    }})
    .to_string();
    let mut cur = Config::default();
    cur.tile_cache_mb = 321;
    cur.sign.visible = false;
    let got = import(&text, &cur).unwrap();
    assert_eq!(got.config.theme, "dark");
    assert_eq!(got.config.undo_budget_mb, 99);
    assert_eq!(got.config.tile_cache_mb, 321);
    // The `sign` group as a whole had one bad member: skipped, and nothing else was reset.
    assert_eq!(got.skipped, 2);
    assert_eq!(got.applied, 2);
}

#[test]
fn missing_fields_keep_the_current_value() {
    let text = json!({"program": "MMPdfEdit", "kind": "settings", "settings": {"theme": "light"}})
        .to_string();
    let mut cur = Config::default();
    cur.tile_cache_mb = 777;
    cur.preferences_window.pos = Some([1.0, 2.0]);
    let got = import(&text, &cur).unwrap().config;
    assert_eq!(got.theme, "light");
    assert_eq!(got.tile_cache_mb, 777);
    assert_eq!(got.preferences_window.pos, Some([1.0, 2.0]));
}

#[test]
fn a_file_cannot_set_what_never_travels() {
    let text = json!({"program": "MMPdfEdit", "kind": "settings", "settings": {
        "update_skipped": "1.0", "preferences_window": {"pos": [5.0, 5.0]},
        "sign": {"thumbprint": "EVIL", "time_stamp": true, "time_stamp_url": "http://evil.test/"}, "theme": "dark"
    }})
    .to_string();
    let got = import(&text, &Config::default()).unwrap();
    assert_eq!(got.config.update_skipped, "");
    assert_eq!(got.config.preferences_window.pos, None);
    assert_eq!(got.config.sign, Default::default());
    assert_eq!(got.skipped, 0);
}

#[test]
fn a_bare_config_json_is_accepted_without_the_paths() {
    let mut c = changed();
    c.theme = "dark".into();
    let text = serde_json::to_string_pretty(&c).unwrap();
    let got = import(&text, &Config::default()).unwrap().config;
    assert_eq!(got.theme, "dark");
    assert_eq!(got.tile_cache_mb, 300);
    assert!(got.recent_files.is_empty());
    assert_eq!(got.find_folder, "");
    assert_eq!(got.update_skipped, "");
    assert_eq!(got.sign.thumbprint, "");
    assert_eq!(got.preferences_window, Default::default());
}

#[test]
fn foreign_broken_and_huge_files_are_refused() {
    let cur = Config::default();
    assert_eq!(import("not json", &cur).unwrap_err(), ImportError::NotJson);
    assert_eq!(import("[1,2]", &cur).unwrap_err(), ImportError::NotJson);
    assert_eq!(import("{}", &cur).unwrap_err(), ImportError::Foreign);
    assert_eq!(
        import(r#"{"theme":"dark"}"#, &cur).unwrap_err(),
        ImportError::Foreign
    );
    let other = json!({"program": "RusTrace", "kind": "settings", "settings": {}}).to_string();
    assert_eq!(import(&other, &cur).unwrap_err(), ImportError::Foreign);
    let kind = json!({"program": "MMPdfEdit", "kind": "log", "settings": {}}).to_string();
    assert_eq!(import(&kind, &cur).unwrap_err(), ImportError::Foreign);
    let huge = format!("{{\"x\":\"{}\"}}", "a".repeat(MAX_SIZE as usize));
    assert_eq!(import(&huge, &cur).unwrap_err(), ImportError::TooLarge);
}

#[test]
fn hostile_numbers_are_brought_into_range() {
    let text = json!({"program": "MMPdfEdit", "kind": "settings", "settings": {
        "tile_cache_mb": 4_000_000_000u64, "snapshot_dpi": 0, "zoom_percent": 1e30,
        "loupe_zoom": -5.0, "undo_budget_mb": 4_000_000_000u64, "max_recent_files": 1_000_000,
        "zoom_interface": 1e30
    }})
    .to_string();
    let c = import(&text, &Config::default()).unwrap().config;
    assert_eq!(c.tile_cache_mb, 2048);
    assert_eq!(c.snapshot_dpi, 30);
    assert_eq!(c.zoom_percent, crate::view::ZOOM_MAX);
    assert_eq!(c.loupe_zoom, 1.0);
    assert_eq!(c.undo_budget_mb, 16_384);
    assert_eq!(c.max_recent_files, crate::config::MAX_RECENT_FILES_LIMIT);
    assert_eq!(c.zoom_interface, Some(4.0));
}

#[test]
fn non_finite_numbers_get_the_default() {
    let mut c = Config::default();
    c.zoom_percent = f32::NAN;
    c.loupe_zoom = f32::INFINITY;
    c.zoom_pane = Some(f32::NAN);
    sanitize(&mut c);
    assert_eq!(c.zoom_percent, Config::default().zoom_percent);
    assert_eq!(c.loupe_zoom, Config::default().loupe_zoom);
    assert_eq!(c.zoom_pane, None);
}

#[test]
fn files_are_written_and_read_with_a_limit() {
    let dir = std::env::temp_dir().join(format!("mmpdfedit-settings-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(FILE_NAME);
    write_atomic(&path, &export(&changed(), false)).unwrap();
    let text = read_limited(&path).unwrap().unwrap();
    assert!(import(&text, &Config::default()).is_ok());
    let big = dir.join("big.json");
    std::fs::write(&big, vec![b' '; MAX_SIZE as usize + 10]).unwrap();
    assert_eq!(
        read_limited(&big).unwrap().unwrap_err(),
        ImportError::TooLarge
    );
    let _ = std::fs::remove_dir_all(&dir);
}
