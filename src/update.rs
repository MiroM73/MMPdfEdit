//! New versions (#42, taken from MMPdfEdit): the published GitHub releases newer than this program,
//! download of the ZIP (checked against the `.sha256` file published next to it), installation
//! over the running program and the restart.
//!
//! Installing on Windows: neither the running `mmpdfedit.exe` nor the loaded `pdfium.dll` can be
//! overwritten, but both can be renamed. The two must match (the exe is built against one PDFium
//! API), so they are swapped together or not at all: the new ones are written next to them
//! (`.new`), the old ones renamed to `.old-<pid>` (deleted by a later start, `cleanup_old`) and the
//! new ones take their names; any failure puts both back. The language files, licences and notices
//! of the archive are then written; other files in the folder are left alone.

use crate::t;
use serde::Deserialize;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// The release archive this program installs from (`MMPdfEdit-v<version>-windows-x64.zip`,
/// `scripts/package.ps1`). Installed copies rely on these names.
const ZIP_PREFIX: &str = "MMPdfEdit-";
const ZIP_SUFFIX: &str = "-windows-x64.zip";
/// Upper limit for downloads (the ZIP has a few MB).
const MAX_DOWNLOAD: u64 = 200 << 20;

#[derive(Clone, Debug, PartialEq)]
pub struct Asset {
    pub name: String,
    pub url: String,
}

/// A published release.
#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    /// Version without the leading "v", e.g. "0.7.0".
    pub version: String,
    /// Publication date "YYYY-MM-DD" (empty when unknown).
    pub date: String,
    /// Release notes (Markdown as written on GitHub).
    pub notes: String,
    /// Web page of the release.
    pub page: String,
    pub zip: Option<Asset>,
    pub sha256: Option<Asset>,
}

/// `major.minor.patch` of "v0.7.0" / "0.7.0" (a suffix like "-beta" is ignored).
pub fn parse_version(s: &str) -> Option<[u64; 3]> {
    let s = s.trim().trim_start_matches(['v', 'V']);
    let s = s.split(['-', '+']).next()?;
    let mut parts = s.split('.').map(|p| p.parse::<u64>().ok());
    let v = [
        parts.next()??,
        parts.next()??,
        parts.next().unwrap_or(Some(0))?,
    ];
    parts.next().is_none().then_some(v)
}

