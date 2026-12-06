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
use std::hash::{BuildHasher, Hasher};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use serde::{Deserialize, Serialize};

const FILE_NAME: &str = "instance.json";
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
    received: Receiver<Vec<PathBuf>>,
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
    pub fn poll(&self) -> Vec<Vec<PathBuf>> {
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
    tx: Sender<Vec<PathBuf>>,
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
        if tx.send(request.paths).is_err() {
            return; // the window is gone
        }
        wake();
        let _ = stream.write_all(b"ok\n");
    }
}

/// Hands the paths to the running instance. `true` = it answered "ok" (the caller ends);
/// `false` = nobody answered, start normally.
pub fn forward(dir: &Path, paths: &[PathBuf]) -> bool {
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
fn allow_foreground(pid: u32) {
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
fn allow_foreground(_pid: u32) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mmpdfedit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn wait_for(server: &Server) -> Vec<Vec<PathBuf>> {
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
            &[PathBuf::from("a.pdf"), PathBuf::from("b.pdf")]
        ));
        let got = wait_for(&server);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].len(), 2);
        assert!(got[0][0].is_absolute() && got[0][0].ends_with("a.pdf"));
        // Nothing but "bring to front".
        assert!(forward(&dir, &[]));
        assert_eq!(wait_for(&server), vec![Vec::<PathBuf>::new()]);
        drop(server);
        assert!(
            !dir.join(FILE_NAME).exists(),
            "the file goes with the server"
        );
        assert!(!forward(&dir, &[]), "nobody listens any more");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stale_file_and_wrong_token_are_not_an_answer() {
        let dir = temp_dir("inst-stale");
        assert!(!forward(&dir, &[]), "no file");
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
        assert!(!forward(&dir, &[]), "stale port");
        // A live server but a file with another token: refused, no "ok".
        let server = Server::start(&dir, || {}).unwrap();
        let mut info: InstanceFile =
            serde_json::from_str(&std::fs::read_to_string(dir.join(FILE_NAME)).unwrap()).unwrap();
        info.token = "wrong".into();
        std::fs::write(dir.join(FILE_NAME), serde_json::to_string(&info).unwrap()).unwrap();
        assert!(!forward(&dir, &[PathBuf::from("a.pdf")]));
        assert!(wait_for(&server).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
