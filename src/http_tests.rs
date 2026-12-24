//! The GET of the updates (#232) against servers on this computer that exist for the test only:
//! a redirect, cancelling a stalled download, the limits of the answer. [`get`] takes https only,
//! so the tests call [`fetch`], which it is made of, with plain http.

use std::io::{ErrorKind as Io, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::Instant;

use super::*;

/// No step of a server or of a test waits longer than this.
const LIMIT: Duration = Duration::from_secs(10);
/// A cancelled request has to end within this (about 100 ms; generous for a busy computer and far
/// below the 30 s after which WinHTTP gives up by itself).
const SOON: Duration = Duration::from_secs(5);

/// A server for one connection.
struct Server {
    port: u16,
    /// The head of the request, sent when it was read.
    head: Receiver<String>,
    /// Sent after `answer`: whether the client closed the connection within [`LIMIT`].
    closed: Receiver<bool>,
}

/// Reads one request, writes `answer` and then keeps the connection open until the client ends it.
/// `close`: the server closes it itself right after the answer.
fn serve(answer: Vec<u8>, close: bool) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (send_head, head) = channel();
    let (send_closed, closed) = channel();
    std::thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        stream.set_read_timeout(Some(LIMIT)).unwrap();
        let Some(request) = read_head(&mut stream) else {
            return;
        };
        let _ = send_head.send(request);
        // (The client may be gone before the whole answer is written.)
        let _ = stream.write_all(&answer);
        if close {
            return;
        }
        let mut block = [0; 512];
        let ended = loop {
            match stream.read(&mut block) {
                Ok(0) => break true,
                Ok(_) => {}
                Err(e) => break !matches!(e.kind(), Io::TimedOut | Io::WouldBlock),
            }
        };
        let _ = send_closed.send(ended);
    });
    Server { port, head, closed }
}

fn read_head(stream: &mut TcpStream) -> Option<String> {
    let mut data = Vec::new();
    let mut block = [0; 4096];
    while !data.windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut block) {
            Ok(0) | Err(_) => return None,
            Ok(n) => data.extend_from_slice(&block[..n]),
        }
    }
    String::from_utf8(data).ok()
}

/// An answer with `status` and `headers` (each with its line end).
fn answer(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
    let head = format!("HTTP/1.1 {status}\r\n{headers}Connection: close\r\n\r\n");
    [head.as_bytes(), body].concat()
}

/// [`fetch`] of `http://127.0.0.1:<port>/file` on this thread; WinHTTP must let go of everything.
fn fetch_from(
    port: u16,
    going: impl Fn() -> bool,
    progress: impl FnMut(u64, Option<u64>) -> bool,
) -> Result<Vec<u8>, HttpError> {
    let call = Call {
        secure: false,
        host: "127.0.0.1",
        port,
        path: "/file",
        headers: "Accept: application/x-test\r\n",
        body: None,
    };
    let answer = fetch(&call, going, progress);
    let (made, _) = contexts();
    assert!(made > 0);
    assert!(until(|| contexts().1 == 0), "a context stays: {answer:?}");
    answer
}