/// `latest` is a higher version than `current`.
pub fn is_newer(latest: &str, current: &str) -> bool {
    match (parse_version(latest), parse_version(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

/// The version this program compares with: its own, unless `MMPDFEDIT_UPDATE_AS_VERSION` pretends
/// an older one (for testing the update).
pub fn current_version() -> String {
    std::env::var("MMPDFEDIT_UPDATE_AS_VERSION")
        .unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_owned())
}

/// GitHub API URL of the releases (newest first, up to 100) of a `https://github.com/owner/repo`
/// project.
pub fn releases_url(repository: &str) -> Option<String> {
    let rest = repository
        .trim_end_matches('/')
        .strip_prefix("https://github.com/")?;
    let mut it = rest.split('/');
    let (owner, repo) = (it.next()?, it.next()?);
    (it.next().is_none() && !owner.is_empty() && !repo.is_empty())
        .then(|| format!("https://api.github.com/repos/{owner}/{repo}/releases?per_page=100"))
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
    html_url: String,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

impl GhRelease {
    fn into_release(self) -> Result<Release, String> {
        if parse_version(&self.tag_name).is_none() {
            return Err(format!("unexpected version {}", self.tag_name));
        }
        let asset = |pred: &dyn Fn(&str) -> bool| {
            self.assets.iter().find(|a| pred(&a.name)).map(|a| Asset {
                name: a.name.clone(),
                url: a.browser_download_url.clone(),
            })
        };
        let zip = asset(&|n: &str| n.starts_with(ZIP_PREFIX) && n.ends_with(ZIP_SUFFIX));
        let sha256 = zip
            .as_ref()
            .and_then(|z| asset(&|n: &str| n.eq_ignore_ascii_case(&format!("{}.sha256", z.name))));
        Ok(Release {
            version: self.tag_name.trim_start_matches(['v', 'V']).to_owned(),
            date: self
                .published_at
                .and_then(|d| d.get(..10).map(str::to_owned))
                .unwrap_or_default(),
            notes: self.body.unwrap_or_default().replace("\r\n", "\n"),
            page: self.html_url,
            zip,
            sha256,
        })
    }
}

/// Reads one release from the GitHub API answer (`releases/latest`; the program reads the list).
#[cfg(test)]
pub fn parse_release(json: &str) -> Result<Release, String> {
    serde_json::from_str::<GhRelease>(json)
        .map_err(|e| e.to_string())?
        .into_release()
}

/// Reads the list of releases from the GitHub API answer: drafts, pre-releases and tags that are
/// not a version are left out; newest version first.
pub fn parse_releases(json: &str) -> Result<Vec<Release>, String> {
    let list: Vec<GhRelease> = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let mut releases: Vec<Release> = list
        .into_iter()
        .filter(|r| !r.draft && !r.prerelease)
        .filter_map(|r| r.into_release().ok())
        .collect();
    releases.sort_by_key(|r| std::cmp::Reverse(parse_version(&r.version)));
    Ok(releases)
}

/// The releases newer than `current` (the ones the user has missed), newest first.
pub fn missed_releases(all: &[Release], current: &str) -> Vec<Release> {
    let mut missed: Vec<Release> = all
        .iter()
        .filter(|r| is_newer(&r.version, current))
        .cloned()
        .collect();
    missed.sort_by_key(|r| std::cmp::Reverse(parse_version(&r.version)));
    missed
}

/// Result of a check: the latest release (installed from) and the missed ones.
#[derive(Clone, Debug, PartialEq)]
pub struct Updates {
    pub latest: Release,
    /// Releases newer than this program, newest first (empty = up to date).
    pub missed: Vec<Release>,
}

impl Updates {
    /// `None` when there is no published release at all.
    pub fn new(all: &[Release], current: &str) -> Option<Self> {
        let latest = all
            .iter()
            .max_by_key(|r| parse_version(&r.version))?
            .clone();
        Some(Self {
            latest,
            missed: missed_releases(all, current),
        })
    }

    pub fn is_newer(&self) -> bool {
        !self.missed.is_empty()
    }
}

/// Release notes (GitHub Markdown) as plain lines for the window: (is a heading, text).
/// Headings lose their "#", list items get "•", bold / code marks are removed, empty lines dropped.
pub fn plain_notes(notes: &str) -> Vec<(bool, String)> {
    notes
        .lines()
        .filter_map(|line| {
            let line = line.trim_end().replace("**", "").replace('`', "");
            let trimmed = line.trim_start();
            if trimmed.is_empty() {
                None
            } else if trimmed.starts_with('#') {
                Some((true, trimmed.trim_start_matches('#').trim().to_owned()))
            } else if let Some(item) = trimmed
                .strip_prefix("* ")
                .or_else(|| trimmed.strip_prefix("- "))
            {
                let indent = "    ".repeat((line.len() - trimmed.len()) / 2);
                Some((false, format!("{indent}• {item}")))
            } else {
                Some((false, trimmed.to_owned()))
            }
        })
        .collect()
}

/// `http::get`; a debug build also reads `file:<path>` URLs, so the whole update can be tried with
/// a locally built archive (see `docs/architecture.md`).
fn get(
    url: &str,
    accept: &str,
    going: impl Fn() -> bool,
    progress: impl FnMut(u64, Option<u64>) -> bool,
) -> Result<Vec<u8>, crate::http::HttpError> {
    #[cfg(debug_assertions)]
    if let Some(path) = url.strip_prefix("file:") {
        return std::fs::read(path).map_err(|e| crate::http::HttpError::Other(e.to_string()));
    }
    crate::http::get(url, accept, going, progress)
}

/// Asks GitHub for the published releases and compares them with this program (blocking - call it
/// in a background thread). `None` = nothing was released yet. A transient failure (GitHub
/// unavailable, rate limit, timeout) is retried first (`http::retry`).
pub fn fetch_updates() -> Result<Option<Updates>, CheckError> {
    // `MMPDFEDIT_UPDATE_URL` replaces the GitHub URL, for testing.
    let url = std::env::var("MMPDFEDIT_UPDATE_URL")
        .ok()
        .filter(|u| !u.is_empty())
        .or_else(|| releases_url(env!("CARGO_PKG_REPOSITORY")))
        .ok_or("no GitHub repository")?;
    let body = crate::http::retry(
        // (The check has no Cancel button.)
        || {
            let accept = "application/vnd.github+json";
            get(&url, accept, || true, |n, _| n < 16 << 20)
        },
        std::thread::sleep,
    )
    .map_err(|e| CheckError::from_http(&e))?;
    let all = parse_releases(&String::from_utf8_lossy(&body))?;
    Ok(Updates::new(&all, &current_version()))
}

/// Why the update check failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckError {
    /// The translated text for the user, with the raw code (e.g. "HTTP 503") in it.
    pub message: String,
    /// A passing problem of GitHub or the network: an automatic check that failed this way is
    /// not counted as done, so it is tried again at the next start.
    pub transient: bool,
    /// GitHub itself failed (HTTP 5xx): the Updates window links to its status page.
    pub server: bool,
}

/// GitHub's status page, shown when GitHub answers with HTTP 5xx.
pub const GITHUB_STATUS_URL: &str = "https://www.githubstatus.com";

impl CheckError {
    /// The meaning of an HTTP failure; `rate_reset` is shown as the local time.
    pub fn from_http(e: &crate::http::HttpError) -> Self {
        use crate::http::{ErrorKind, HttpError};
        let error = e.to_string();
        let (message, transient) = match e.kind() {
            ErrorKind::ServerUnavailable => (t!("update.err.unavailable", error = error), true),
            ErrorKind::RateLimited => {
                let reset = match e {
                    HttpError::Status { limits, .. } => limits.rate_reset,
                    _ => None,
                };
                let time = reset
                    .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
                    .map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string());
                let message = match time {
                    Some(time) => t!("update.err.rate_limited_until", error = error, time = time),
                    None => t!("update.err.rate_limited", error = error),
                };
                (message, true)
            }
            ErrorKind::Network => (t!("update.err.network", error = error), true),
            ErrorKind::NotFound | ErrorKind::Other => (error, false),
        };
        CheckError {
            message,
            transient,
            server: e.kind() == ErrorKind::ServerUnavailable,
        }
    }
}

impl From<String> for CheckError {
    fn from(message: String) -> Self {
        CheckError {
            message,
            transient: false,
            server: false,
        }
    }
}

impl From<&str> for CheckError {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

impl std::fmt::Display for CheckError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// The checksum for `name` from a `sha256sum`-style file ("<hex>  <name>", or only the hex).
pub fn parse_sha256_file(text: &str, name: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let mut it = line.split_whitespace();
        let hash = it.next()?;
        let file = it.next().map(|f| f.trim_start_matches('*'));
        let ok = hash.len() == 64
            && hash.chars().all(|c| c.is_ascii_hexdigit())
            && file.is_none_or(|f| f.eq_ignore_ascii_case(name));
        ok.then(|| hash.to_ascii_lowercase())
    })
}

