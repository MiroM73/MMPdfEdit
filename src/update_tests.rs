use super::*;

/// The meaning of a failed check: transient ones keep the raw code in the text and are not
/// counted as a check; only 5xx links to GitHub's status page.
#[test]
fn check_errors_from_http() {
    use crate::http::{HttpError, Limits};
    let status = |code, limits| CheckError::from_http(&HttpError::Status { code, limits });
    let e = status(503, Limits::default());
    assert!(e.message.contains("HTTP 503"), "{}", e.message);
    assert!(e.message.contains("GitHub"), "{}", e.message);
    assert!(e.transient && e.server);
    let reset = chrono::Local::now().timestamp() + 600;
    let limits = Limits {
        rate_remaining: Some(0),
        rate_reset: Some(reset),
        ..Limits::default()
    };
    let e = status(403, limits);
    let time = chrono::DateTime::from_timestamp(reset, 0)
        .unwrap()
        .with_timezone(&chrono::Local)
        .format("%H:%M")
        .to_string();
    assert!(e.message.contains("HTTP 403"), "{}", e.message);
    assert!(e.message.contains(&time), "{}", e.message);
    assert!(e.transient && !e.server);
    let e = CheckError::from_http(&HttpError::Network {
        code: 12002,
        text: "WinHttpSendRequest: the request timed out (12002)".into(),
    });
    assert!(e.message.contains("timed out (12002)"), "{}", e.message);
    assert!(e.transient && !e.server);
    let e = status(404, Limits::default());
    assert_eq!(e.message, "HTTP 404");
    assert!(!e.transient && !e.server);
    assert!(!CheckError::from("no published release").transient);
}

#[test]
fn versions() {
    assert_eq!(parse_version("v0.7.0"), Some([0, 7, 0]));
    assert_eq!(parse_version("1.2"), Some([1, 2, 0]));
    assert_eq!(parse_version("0.7.0-beta"), Some([0, 7, 0]));
    assert_eq!(parse_version("x"), None);
    assert_eq!(parse_version("1.2.3.4"), None);
    assert!(is_newer("v0.10.0", "0.9.5"));
    assert!(is_newer("0.6.2", "0.6.1"));
    assert!(!is_newer("v0.6.1", "0.6.1"));
    assert!(!is_newer("0.5.9", "0.6.0"));
    assert!(!is_newer("garbage", "0.6.0"));
}

#[test]
fn api_url() {
    assert_eq!(
        releases_url("https://github.com/MiroM73/MMPdfEdit").as_deref(),
        Some("https://api.github.com/repos/MiroM73/MMPdfEdit/releases?per_page=100")
    );
    assert_eq!(releases_url("https://example.com/a/b"), None);
}

fn release_json(tag: &str, extra: &str) -> String {
    format!(
        r#"{{"tag_name":"{tag}","html_url":"https://g/{tag}","body":"notes {tag}",
            "published_at":"2026-10-2{}T10:00:00Z"{extra}}}"#,
        tag.len() % 10
    )
}

