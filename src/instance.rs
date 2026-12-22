//! One running program: opening a PDF while MM PdfEdit is already running hands the file to the
//! running window (it opens as a new tab) and the new process ends.
//!
//! The running instance listens on a loopback TCP port and writes `instance.json` (port, a random
//! token, its process id) into the settings folder. A new process reads the file, connects, sends
//! the token and the paths and **waits for the answer "ok"**; without it (no file, stale file, the
//! port belongs to another program, timeout) it starts its own window, so a file is never lost.
//! TCP on 127.0.0.1 (not a named pipe) works between a normal and an elevated process and builds
//! on every system. The token in a file of the user's own folder keeps other users out.

use std::collections::hash_map::RandomState;
use std::fs::{File, TryLockError};
use std::hash::{BuildHasher, Hasher};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

const FILE_NAME: &str = "instance.json";
const LOCK_NAME: &str = "instance.lock";
/// How long a process that is not the owner keeps trying to reach it (the owner may still be
/// starting: Explorer starts one process per selected file at almost the same moment).
const OWNER_WAIT: Duration = Duration::from_secs(5);
/// The lock of the owning process, held until it ends (the system releases it, also after a crash).
static LOCK: OnceLock<File> = OnceLock::new();
/// How long a new process waits for the running one to answer.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(3);
/// The longest request accepted (bytes).
const MAX_REQUEST: u64 = 256 * 1024;

#[derive(Serialize, Deserialize)]
struct InstanceFile {
    port: u16,
    token: String,
    pid: u32,
}

#[derive(Serialize, Deserialize)]
struct Request {
    token: String,
    paths: Vec<PathBuf>,
    /// `--page N` (1-based) for the first path; old versions send none.
    #[serde(default)]
    page: Option<usize>,
}

/// What another process handed over: the files and the page of the first one to show.
#[derive(Debug, PartialEq, Eq)]
pub struct Handover {
    pub paths: Vec<PathBuf>,
    pub page: Option<usize>,
}

/// What this process is.
#[derive(Debug, PartialEq, Eq)]
pub enum Role {
    /// The first process: it listens for the others (`Server::start`) and owns the session.
    Owner,
    /// The files were handed to the running window: end.
    Forwarded,
    /// The owner did not answer in time: a window of its own, without listener and session, so no
    /// file is lost.
    Standalone,
}

/// Takes the lock of the owner, or hands the files to the owner. Several processes starting at the
/// same moment cannot all become owners: only one gets the lock, the others wait for its listener.
pub fn claim(dir: &Path, files: &[PathBuf], page: Option<usize>) -> Role {
    claim_within(dir, files, page, OWNER_WAIT)
}

fn claim_within(dir: &Path, files: &[PathBuf], page: Option<usize>, wait: Duration) -> Role {
    match try_lock(dir) {
        Ok(Some(lock)) => {
            let _ = LOCK.set(lock);
            return Role::Owner;
        }
        Ok(None) => {}
        // No locking on this file system: the old way, a live instance answers or we are first.
        Err(_) => {
            return if forward(dir, files, page) {
                Role::Forwarded
            } else {
                Role::Owner
            };
        }
    }
    let start = Instant::now();
    loop {
        if forward(dir, files, page) {
            return Role::Forwarded;
        }
        if start.elapsed() >= wait {
            return Role::Standalone;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// `Ok(Some(file))` = the lock is ours, `Ok(None)` = another process holds it.
fn try_lock(dir: &Path) -> std::io::Result<Option<File>> {
    std::fs::create_dir_all(dir)?;
    let file = File::options()
        .create(true)
        .write(true)
        .truncate(false)
        .open(dir.join(LOCK_NAME))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

/// Whether this process won the lock (`claim` returned `Owner`).
pub fn is_owner() -> bool {
    LOCK.get().is_some()
}

fn random_token() -> String {
    let mut out = String::new();
    for _ in 0..2 {
        // RandomState is seeded randomly by the system for every instance.
        let mut h = RandomState::new().build_hasher();
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos()),
        );
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

/// The listening side, owned by the running window.
pub struct Server {
    received: Receiver<Handover>,
    file: PathBuf,
    token: String,
}

impl Server {
    /// Starts listening; `wake` is called whenever paths arrived (to repaint the window).
    /// `None` when the port or the file cannot be created (then there is no single instance).
    pub fn start(dir: &Path, wake: impl Fn() + Send + 'static) -> Option<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).ok()?;
        let port = listener.local_addr().ok()?.port();
        let token = random_token();
        std::fs::create_dir_all(dir).ok()?;
        let file = dir.join(FILE_NAME);
        let info = InstanceFile {
            port,
            token: token.clone(),
            pid: std::process::id(),
        };
        std::fs::write(&file, serde_json::to_string(&info).ok()?).ok()?;
        let (tx, received) = channel();
        let expected = token.clone();
        std::thread::Builder::new()
            .name("instance-listener".into())
            .spawn(move || serve(listener, expected, tx, wake))
            .ok()?;
        Some(Self {
            received,
            file,
            token,
        })
    }

    /// The paths other processes handed over since the last call (an empty list inside means
    /// "just bring the window to the front").
    pub fn poll(&self) -> Vec<Handover> {
        self.received.try_iter().collect()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // Remove the file only when it is still ours.
        let ours = std::fs::read_to_string(&self.file)
            .ok()
            .and_then(|t| serde_json::from_str::<InstanceFile>(&t).ok())
            .is_some_and(|i| i.token == self.token);
        if ours {
            let _ = std::fs::remove_file(&self.file);
        }
    }
}

fn serve(
    listener: TcpListener,
    token: String,
    tx: Sender<Handover>,
    wake: impl Fn() + Send + 'static,
) {
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else { continue };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let mut line = String::new();
        let read = BufReader::new((&stream).take(MAX_REQUEST)).read_line(&mut line);
        let Ok(request) = serde_json::from_str::<Request>(&line) else {
            continue;
        };
        if read.is_err() || request.token != token {
            continue;
        }
        let handover = Handover {
            paths: request.paths,
            page: request.page,
        };
        if tx.send(handover).is_err() {
            return; // the window is gone
        }
        wake();
        let _ = stream.write_all(b"ok\n");
    }
}

/// Hands the paths to the running instance. `true` = it answered "ok" (the caller ends);
/// `false` = nobody answered, start normally.
pub fn forward(dir: &Path, paths: &[PathBuf], page: Option<usize>) -> bool {
    let Some(info) = std::fs::read_to_string(dir.join(FILE_NAME))
        .ok()
        .and_then(|t| serde_json::from_str::<InstanceFile>(&t).ok())
    else {
        return false;
    };
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, info.port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(500)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(ANSWER_TIMEOUT));
    // Let the running window come to the front (Windows only allows it from the process that
    // received the last input, i.e. this one).
    allow_foreground(info.pid);
    let request = Request {
        token: info.token,
        paths: paths
            .iter()
            .map(|p| std::path::absolute(p).unwrap_or_else(|_| p.clone()))
            .collect(),
        page,
    };
    let Ok(mut text) = serde_json::to_string(&request) else {
        return false;
    };
    text.push('\n');
    if stream.write_all(text.as_bytes()).is_err() {
        return false;
    }
    let mut answer = String::new();
    BufReader::new(&stream).read_line(&mut answer).is_ok() && answer.trim() == "ok"
}

#[cfg(windows)]
pub(crate) fn allow_foreground(pid: u32) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn AllowSetForegroundWindow(process_id: u32) -> i32;
    }
    // SAFETY: a plain Win32 call with a process id; failure is harmless (no focus change).
    unsafe {
        AllowSetForegroundWindow(pid);
    }
}