pub fn sha256_hex(data: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn u16_at(b: &[u8], i: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?) as usize)
}

fn u32_at(b: &[u8], i: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?) as usize)
}

/// The files of a ZIP archive (stored or deflated; directories skipped), CRC-checked.
/// Names use "/" and must stay inside the target folder (no absolute paths, no "..").
pub fn unzip(data: &[u8]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let bad = || "damaged ZIP archive".to_owned();
    // End of central directory: the last "PK\x05\x06" (followed by up to 64 KB of comment).
    let from = data.len().saturating_sub(22 + 0xFFFF);
    let eocd = (from..data.len().saturating_sub(21))
        .rev()
        .find(|&i| data[i..i + 4] == [0x50, 0x4B, 0x05, 0x06])
        .ok_or_else(bad)?;
    let count = u16_at(data, eocd + 10).ok_or_else(bad)?;
    let mut pos = u32_at(data, eocd + 16).ok_or_else(bad)?;
    let mut files = Vec::new();
    for _ in 0..count {
        if data.get(pos..pos + 4) != Some(&[0x50, 0x4B, 0x01, 0x02]) {
            return Err(bad());
        }
        let method = u16_at(data, pos + 10).ok_or_else(bad)?;
        let crc = u32_at(data, pos + 16).ok_or_else(bad)? as u32;
        let packed = u32_at(data, pos + 20).ok_or_else(bad)?;
        let size = u32_at(data, pos + 24).ok_or_else(bad)?;
        let name_len = u16_at(data, pos + 28).ok_or_else(bad)?;
        let extra_len = u16_at(data, pos + 30).ok_or_else(bad)?;
        let comment_len = u16_at(data, pos + 32).ok_or_else(bad)?;
        let local = u32_at(data, pos + 42).ok_or_else(bad)?;
        let name = data.get(pos + 46..pos + 46 + name_len).ok_or_else(bad)?;
        let name = String::from_utf8_lossy(name).replace('\\', "/");
        pos += 46 + name_len + extra_len + comment_len;
        if name.ends_with('/') {
            continue;
        }
        if name.starts_with('/') || name.contains(':') || name.split('/').any(|p| p == "..") {
            return Err(format!("unsafe path in the archive: {name}"));
        }
        if data.get(local..local + 4) != Some(&[0x50, 0x4B, 0x03, 0x04]) {
            return Err(bad());
        }
        let start = local
            + 30
            + u16_at(data, local + 26).ok_or_else(bad)?
            + u16_at(data, local + 28).ok_or_else(bad)?;
        let raw = data.get(start..start + packed).ok_or_else(bad)?;
        let content = match method {
            0 => raw.to_vec(),
            8 => {
                let mut out = Vec::with_capacity(size);
                flate2::read::DeflateDecoder::new(raw)
                    .read_to_end(&mut out)
                    .map_err(|e| format!("{name}: {e}"))?;
                out
            }
            m => return Err(format!("{name}: unsupported compression method {m}")),
        };
        if content.len() != size || crc32fast::hash(&content) != crc {
            return Err(format!("{name}: checksum mismatch"));
        }
        files.push((name, content));
    }
    Ok(files)
}