#[test]
fn releases_list_from_github_json() {
    let list = [
        release_json("v0.7.0", ""),
        release_json("v0.9.0", r#","draft":true"#),
        release_json("v0.8.1-beta", r#","prerelease":true"#),
        release_json("v0.10.0", r#","draft":false,"prerelease":false"#),
        release_json("nightly", ""),
        release_json("v0.8.0", ""),
    ]
    .join(",");
    let all = parse_releases(&format!("[{list}]")).unwrap();
    let versions: Vec<&str> = all.iter().map(|r| r.version.as_str()).collect();
    // Drafts, pre-releases and tags that are no version left out; newest first.
    assert_eq!(versions, ["0.10.0", "0.8.0", "0.7.0"]);
    assert_eq!(all[0].date, "2026-10-27");
    assert_eq!(all[0].notes, "notes v0.10.0");
    assert!(parse_releases("[]").unwrap().is_empty());
    assert!(parse_releases(r#"{"message":"API rate limit exceeded"}"#).is_err());
    // Without a date.
    let r = parse_release(r#"{"tag_name":"v1.0.0","html_url":"h"}"#).unwrap();
    assert_eq!(r.date, "");
}

#[test]
fn missed_versions() {
    let tags = ["v0.5.0", "v0.6.0", "v0.6.1", "v0.7.0", "v0.8.0"];
    let list: Vec<String> = tags.iter().map(|t| release_json(t, "")).collect();
    let all = parse_releases(&format!("[{}]", list.join(","))).unwrap();
    let versions =
        |rs: &[Release]| -> Vec<String> { rs.iter().map(|r| r.version.clone()).collect() };
    assert_eq!(
        versions(&missed_releases(&all, "0.5.0")),
        ["0.8.0", "0.7.0", "0.6.1", "0.6.0"]
    );
    assert_eq!(
        versions(&missed_releases(&all, "0.6.1")),
        ["0.8.0", "0.7.0"]
    );
    // Equal to the latest or newer (a local build): nothing missed.
    assert!(missed_releases(&all, "0.8.0").is_empty());
    assert!(missed_releases(&all, "0.9.0").is_empty());

    let u = Updates::new(&all, "0.6.0").unwrap();
    assert_eq!(u.latest.version, "0.8.0");
    assert!(u.is_newer());
    assert_eq!(u.missed.len(), 3);
    let u = Updates::new(&all, "0.8.0").unwrap();
    assert_eq!(u.latest.version, "0.8.0");
    assert!(!u.is_newer());
    assert_eq!(Updates::new(&[], "0.8.0"), None);
}

#[test]
fn release_from_github_json() {
    let json = r###"{"tag_name":"v0.7.0","html_url":"https://github.com/o/r/releases/tag/v0.7.0",
            "body":"## What's new\r\n* x","assets":[
            {"name":"MMPdfEdit-v0.7.0-windows-x64.exe","browser_download_url":"https://d/exe"},
            {"name":"MMPdfEdit-v0.7.0-windows-x64.zip.sha256","browser_download_url":"https://d/sha"},
            {"name":"MMPdfEdit-v0.7.0-windows-x64.zip","browser_download_url":"https://d/zip"}]}"###;
    let r = parse_release(json).unwrap();
    assert_eq!(r.version, "0.7.0");
    assert_eq!(r.notes, "## What's new\n* x");
    assert_eq!(r.zip.unwrap().url, "https://d/zip");
    assert_eq!(r.sha256.unwrap().url, "https://d/sha");

    let bare = r#"{"tag_name":"v1.0.0","html_url":"h","body":null}"#;
    let r = parse_release(bare).unwrap();
    assert!(r.zip.is_none() && r.sha256.is_none() && r.notes.is_empty());
    assert!(parse_release(r#"{"tag_name":"latest","html_url":"h"}"#).is_err());
}

#[test]
fn notes_as_plain_lines() {
    let notes = "## What's new\n* **Splash** – shown at `start` (#11)\n  - detail\n\nFull text";
    assert_eq!(
        plain_notes(notes),
        vec![
            (true, "What's new".to_owned()),
            (false, "• Splash – shown at start (#11)".to_owned()),
            (false, "    • detail".to_owned()),
            (false, "Full text".to_owned()),
        ]
    );
}

#[test]
fn sha256_files() {
    let h = "a".repeat(64);
    assert_eq!(
        parse_sha256_file(&format!("{h}  MMPdfEdit.zip\n"), "mmpdfedit.zip"),
        Some(h.clone())
    );
    assert_eq!(
        parse_sha256_file(&format!("{h} *MMPdfEdit.zip"), "MMPdfEdit.zip"),
        Some(h.clone())
    );
    assert_eq!(parse_sha256_file(&h.to_uppercase(), "x"), Some(h.clone()));
    assert_eq!(
        parse_sha256_file(&format!("{h}  other.zip"), "MMPdfEdit.zip"),
        None
    );
    assert_eq!(
        parse_sha256_file("abc  MMPdfEdit.zip", "MMPdfEdit.zip"),
        None
    );
    assert_eq!(
        sha256_hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

/// A ZIP archive (central directory included) with the given entries; `deflate` compresses.
fn make_zip(entries: &[(&str, &[u8])], deflate: bool) -> Vec<u8> {
    use std::io::Write;
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let packed = if deflate {
            let mut e = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
            e.write_all(data).unwrap();
            e.finish().unwrap()
        } else {
            data.to_vec()
        };
        let method: u16 = if deflate { 8 } else { 0 };
        let crc = crc32fast::hash(data);
        let offset = out.len() as u32;
        out.extend_from_slice(&[0x50, 0x4B, 0x03, 0x04, 20, 0, 0, 0]);
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(packed.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&packed);

        central.extend_from_slice(&[0x50, 0x4B, 0x01, 0x02, 20, 0, 20, 0, 0, 0]);
        central.extend_from_slice(&method.to_le_bytes());
        central.extend_from_slice(&[0; 4]);
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(packed.len() as u32).to_le_bytes());
        central.extend_from_slice(&(data.len() as u32).to_le_bytes());
        central.extend_from_slice(&(name.len() as u16).to_le_bytes());
        central.extend_from_slice(&[0; 12]);
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let cd_offset = out.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&[0x50, 0x4B, 0x05, 0x06, 0, 0, 0, 0]);
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[test]
fn unzip_stored_and_deflated() {
    let text = b"key = value\n".repeat(50);
    for deflate in [false, true] {
        let zip = make_zip(
            &[("MMPdfEdit/", b""), ("MMPdfEdit/lang/en.lang", &text)],
            deflate,
        );
        let files = unzip(&zip).unwrap();
        assert_eq!(
            files,
            vec![("MMPdfEdit/lang/en.lang".to_owned(), text.clone())]
        );
    }
    let mut broken = make_zip(&[("a.txt", b"hello")], false);
    let i = broken.windows(5).position(|w| w == b"hello").unwrap();
    broken[i] = b'j';
    assert!(unzip(&broken).unwrap_err().contains("checksum"));
    assert!(unzip(&make_zip(&[("../evil.exe", b"x")], false)).is_err());
    assert!(unzip(b"not a zip").is_err());
}

/// A program folder with an old program in it, and the files of a new release.
fn installation(name: &str) -> (PathBuf, PathBuf, Vec<(String, Vec<u8>)>) {
    let dir = std::env::temp_dir().join(format!("mmpdfedit-install-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let exe = dir.join("mmpdfedit.exe");
    std::fs::write(&exe, b"old exe").unwrap();
    std::fs::write(dir.join("pdfium.dll"), b"old dll").unwrap();
    std::fs::write(dir.join("own.txt"), b"own").unwrap();
    let file = |n: &str, d: &[u8]| (format!("MMPdfEdit/{n}"), d.to_vec());
    let files = vec![
        file("mmpdfedit.exe", b"new exe"),
        file("pdfium.dll", b"new dll"),
        file("lang/en.lang", b"en"),
        file("licenses/third/x.txt", b"x"),
        file("LICENSE", b"lic"),
    ];
    (dir, exe, files)
}

#[test]
fn install_replaces_the_program_the_library_and_the_files() {
    let (dir, exe, files) = installation("ok");
    let read = |n: &str| std::fs::read(dir.join(n)).unwrap();
    assert!(install(files, &exe).unwrap().is_empty());
    assert_eq!(read("mmpdfedit.exe"), b"new exe");
    assert_eq!(read("pdfium.dll"), b"new dll");
    assert_eq!(read("lang/en.lang"), b"en");
    assert_eq!(read("licenses/third/x.txt"), b"x");
    assert_eq!(read("own.txt"), b"own");
    // The old pair is kept aside until a later start removes it; nothing else counts.
    std::fs::write(dir.join("pdfium.dll.old-notes"), b"mine").unwrap();
    let mut old = old_files(&exe);
    old.sort();
    assert_eq!(old.len(), 2, "{old:?}");
    assert!(!dir.join("mmpdfedit.exe.new").exists());
    // An archive without the library changes nothing.
    let err = install(
        vec![("MMPdfEdit/mmpdfedit.exe".to_owned(), b"x".to_vec())],
        &exe,
    )
    .unwrap_err();
    assert!(err.contains("pdfium.dll"), "{err}");
    assert_eq!(read("mmpdfedit.exe"), b"new exe");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// An installed copy keeps the list of what updates wrote, for the uninstaller; a zip copy does not.
#[test]
fn an_installed_copy_records_the_written_files() {
    let (dir, exe, files) = installation("zip");
    install(files, &exe).unwrap();
    assert!(!dir.join(UPDATE_FILES).exists());
    std::fs::remove_dir_all(&dir).unwrap();

    let (dir, exe, mut files) = installation("setup");
    std::fs::write(dir.join("unins000.dat"), b"").unwrap();
    install(files.clone(), &exe).unwrap();
    files.push(("MMPdfEdit/lang/de.lang".to_owned(), b"de".to_vec()));
    install(files, &exe).unwrap();
    let list = std::fs::read_to_string(dir.join(UPDATE_FILES)).unwrap();
    let list: Vec<&str> = list.lines().collect();
    assert_eq!(
        list,
        [
            "LICENSE",
            "lang\\de.lang",
            "lang\\en.lang",
            "licenses\\third\\x.txt"
        ]
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A folder that cannot be written is told before anything is downloaded.
#[test]
fn a_folder_without_write_access_is_refused_before_the_download() {
    let release = parse_release(&release_json("v9.0.0", "")).unwrap();
    let missing = std::env::temp_dir()
        .join(format!("mmpdfedit-no-folder-{}", std::process::id()))
        .join("mmpdfedit.exe");
    let progress = Progress::default();
    let err = download_and_install(&release, &missing, &progress).unwrap_err();
    assert_eq!(err, check_writable(missing.parent().unwrap()).unwrap_err());
    assert_eq!(progress.received.load(Ordering::Relaxed), 0);
}

/// The library cannot be moved: the program, already swapped, is put back.
#[test]
#[cfg(windows)]
fn a_failed_swap_changes_neither_the_program_nor_the_library() {
    use std::os::windows::fs::OpenOptionsExt;
    let (dir, exe, files) = installation("locked");
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(dir.join("pdfium.dll"))
        .unwrap();
    assert!(install(files, &exe).is_err());
    drop(lock);
    assert_eq!(std::fs::read(&exe).unwrap(), b"old exe");
    assert_eq!(std::fs::read(dir.join("pdfium.dll")).unwrap(), b"old dll");
    assert!(old_files(&exe).is_empty());
    assert!(!dir.join("mmpdfedit.exe.new").exists());
    assert!(!dir.join("pdfium.dll.new").exists());
    assert!(!dir.join("LICENSE").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The archive `scripts/package.ps1` made, read and installed into a temporary folder:
/// `cargo test packaged_archive -- --ignored` after packaging.
#[test]
#[ignore]
fn packaged_archive_installs() {
    let dist = Path::new(env!("CARGO_MANIFEST_DIR")).join("dist");
    let name = format!("MMPdfEdit-v{}-windows-x64.zip", env!("CARGO_PKG_VERSION"));
    let data = std::fs::read(dist.join(&name)).unwrap();
    let sums = std::fs::read_to_string(dist.join(format!("{name}.sha256"))).unwrap();
    assert_eq!(parse_sha256_file(&sums, &name), Some(sha256_hex(&data)));
    let (dir, exe, _) = installation("packaged");
    assert!(install(unzip(&data).unwrap(), &exe).unwrap().is_empty());
    for file in [
        "pdfium.dll",
        "lang/sk.lang",
        "LICENSE",
        "THIRD-PARTY-NOTICES.txt",
        "licenses/icons-LICENSE.txt",
        "licenses/Rust-crates.txt",
        "licenses/font-UFL.txt",
    ] {
        assert!(dir.join(file).is_file(), "{file}");
    }
    assert!(std::fs::metadata(&exe).unwrap().len() > 1_000_000);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The real check over the network: `cargo test fetch_latest_release -- --ignored --nocapture`.
#[test]
#[ignore]
#[cfg(windows)]
fn fetch_latest_release() {
    match fetch_updates().unwrap() {
        Some(u) => println!("latest: {} {}", u.latest.version, u.latest.page),
        None => println!("no release published yet"),
    }
}

/// Cancel clicked when the download is already complete: nothing is installed. (The `file:` URLs
/// of a debug build, which have no Cancel of their own.)
#[test]
#[cfg(debug_assertions)]
fn a_cancel_before_the_installation_installs_nothing() {
    let (dir, exe, _) = installation("cancelled");
    let zip = make_zip(
        &[
            ("MMPdfEdit/mmpdfedit.exe", b"new program"),
            ("MMPdfEdit/pdfium.dll", b"new library"),
        ],
        true,
    );
    let name = "MMPdfEdit-v9.0.0-windows-x64.zip";
    let file = |file: &str, content: &[u8]| {
        let path = dir.join(file);
        std::fs::write(&path, content).unwrap();
        Some(Asset {
            name: file.to_owned(),
            url: format!("file:{}", path.display()),
        })
    };
    let release = Release {
        version: "9.0.0".into(),
        date: String::new(),
        notes: String::new(),
        page: String::new(),
        sha256: file(
            &format!("{name}.sha256"),
            format!("{}  {name}\n", sha256_hex(&zip)).as_bytes(),
        ),
        zip: file(name, &zip),
    };
    let before = std::fs::read(&exe).unwrap();
    let progress = Progress::default();
    progress.cancel.store(true, Ordering::Relaxed);
    let result = download_and_install(&release, &exe, &progress);
    assert_eq!(result, Err("cancelled".to_owned()));
    assert_eq!(std::fs::read(&exe).unwrap(), before);
    assert!(!with_suffix(&exe, ".new").exists());
    // Without the Cancel the same release is installed.
    progress.cancel.store(false, Ordering::Relaxed);
    download_and_install(&release, &exe, &progress).unwrap();
    assert_eq!(std::fs::read(&exe).unwrap(), b"new program");
    let _ = std::fs::remove_dir_all(&dir);
}