#[cfg(not(windows))]
pub(crate) fn allow_foreground(_pid: u32) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mmpdfedit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn wait_for(server: &Server) -> Vec<Handover> {
        for _ in 0..100 {
            let got = server.poll();
            if !got.is_empty() {
                return got;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Vec::new()
    }

    #[test]
    fn paths_reach_the_running_instance_and_are_acknowledged() {
        let dir = temp_dir("inst-ok");
        let server = Server::start(&dir, || {}).unwrap();
        assert!(forward(
            &dir,
            &[PathBuf::from("a.pdf"), PathBuf::from("b.pdf")],
            Some(7)
        ));
        let got = wait_for(&server);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].paths.len(), 2);
        assert!(got[0].paths[0].is_absolute() && got[0].paths[0].ends_with("a.pdf"));
        assert_eq!(got[0].page, Some(7), "--page travels with the files");
        // Nothing but "bring to front".
        assert!(forward(&dir, &[], None));
        assert_eq!(
            wait_for(&server),
            vec![Handover {
                paths: Vec::new(),
                page: None
            }]
        );
        drop(server);
        assert!(
            !dir.join(FILE_NAME).exists(),
            "the file goes with the server"
        );
        assert!(!forward(&dir, &[], None), "nobody listens any more");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_one_process_gets_the_lock() {
        let dir = temp_dir("inst-lock");
        let first = try_lock(&dir).unwrap();
        assert!(first.is_some());
        assert!(
            try_lock(&dir).unwrap().is_none(),
            "second handle must not get it"
        );
        drop(first);
        assert!(
            try_lock(&dir).unwrap().is_some(),
            "free again after the owner is gone"
        );
        // A process that is not the owner and finds nobody answering ends up standalone.
        let held = try_lock(&dir).unwrap();
        let role = claim_within(&dir, &[], None, Duration::from_millis(300));
        assert_eq!(role, Role::Standalone);
        drop(held);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stale_file_and_wrong_token_are_not_an_answer() {
        let dir = temp_dir("inst-stale");
        assert!(!forward(&dir, &[], None), "no file");
        // A file that names a port nobody listens on.
        let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let stale = InstanceFile {
            port,
            token: "x".into(),
            pid: 1,
        };
        std::fs::write(dir.join(FILE_NAME), serde_json::to_string(&stale).unwrap()).unwrap();
        assert!(!forward(&dir, &[], None), "stale port");
        // A live server but a file with another token: refused, no "ok".
        let server = Server::start(&dir, || {}).unwrap();
        let mut info: InstanceFile =
            serde_json::from_str(&std::fs::read_to_string(dir.join(FILE_NAME)).unwrap()).unwrap();
        info.token = "wrong".into();
        std::fs::write(dir.join(FILE_NAME), serde_json::to_string(&info).unwrap()).unwrap();
        assert!(!forward(&dir, &[PathBuf::from("a.pdf")], None));
        assert!(wait_for(&server).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