/// Download / installation progress shared with the UI.
#[derive(Default)]
pub struct Progress {
    pub received: AtomicU64,
    /// 0 = unknown.
    pub total: AtomicU64,
    pub cancel: AtomicBool,
}

/// Downloads the release ZIP, checks it and installs it over the program at `exe`.
/// `progress.cancel` ends it until the installation starts, which is not interrupted.
/// Returns warnings about files that could not be replaced (the program itself was).
pub fn download_and_install(
    release: &Release,
    exe: &Path,
    progress: &Progress,
) -> Result<Vec<String>, String> {
    // Before the download: a folder without write access is told at once.
    check_writable(exe.parent().ok_or("unknown program folder")?)?;
    let zip = release
        .zip
        .as_ref()
        .ok_or("the release has no Windows ZIP archive")?;
    let sha = release
        .sha256
        .as_ref()
        .ok_or("the release has no checksum file")?;
    let going = || !progress.cancel.load(Ordering::Relaxed);
    let accept = "application/octet-stream";
    let sha_text = get(&sha.url, accept, going, |n, _| n < 1 << 20)?;
    let expected = parse_sha256_file(&String::from_utf8_lossy(&sha_text), &zip.name)
        .ok_or("the checksum file could not be read")?;
    let data = get(&zip.url, accept, going, |n, total| {
        progress.received.store(n, Ordering::Relaxed);
        progress.total.store(total.unwrap_or(0), Ordering::Relaxed);
        n <= MAX_DOWNLOAD
    })?;
    if sha256_hex(&data) != expected {
        return Err(format!("{}: checksum mismatch", zip.name));
    }
    let files = unzip(&data)?;
    // A Cancel clicked while the last block came must not install.
    if !going() {
        return Err("cancelled".into());
    }
    install(files, exe)
}