/// Waits until `done`, at most [`LIMIT`].
fn until(done: impl Fn() -> bool) -> bool {
    let end = Instant::now() + LIMIT;
    while !done() {
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}

#[test]
fn a_redirect_is_followed() {
    let second = serve(answer("200 OK", "Content-Length: 5\r\n", b"there"), false);
    let location = format!(
        "Location: http://127.0.0.1:{}/other\r\nContent-Length: 0\r\n",
        second.port
    );
    let first = serve(answer("302 Found", &location, b""), true);
    let mut seen = Vec::new();
    let body = fetch_from(
        first.port,
        || true,
        |n, total| {
            seen.push((n, total));
            true
        },
    );
    assert_eq!(body, Ok(b"there".to_vec()));
    // The length is the one of the second answer.
    assert_eq!(seen.last(), Some(&(5, Some(5))), "{seen:?}");
    assert!(
        first
            .head
            .recv_timeout(LIMIT)
            .unwrap()
            .starts_with("GET /file HTTP/1.1\r\n")
    );
    let head = second.head.recv_timeout(LIMIT).unwrap();
    assert!(head.starts_with("GET /other HTTP/1.1\r\n"), "{head}");
    assert!(head.contains("Accept: application/x-test\r\n"), "{head}");
}

/// Fetches from `server`, whose answer stalls, and cancels from another thread once `stalled`.
fn cancel_when(server: Server, stalled: impl Fn(u64) -> bool + Send) {
    let Server { port, head, closed } = server;
    let cancel = AtomicBool::new(false);
    let received = AtomicU64::new(0);
    let (result, cancelled_at) = std::thread::scope(|scope| {
        let (cancel, received) = (&cancel, &received);
        let user = scope.spawn(move || {
            head.recv_timeout(LIMIT).unwrap();
            let came = until(|| stalled(received.load(Ordering::Relaxed)));
            // Well into the wait.
            std::thread::sleep(Duration::from_millis(300));
            let at = Instant::now();
            cancel.store(true, Ordering::Relaxed);
            assert!(came, "the part of the answer did not arrive");
            at
        });
        let result = fetch_from(
            port,
            || !cancel.load(Ordering::Relaxed),
            |n, _| {
                received.store(n, Ordering::Relaxed);
                true
            },
        );
        let returned = Instant::now();
        let at = user.join().unwrap();
        (result, returned.saturating_duration_since(at))
    });
    assert_eq!(result, Err(HttpError::Other("cancelled".into())));
    println!("cancelled in {cancelled_at:?}");
    assert!(cancelled_at < SOON, "{cancelled_at:?}");
    assert_eq!(closed.recv_timeout(LIMIT), Ok(true), "connection");
}

#[test]
fn a_stalled_download_is_cancelled() {
    let server = serve(
        answer("200 OK", "Content-Length: 1000\r\n", b"0123456789"),
        false,
    );
    cancel_when(server, |received| received == 10);
}

#[test]
fn a_server_that_never_answers_is_cancelled() {
    let server = serve(Vec::new(), false);
    cancel_when(server, |_| true);
}

#[test]
fn an_unwanted_download_is_not_sent() {
    let server = serve(Vec::new(), false);
    let result = fetch_from(server.port, || false, |_, _| true);
    assert_eq!(result, Err(HttpError::Other("cancelled".into())));
    assert!(server.head.try_recv().is_err(), "the server was asked");
}

#[test]
fn a_too_large_answer_is_refused() {
    let limit = |n: u64, total: Option<u64>| n.max(total.unwrap_or(0)) <= 100;
    let too_large = Err(HttpError::Other("cancelled".into()));
    // Said so by its length: refused before the body.
    let server = serve(answer("200 OK", "Content-Length: 101\r\n", b""), false);
    assert_eq!(fetch_from(server.port, || true, limit), too_large);
    assert_eq!(server.closed.recv_timeout(LIMIT), Ok(true));
    // Without a length: refused when too much has come.
    let server = serve(answer("200 OK", "", &[7; 101]), false);
    assert_eq!(fetch_from(server.port, || true, limit), too_large);
    assert_eq!(server.closed.recv_timeout(LIMIT), Ok(true));
    // Up to the limit it is read.
    let server = serve(answer("200 OK", "", &[7; 100]), true);
    assert_eq!(fetch_from(server.port, || true, limit), Ok(vec![7; 100]));
}

#[test]
fn a_refusal_brings_its_limits() {
    let refused = |status: &str, headers: &str| {
        let headers = format!("{headers}Content-Length: 0\r\n");
        let server = serve(answer(status, &headers, b""), true);
        fetch_from(server.port, || true, |_, _| true).unwrap_err()
    };
    let limits = Limits {
        retry_after: Some(7),
        rate_remaining: Some(0),
        rate_reset: Some(1_794_150_000),
    };
    let headers = "Retry-After: 7\r\nX-RateLimit-Remaining: 0\r\nX-RateLimit-Reset: 1794150000\r\n";
    assert_eq!(
        refused("503 Busy", headers),
        HttpError::Status { code: 503, limits }
    );
    assert_eq!(
        refused("404 Not Found", ""),
        HttpError::Status {
            code: 404,
            limits: Limits::default()
        }
    );
}
