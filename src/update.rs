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
    progress: impl FnMut(u64, Option<u64>) -> bool,
) -> Result<Vec<u8>, crate::http::HttpError> {
    #[cfg(debug_assertions)]
    if let Some(path) = url.strip_prefix("file:") {
        return std::fs::read(path).map_err(|e| crate::http::HttpError::Other(e.to_string()));
    }
    crate::http::get(url, accept, progress)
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
        || get(&url, "application/vnd.github+json", |n, _| n < 16 << 20),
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
/// Returns warnings about files that could not be replaced (the program itself was).
pub fn download_and_install(
    release: &Release,
    exe: &Path,
    progress: &Progress,
) -> Result<Vec<String>, String> {
    let zip = release
        .zip
        .as_ref()
        .ok_or("the release has no Windows ZIP archive")?;
    let sha = release
        .sha256
        .as_ref()
        .ok_or("the release has no checksum file")?;
    let sha_text = get(&sha.url, "application/octet-stream", |n, _| n < 1 << 20)?;
    let expected = parse_sha256_file(&String::from_utf8_lossy(&sha_text), &zip.name)
        .ok_or("the checksum file could not be read")?;
    let data = get(&zip.url, "application/octet-stream", |n, total| {
        progress.received.store(n, Ordering::Relaxed);
        progress.total.store(total.unwrap_or(0), Ordering::Relaxed);
        n <= MAX_DOWNLOAD && !progress.cancel.load(Ordering::Relaxed)
    })?;
    if sha256_hex(&data) != expected {
        return Err(format!("{}: checksum mismatch", zip.name));
    }
    install(unzip(&data)?, exe)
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

    // Write access first, so that nothing is changed when the folder is read-only (e.g. Program
    // Files).
    let probe = dir.join(".mmpdfedit-update-probe");
    std::fs::write(&probe, b"")
        .map_err(|e| format!("no write access to {}: {e}", dir.display()))?;
    let _ = std::fs::remove_file(&probe);

    swap(&[(exe.to_owned(), new_exe), (dir.join(PDFIUM), new_dll)])?;

    let mut warnings = Vec::new();
    for (name, data) in &files {
        if name.eq_ignore_ascii_case(EXE_IN_ZIP) || name.eq_ignore_ascii_case(PDFIUM) {
            continue;
        }
        let path = dir.join(name);
        let res = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|_| std::fs::write(&path, data));
        if let Err(e) = res {
            warnings.push(format!("{}: {e}", path.display()));
        }
    }
    Ok(warnings)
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
mod tests {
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
                let mut e =
                    flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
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
        let dir =
            std::env::temp_dir().join(format!("mmpdfedit-install-{name}-{}", std::process::id()));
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
}