/// Archive files relative to the program folder: the common top folder ("MMPdfEdit/") removed.
fn strip_top_folder(files: Vec<(String, Vec<u8>)>) -> Vec<(String, Vec<u8>)> {
    let top = files
        .first()
        .and_then(|(n, _)| n.split_once('/'))
        .map(|(t, _)| format!("{t}/"));
    match top {
        Some(top) if files.iter().all(|(n, _)| n.starts_with(&top)) => files
            .into_iter()
            .map(|(n, d)| (n[top.len()..].to_owned(), d))
            .collect(),
        _ => files,
    }
}

/// The library next to the exe that is replaced together with it.
const PDFIUM: &str = "pdfium.dll";
/// The name of the program in the archive (the installed one may have been renamed).
const EXE_IN_ZIP: &str = "mmpdfedit.exe";

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

/// Puts the new files in place of the old ones, all or none. `files` = (target, new content).
fn swap(files: &[(PathBuf, &[u8])]) -> Result<(), String> {
    let fail = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    let new = |target: &Path| with_suffix(target, ".new");
    // All of the new content on disk first: a full disk changes nothing.
    for (target, data) in files {
        if let Err(e) = std::fs::write(new(target), data) {
            for (t, _) in files {
                let _ = std::fs::remove_file(new(t));
            }
            return Err(fail(target, e));
        }
    }
    // (target, where the old file went)
    let mut done: Vec<(&Path, Option<PathBuf>)> = Vec::new();
    let mut result = Ok(());
    for (target, _) in files {
        // A name of its own: an older `.old` file may still be in use by another window.
        let old = with_suffix(target, &format!(".old-{}", std::process::id()));
        let _ = std::fs::remove_file(&old);
        let moved = if target.exists() {
            if let Err(e) = std::fs::rename(target, &old) {
                result = Err(fail(target, e));
                break;
            }
            Some(old)
        } else {
            None
        };
        done.push((target, moved));
        if let Err(e) = std::fs::rename(new(target), target) {
            result = Err(fail(target, e));
            break;
        }
    }
    if result.is_err() {
        for (target, old) in done.into_iter().rev() {
            match old {
                Some(old) => {
                    let _ = std::fs::remove_file(target);
                    let _ = std::fs::rename(old, target);
                }
                None => {
                    let _ = std::fs::remove_file(target);
                }
            }
        }
        for (target, _) in files {
            let _ = std::fs::remove_file(new(target));
        }
    }
    result
}

/// Puts the files of the archive into the program folder; `mmpdfedit.exe` replaces `exe`. Returns
/// warnings about the other files that could not be written.
pub fn install(files: Vec<(String, Vec<u8>)>, exe: &Path) -> Result<Vec<String>, String> {
    let files = strip_top_folder(files);
    let dir = exe.parent().ok_or("unknown program folder")?;
    let program = |name: &str| {
        files
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, d)| d.as_slice())
            .ok_or_else(|| format!("{name} is missing in the archive"))
    };
    let (new_exe, new_dll) = (program(EXE_IN_ZIP)?, program(PDFIUM)?);

    // Write access first, so that nothing is changed when the folder is read-only.
    check_writable(dir)?;

    swap(&[(exe.to_owned(), new_exe), (dir.join(PDFIUM), new_dll)])?;

    let mut warnings = Vec::new();
    let mut written = Vec::new();
    for (name, data) in &files {
        if name.eq_ignore_ascii_case(EXE_IN_ZIP) || name.eq_ignore_ascii_case(PDFIUM) {
            continue;
        }
        let path = dir.join(name);
        let res = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|_| std::fs::write(&path, data));
        match res {
            Ok(()) => written.push(name.replace('/', "\\")),
            Err(e) => warnings.push(format!("{}: {e}", path.display())),
        }
    }
    if let Err(e) = record_files(dir, &written) {
        warnings.push(format!("{}: {e}", dir.join(UPDATE_FILES).display()));
    }
    Ok(warnings)
}

/// A file can be created in the program folder (e.g. not under Program Files).
fn check_writable(dir: &Path) -> Result<(), String> {
    let probe = dir.join(".mmpdfedit-update-probe");
    std::fs::write(&probe, b"")
        .map_err(|e| t!("update.err.no_write", dir = dir.display(), error = e))?;
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

/// The list of the files updates have written into an installed copy, which the uninstaller
/// removes too (`installer\mmpdfedit.iss` reads it): setup knows only the files it installed, and
/// the user's own files in the folder must stay.
const UPDATE_FILES: &str = "update-files.txt";

/// Adds `names` (relative to `dir`) to [`UPDATE_FILES`]; only next to an uninstaller of Inno Setup.
fn record_files(dir: &Path, names: &[String]) -> std::io::Result<()> {
    let installed = std::fs::read_dir(dir)?.filter_map(Result::ok).any(|e| {
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        name.starts_with("unins") && name.ends_with(".dat")
    });
    if !installed {
        return Ok(());
    }
    let path = dir.join(UPDATE_FILES);
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    let all: std::collections::BTreeSet<&str> = old
        .lines()
        .chain(names.iter().map(String::as_str))
        .filter(|l| !l.is_empty())
        .collect();
    let text: String = all.iter().map(|l| format!("{l}\r\n")).collect();
    std::fs::write(path, text)
}

/// The files an earlier update renamed out of the way, next to `exe`.
fn old_files(exe: &Path) -> Vec<PathBuf> {
    let (Some(dir), Some(name)) = (exe.parent(), exe.file_name()) else {
        return Vec::new();
    };
    let prefixes = [
        format!("{}.old-", name.to_string_lossy()),
        format!("{PDFIUM}.old-"),
    ];
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            prefixes.iter().any(|p| {
                name.strip_prefix(p.as_str())
                    .is_some_and(|pid| !pid.is_empty() && pid.bytes().all(|b| b.is_ascii_digit()))
            })
        })
        .map(|e| e.path())
        .collect()
}

/// Deletes what an update left behind (in the background: the old program may still be closing).
/// A file still used by another window stays for a later start.
pub fn cleanup_old() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let _ = std::thread::Builder::new()
        .name("mmpdfedit-cleanup".into())
        .spawn(move || {
            for _ in 0..20 {
                let mut left = false;
                for old in old_files(&exe) {
                    left |= std::fs::remove_file(old).is_err();
                }
                if !left {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
        });
}

/// Command line option of the restarted program: the process to wait for.
///
/// **Interface between versions:** the installed (old) version starts the new one with
/// `--after-update <pid> -- [files]`. Every later version must keep accepting exactly that.
pub const AFTER_UPDATE_ARG: &str = "--after-update";

/// Starts the installed program; the caller then closes this one. `files` are opened by the new
/// window (empty when the session file brings the tabs back).
pub fn restart(exe: &Path, files: &[PathBuf]) -> Result<(), String> {
    std::process::Command::new(exe)
        .arg(AFTER_UPDATE_ARG)
        .arg(std::process::id().to_string())
        .arg("--")
        .args(files)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("{}: {e}", exe.display()))
}

/// Waits (at most 15 s) until the process `pid` ended. The restarted program must not start
/// before the old one is gone: it would hand its files to the closing window and end, and the old
/// one still has to write the settings and the session.
#[cfg(windows)]
pub fn wait_for_exit(pid: u32) {
    use std::ffi::c_void;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut c_void;
        fn WaitForSingleObject(handle: *mut c_void, milliseconds: u32) -> u32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }
    const SYNCHRONIZE: u32 = 0x0010_0000;
    // SAFETY: plain calls with values; the handle is checked for null and closed once.
    unsafe {
        let process = OpenProcess(SYNCHRONIZE, 0, pid);
        // Null: it has ended already.
        if !process.is_null() {
            WaitForSingleObject(process, 15_000);
            CloseHandle(process);
        }
    }
}

#[cfg(not(windows))]
pub fn wait_for_exit(_pid: u32) {}

#[cfg(test)]
#[path = "update_tests.rs"]
mod tests;
