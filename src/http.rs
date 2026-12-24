//! Minimal HTTPS GET for the update check (#42, taken from MMPdfEdit) and the POST to a time stamp server
//! the user has entered (#173): WinHTTP through raw FFI on Windows, so the
//! system proxy settings and certificate store are used and no TLS library is compiled in.
//! Failures are typed ([`HttpError`]) and transient ones retried ([`retry`]).
//! Redirects of a GET (GitHub release downloads go to another host) are followed by WinHTTP, those of the
//! POST are not: no other server than the entered one is contacted.

// The pure helpers are only called by the Windows code (and tested on every platform).
#![cfg_attr(not(windows), allow(dead_code))]

use std::time::Duration;

/// Downloads `url` (https only). `progress(received, total)` is called after every block;
/// returning `false` cancels the download. `going` is asked while the server is waited for (about
/// every 100 ms) and after every block; `false` = not wanted any more, so a stalled download ends
/// at once too.
#[cfg(windows)]
pub fn get(
    url: &str,
    accept: &str,
    going: impl Fn() -> bool,
    progress: impl FnMut(u64, Option<u64>) -> bool,
) -> Result<Vec<u8>, HttpError> {
    let (host, path) =
        split_url(url).ok_or_else(|| HttpError::Other(format!("unsupported URL {url}")))?;
    let call = Call {
        secure: true,
        host,
        port: 443,
        path,
        headers: &format!("Accept: {accept}\r\n"),
        body: None,
    };
    fetch(&call, going, progress)
}

/// [`get`] of a prepared request (the tests use it with a plain http server of their own).
#[cfg(windows)]
fn fetch(
    call: &Call,
    going: impl Fn() -> bool,
    mut progress: impl FnMut(u64, Option<u64>) -> bool,
) -> Result<Vec<u8>, HttpError> {
    let cancelled = || HttpError::Other("cancelled".into());
    imp::send(
        call,
        || going().then_some(()).ok_or_else(cancelled),
        |received, total| {
            // (`progress` first: it is told of every block, also of the last one before a cancel.)
            let wanted = progress(received, total) && going();
            wanted.then_some(()).ok_or_else(cancelled)
        },
    )
}

#[cfg(not(windows))]
pub fn get(
    _url: &str,
    _accept: &str,
    _going: impl Fn() -> bool,
    _progress: impl FnMut(u64, Option<u64>) -> bool,
) -> Result<Vec<u8>, HttpError> {
    Err(HttpError::Other("not supported on this platform".into()))
}

/// The largest answer of a time stamp server that is read (real ones have about 6 KB).
const MAX_TIME_STAMP: u64 = 1 << 20;

/// Sends a time stamp request (RFC 3161, 3.4) and gives the body of the answer. For this purpose only:
/// plain http is allowed because the answer is signed, and nothing but the request is sent (no
/// cookies, no log-on to the server, no redirect to another one). The type the server gives its answer is
/// not looked at; the caller checks what is in it. `going` is asked again and again, whatever the server
/// does; its error ends the request at once and is returned.
#[cfg(windows)]
pub fn post_time_stamp(
    url: &str,
    request: &[u8],
    going: impl Fn() -> Result<(), HttpError>,
) -> Result<Vec<u8>, HttpError> {
    let to =
        time_stamp_url(url).ok_or_else(|| HttpError::Other(format!("unsupported URL {url}")))?;
    let call = Call {
        secure: to.secure,
        host: to.host,
        port: to.port,
        path: &to.path,
        headers: "Content-Type: application/timestamp-query\r\n\
                  Accept: application/timestamp-reply\r\n",
        body: Some(request),
    };
    imp::send(&call, &going, |received, total| {
        if received.max(total.unwrap_or(0)) > MAX_TIME_STAMP {
            return Err(HttpError::Other("the answer is too large".into()));
        }
        going()
    })
}

/// The parts of the address of a time stamp server.
#[derive(Debug, PartialEq, Eq)]
pub struct Address<'a> {
    pub secure: bool,
    pub host: &'a str,
    pub port: u16,
    /// With the query.
    pub path: String,
}

/// Reads the address of a time stamp server: http or https, a host name or an IP address, perhaps a
/// port, a path and a query. No user name (nothing but the request is sent) and no fragment.
pub fn time_stamp_url(url: &str) -> Option<Address<'_>> {
    // No spaces, no control characters, no letters that look like others.
    if !url.bytes().all(|b| b.is_ascii_graphic()) || url.contains(['#', '\\']) {
        return None;
    }
    let (scheme, rest) = url.split_once("://")?;
    let secure = match scheme.to_ascii_lowercase().as_str() {
        "https" => true,
        "http" => false,
        _ => return None,
    };
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(end);
    let path = if path.starts_with('/') {
        path.to_owned()
    } else {
        format!("/{path}")
    };
    // An IPv6 address is in brackets and has colons of its own.
    let host_end = match authority.strip_prefix('[') {
        Some(rest) => rest.find(']')? + 2,
        None => authority.find(':').unwrap_or(authority.len()),
    };
    let (host, port) = authority.split_at(host_end);
    let good = match host.strip_prefix('[') {
        Some(address) => address
            .strip_suffix(']')?
            .parse::<std::net::Ipv6Addr>()
            .is_ok(),
        None => {
            let part = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_');
            host.bytes().all(part) && host.bytes().any(|b| b.is_ascii_alphanumeric())
        }
    };
    let port = match port.strip_prefix(':') {
        Some(digits) if digits.bytes().all(|b| b.is_ascii_digit()) => {
            digits.parse().ok().filter(|&p| p != 0)?
        }
        Some(_) => return None,
        None if !port.is_empty() => return None,
        None if secure => 443,
        None => 80,
    };
    good.then_some(Address {
        secure,
        host,
        port,
        path,
    })
}

/// One request.
struct Call<'a> {
    secure: bool,
    host: &'a str,
    port: u16,
    path: &'a str,
    /// Each with its line end.
    headers: &'a str,
    /// `Some`: a POST with this body, else a GET.
    body: Option<&'a [u8]>,
}

/// The usual WinHTTP errors (Windows has no text for them in its system message table).
fn winhttp_text(code: u32) -> Option<&'static str> {
    Some(match code {
        12002 => "the request timed out",
        12007 => "the server name could not be resolved",
        12029 => "cannot connect to the server",
        12030 => "the connection was broken",
        12175 => "a secure connection could not be made",
        _ => return None,
    })
}

/// Why a request failed .
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpError {
    /// The server answered with a status other than 200.
    Status { code: u32, limits: Limits },
    /// No answer: a WinHTTP error (`code`, e.g. 12002 = timeout) with its text.
    Network { code: u32, text: String },
    /// Anything else (bad URL, cancelled, platform).
    Other(String),
}

/// The headers of a refused request that say when to come back.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Limits {
    /// `Retry-After` in seconds (the HTTP-date form is ignored).
    pub retry_after: Option<u64>,
    /// `X-RateLimit-Remaining` (GitHub).
    pub rate_remaining: Option<u64>,
    /// `X-RateLimit-Reset`: Unix time when the rate limit is reset (GitHub).
    pub rate_reset: Option<i64>,
}

impl Limits {
    /// Reads the limits through `header(name)` (pure, so it is testable without a server).
    pub fn from_headers(header: impl Fn(&str) -> Option<String>) -> Self {
        let num = |name: &str| header(name).and_then(|v| v.trim().parse::<u64>().ok());
        Limits {
            retry_after: num("Retry-After"),
            rate_remaining: num("X-RateLimit-Remaining"),
            rate_reset: num("X-RateLimit-Reset").map(|v| v as i64),
        }
    }
}

/// What a failure means for the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// HTTP 5xx: the server has a (usually passing) problem.
    ServerUnavailable,
    /// HTTP 429, or 403 with no requests left in the rate limit.
    RateLimited,
    NotFound,
    /// No answer from the server (offline, timeout, connection refused / reset).
    Network,
    Other,
}

/// The waits before the retries of a transient failure, in seconds; their count is the number
/// of retries.
const RETRY_DELAYS: [u64; 3] = [2, 5, 10];
/// The longest `Retry-After` that is honoured, in seconds.
const MAX_RETRY_AFTER: u64 = 30;

impl HttpError {
    pub fn kind(&self) -> ErrorKind {
        match self {
            HttpError::Status {
                code: 500..=599, ..
            } => ErrorKind::ServerUnavailable,
            HttpError::Status { code: 429, .. } => ErrorKind::RateLimited,
            HttpError::Status { code: 403, limits } if limits.rate_remaining == Some(0) => {
                ErrorKind::RateLimited
            }
            HttpError::Status { code: 404, .. } => ErrorKind::NotFound,
            HttpError::Network { .. } => ErrorKind::Network,
            _ => ErrorKind::Other,
        }
    }

    /// The wait before retry number `attempt` (0 = the first retry), or `None` when the request
    /// should not be repeated: only HTTP 502 / 503 / 504 and WinHTTP timeouts / broken
    /// connections (12002, 12029, 12030) are retried; never 4xx.
    pub fn retry_delay(&self, attempt: usize) -> Option<Duration> {
        let base = *RETRY_DELAYS.get(attempt)?;
        let after = match self {
            HttpError::Status {
                code: 502..=504,
                limits,
            } => limits.retry_after.unwrap_or(0).min(MAX_RETRY_AFTER),
            HttpError::Network {
                code: 12002 | 12029 | 12030,
                ..
            } => 0,
            _ => return None,
        };
        Some(Duration::from_secs(base.max(after)))
    }
}

impl std::fmt::Display for HttpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HttpError::Status { code, .. } => write!(f, "HTTP {code}"),
            HttpError::Network { text, .. } | HttpError::Other(text) => f.write_str(text),
        }
    }
}

impl From<HttpError> for String {
    fn from(e: HttpError) -> Self {
        e.to_string()
    }
}

/// Runs `op` and repeats it after `sleep(delay)` while it fails with a transient error
/// ([`HttpError::retry_delay`]); returns the first success or the last error.
pub fn retry<T>(
    mut op: impl FnMut() -> Result<T, HttpError>,
    mut sleep: impl FnMut(Duration),
) -> Result<T, HttpError> {
    let mut attempt = 0;
    loop {
        match op() {
            Err(e) => match e.retry_delay(attempt) {
                Some(delay) => {
                    sleep(delay);
                    attempt += 1;
                }
                None => return Err(e),
            },
            ok => return ok,
        }
    }
}

/// Splits `https://host/path?query` into host and path (with the query).
pub fn split_url(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    (!host.is_empty()).then_some((host, path))
}

#[cfg(all(test, windows))]
pub(crate) use imp::contexts;

#[cfg(windows)]
mod imp {
    use super::{Call, HttpError};
    use std::cell::UnsafeCell;
    use std::ffi::c_void;
    use std::sync::{Arc, Condvar, Mutex, PoisonError};
    use std::time::Duration;

    type Handle = *mut c_void;
    type Callback = unsafe extern "system" fn(Handle, usize, u32, *mut c_void, u32);

    #[link(name = "winhttp")]
    unsafe extern "system" {
        fn WinHttpOpen(
            agent: *const u16,
            access: u32,
            proxy: *const u16,
            bypass: *const u16,
            flags: u32,
        ) -> Handle;
        fn WinHttpSetOption(h: Handle, option: u32, buffer: *const c_void, len: u32) -> i32;
        fn WinHttpSetTimeouts(
            h: Handle,
            resolve: i32,
            connect: i32,
            send: i32,
            receive: i32,
        ) -> i32;
        fn WinHttpConnect(session: Handle, server: *const u16, port: u16, reserved: u32) -> Handle;
        fn WinHttpOpenRequest(
            connect: Handle,
            verb: *const u16,
            object: *const u16,
            version: *const u16,
            referrer: *const u16,
            accept_types: *const *const u16,
            flags: u32,
        ) -> Handle;
        fn WinHttpSendRequest(
            request: Handle,
            headers: *const u16,
            headers_len: u32,
            optional: *const c_void,
            optional_len: u32,
            total_len: u32,
            context: usize,
        ) -> i32;
        fn WinHttpReceiveResponse(request: Handle, reserved: *mut c_void) -> i32;
        fn WinHttpQueryHeaders(
            request: Handle,
            info_level: u32,
            name: *const u16,
            buffer: *mut c_void,
            len: *mut u32,
            index: *mut u32,
        ) -> i32;
        fn WinHttpQueryDataAvailable(request: Handle, available: *mut u32) -> i32;
        fn WinHttpReadData(
            request: Handle,
            buffer: *mut c_void,
            to_read: u32,
            read: *mut u32,
        ) -> i32;
        fn WinHttpCloseHandle(h: Handle) -> i32;
        /// Gives the previous callback (as a number, because failure is -1).
        fn WinHttpSetStatusCallback(
            h: Handle,
            callback: Option<Callback>,
            notifications: u32,
            reserved: usize,
        ) -> usize;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetLastError() -> u32;
    }

    const WINHTTP_ACCESS_TYPE_DEFAULT_PROXY: u32 = 0;
    const WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY: u32 = 4;
    const WINHTTP_FLAG_ASYNC: u32 = 0x1000_0000;
    const WINHTTP_FLAG_SECURE: u32 = 0x0080_0000;
    const WINHTTP_OPTION_CONTEXT_VALUE: u32 = 45;
    const WINHTTP_OPTION_MAX_RESPONSE_HEADER_SIZE: u32 = 91;
    const WINHTTP_OPTION_DISABLE_FEATURE: u32 = 63;
    const WINHTTP_DISABLE_COOKIES: u32 = 1;
    const WINHTTP_DISABLE_REDIRECTS: u32 = 2;
    const WINHTTP_OPTION_AUTOLOGON_POLICY: u32 = 77;
    const WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH: u32 = 2;
    const WINHTTP_AUTOLOGON_SECURITY_LEVEL_PROXY_ONLY: u32 = 3;
    const WINHTTP_QUERY_STATUS_CODE: u32 = 19;
    const WINHTTP_QUERY_CONTENT_LENGTH: u32 = 5;
    const ERROR_WINHTTP_CONNECTION_ERROR: u32 = 12030;
    const WINHTTP_QUERY_FLAG_NUMBER: u32 = 0x2000_0000;
    const WINHTTP_QUERY_FLAG_NUMBER64: u32 = 0x0800_0000;
    const WINHTTP_QUERY_CUSTOM: u32 = 65535;
    const HANDLE_CLOSING: u32 = 0x0000_0800;
    /// Created and closing: the documentation asks for both to get the second one.
    const WINHTTP_CALLBACK_FLAG_HANDLES: u32 = 0x0000_0C00;
    const HEADERS_AVAILABLE: u32 = 0x0002_0000;
    const DATA_AVAILABLE: u32 = 0x0004_0000;
    const READ_COMPLETE: u32 = 0x0008_0000;
    const REQUEST_ERROR: u32 = 0x0020_0000;
    const SENDREQUEST_COMPLETE: u32 = 0x0040_0000;
    /// What the callback is called for.
    const NOTIFICATIONS: u32 = WINHTTP_CALLBACK_FLAG_HANDLES
        | HEADERS_AVAILABLE
        | DATA_AVAILABLE
        | READ_COMPLETE
        | REQUEST_ERROR
        | SENDREQUEST_COMPLETE;
    const WINHTTP_INVALID_STATUS_CALLBACK: usize = usize::MAX;

    /// `WINHTTP_ASYNC_RESULT`.
    #[repr(C)]
    struct AsyncResult {
        function: usize,
        error: u32,
    }

    /// How often the caller is asked whether it still wants the answer.
    const STEP: Duration = Duration::from_millis(100);
    const BUFFER: usize = 64 * 1024;

    /// Closes a WinHTTP handle when dropped.
    struct Guard(Handle);

    impl Drop for Guard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: a handle returned by WinHTTP, closed once.
                unsafe { WinHttpCloseHandle(self.0) };
            }
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn network_error(what: &str, code: u32) -> HttpError {
        let text = match super::winhttp_text(code) {
            Some(d) => format!("{what}: {d} ({code})"),
            None => format!("{what}: error {code}"),
        };
        HttpError::Network { code, text }
    }

    /// The last WinHTTP / Windows error with its text.
    fn last_error(what: &str) -> HttpError {
        // SAFETY: no arguments.
        network_error(what, unsafe { GetLastError() })
    }

    fn check(ok: bool, what: &str) -> Result<(), HttpError> {
        if ok { Ok(()) } else { Err(last_error(what)) }
    }

    fn open(h: Handle, what: &str) -> Result<Guard, HttpError> {
        if h.is_null() {
            Err(last_error(what))
        } else {
            Ok(Guard(h))
        }
    }

    /// The value of the response header `name`, if present (short values only).
    fn header(request: Handle, name: &str) -> Option<String> {
        let name = wide(name);
        let mut buf = [0u16; 128];
        let mut len = (buf.len() * 2) as u32;
        // SAFETY: `name` is NUL-terminated and `buf` holds `len` bytes; WinHTTP writes the
        // length in bytes (without the terminating NUL) back into `len`.
        let ok = unsafe {
            WinHttpQueryHeaders(
                request,
                WINHTTP_QUERY_CUSTOM,
                name.as_ptr(),
                buf.as_mut_ptr().cast(),
                &mut len,
                std::ptr::null_mut(),
            )
        } != 0;
        ok.then(|| String::from_utf16_lossy(&buf[..(len as usize / 2).min(buf.len())]))
    }

    /// Switches off everything that would send more than the request, or send it elsewhere: redirects,
    /// cookies and the log-on with the account of the user (a proxy may still ask for that).
    fn only_the_request(request: Handle) -> Result<(), HttpError> {
        let set = |option: u32, value: u32| {
            // SAFETY: the options take a DWORD, which lives for the call.
            unsafe { WinHttpSetOption(request, option, (&raw const value).cast(), 4) != 0 }
        };
        let features = WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_REDIRECTS;
        let policy = WINHTTP_OPTION_AUTOLOGON_POLICY;
        check(
            // (The time limits are for each piece the server sends, so headers without an end would
            // never reach one.)
            set(WINHTTP_OPTION_MAX_RESPONSE_HEADER_SIZE, 16 * 1024)
                && set(WINHTTP_OPTION_DISABLE_FEATURE, features)
                // (Older versions of Windows do not know the first one.)
                && (set(policy, WINHTTP_AUTOLOGON_SECURITY_LEVEL_PROXY_ONLY)
                    || set(policy, WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH)),
            "WinHttpSetOption",
        )
    }

    /// Everything WinHTTP may touch while a request runs. It is asynchronous, because only then may the
    /// handle be closed while the server is waited for (#229); WinHTTP may use this for a moment longer, so
    /// it has a reference of its own ([`notify`] takes it back).
    struct Shared {
        headers: Vec<u16>,
        body: Vec<u8>,
        /// Written by WinHTTP during a read (cells: no reference to the bytes may exist then).
        buffer: Box<[UnsafeCell<u8>]>,
        /// The end of the running operation: its notification and the number that came with it.
        done: Mutex<Option<(u32, u32)>>,
        wake: Condvar,
    }

    // SAFETY: only `buffer` is not `Sync` by itself. WinHTTP writes to it between the call of
    // WinHttpReadData and its completion, the thread of the request reads it after the completion (which
    // it learns through the mutex), and nobody else uses it.
    unsafe impl Sync for Shared {}

    impl Shared {
        fn new(call: &Call) -> Arc<Self> {
            let shared = Arc::new(Shared {
                headers: wide(call.headers),
                body: call.body.unwrap_or_default().to_vec(),
                buffer: (0..BUFFER).map(|_| UnsafeCell::new(0)).collect(),
                done: Mutex::default(),
                wake: Condvar::new(),
            });
            #[cfg(test)]
            CONTEXTS.with_borrow_mut(|all| all.push(Arc::downgrade(&shared)));
            shared
        }
    }

    #[cfg(test)]
    thread_local! {
        static CONTEXTS: std::cell::RefCell<Vec<std::sync::Weak<Shared>>> = const {
            std::cell::RefCell::new(Vec::new())
        };
    }

    /// How many requests this thread has made, and how many of them WinHTTP has not let go of yet.
    #[cfg(test)]
    pub fn contexts() -> (usize, usize) {
        CONTEXTS.with_borrow(|all| {
            let kept = all.iter().filter(|c| c.strong_count() > 0).count();
            (all.len(), kept)
        })
    }

    /// Called by WinHTTP, on any thread, also on the one of the request inside a call. It only notes what
    /// happened; it must not unwind and calls nothing of WinHTTP.
    unsafe extern "system" fn notify(
        _request: Handle,
        context: usize,
        status: u32,
        info: *mut c_void,
        len: u32,
    ) {
        let shared: *const Shared = std::ptr::with_exposed_provenance(context);
        if shared.is_null() {
            return;
        }
        // SAFETY: the context is the reference given away in `Request::new`, which stays valid until
        // HANDLE_CLOSING. WinHTTP promises that this one comes once, last, and never while another
        // notification of the request is still being handled (so `shared` may be used to the end, even when
        // the thread of the request has already closed the handle). `info` points to what the documentation says for each status.
        unsafe {
            let value = match status {
                HANDLE_CLOSING => {
                    drop(Arc::from_raw(shared));
                    return;
                }
                DATA_AVAILABLE => *info.cast::<u32>(),
                READ_COMPLETE => len,
                REQUEST_ERROR => (*info.cast::<AsyncResult>()).error,
                HEADERS_AVAILABLE | SENDREQUEST_COMPLETE => 0,
                _ => return,
            };
            let shared = &*shared;
            let mut done = shared.done.lock().unwrap_or_else(PoisonError::into_inner);
            *done = Some((status, value));
            drop(done);
            shared.wake.notify_one();
        }
    }

    /// A request handle, used and closed only by the thread that made it. Closing it ends whatever runs.
    struct Request {
        handle: Guard,
        shared: Arc<Shared>,
    }

    impl Request {
        /// Gives the context to the new request handle.
        fn new(handle: Guard, shared: Arc<Shared>) -> Result<Self, HttpError> {
            let given = Arc::into_raw(shared.clone());
            let context = given.expose_provenance();
            // SAFETY: the option takes a pointer-sized value, which lives for the call; the callback has
            // the declared signature.
            let set = unsafe {
                WinHttpSetOption(
                    handle.0,
                    WINHTTP_OPTION_CONTEXT_VALUE,
                    (&raw const context).cast(),
                    size_of::<usize>() as u32,
                ) != 0
                    && WinHttpSetStatusCallback(handle.0, Some(notify), NOTIFICATIONS, 0)
                        != WINHTTP_INVALID_STATUS_CALLBACK
            };
            if !set {
                let failed = last_error("WinHttpSetStatusCallback");
                drop(handle);
                // SAFETY: from `into_raw` above. The handle never had a callback, so nobody else takes
                // this reference back.
                drop(unsafe { Arc::from_raw(given) });
                return Err(failed);
            }
            Ok(Request { handle, shared })
        }

        /// Starts an operation with `start` and waits for its notification `end`; gives the number that
        /// came with it. An error of `going` is returned at once: the caller drops the request then.
        fn run(
            &self,
            what: &str,
            end: u32,
            going: &impl Fn() -> Result<(), HttpError>,
            start: impl FnOnce(Handle, &Shared) -> i32,
        ) -> Result<u32, HttpError> {
            let lock = || {
                let done = self.shared.done.lock();
                done.unwrap_or_else(PoisonError::into_inner)
            };
            *lock() = None;
            // (Not locked during the call: the notification may come before it returns. When the call
            // fails, none comes.)
            check(start(self.handle.0, &self.shared) != 0, what)?;
            let mut done = lock();
            loop {
                match done.take() {
                    Some((status, value)) if status == end => return Ok(value),
                    Some((REQUEST_ERROR, code)) => return Err(network_error(what, code)),
                    Some((status, _)) => {
                        let text = format!("{what}: unexpected answer 0x{status:X}");
                        return Err(HttpError::Other(text));
                    }
                    None => {}
                }
                let (next, timeout) = self
                    .shared
                    .wake
                    .wait_timeout(done, STEP)
                    .unwrap_or_else(PoisonError::into_inner);
                done = next;
                if timeout.timed_out() && done.is_none() {
                    drop(done);
                    going()?;
                    done = lock();
                }
            }
        }
    }

    /// Sends the request and reads the answer. `going` is asked about every [`STEP`] while the server is
    /// waited for, `progress` before the request is sent, when the length of the answer is known (or
    /// is not), and after every block; an error of either ends the request and is returned.
    pub fn send(
        call: &Call,
        going: impl Fn() -> Result<(), HttpError>,
        mut progress: impl FnMut(u64, Option<u64>) -> Result<(), HttpError>,
    ) -> Result<Vec<u8>, HttpError> {
        let agent = wide(&format!("MMPdfEdit/{}", env!("CARGO_PKG_VERSION")));
        let verb = if call.body.is_some() { "POST" } else { "GET" };
        let (host, path, verb) = (wide(call.host), wide(call.path), wide(verb));
        let shared = Shared::new(call);
        let body_len = u32::try_from(shared.body.len())
            .map_err(|_| HttpError::Other("the request is too large".into()))?;
        // SAFETY: all strings are NUL-terminated and outlive the calls; handles are checked and
        // closed by the guards (request before connection before session).
        let (_session, _connect, request) = unsafe {
            // Automatic proxy (Windows 8.1+), else the WinHTTP default.
            let mut session = WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                std::ptr::null(),
                std::ptr::null(),
                WINHTTP_FLAG_ASYNC,
            );
            if session.is_null() {
                session = WinHttpOpen(
                    agent.as_ptr(),
                    WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                    std::ptr::null(),
                    std::ptr::null(),
                    WINHTTP_FLAG_ASYNC,
                );
            }
            let session = open(session, "WinHttpOpen")?;
            WinHttpSetTimeouts(session.0, 15_000, 15_000, 30_000, 30_000);
            let connect = open(
                WinHttpConnect(session.0, host.as_ptr(), call.port, 0),
                "WinHttpConnect",
            )?;
            let request = open(
                WinHttpOpenRequest(
                    connect.0,
                    verb.as_ptr(),
                    path.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    std::ptr::null(),
                    if call.secure { WINHTTP_FLAG_SECURE } else { 0 },
                ),
                "WinHttpOpenRequest",
            )?;
            (session, connect, request)
        };
        // (Declared after the others, so it is closed before them.)
        let request = Request::new(request, shared)?;
        if call.body.is_some() {
            only_the_request(request.handle.0)?;
        }
        progress(0, None)?;
        request.run(
            "WinHttpSendRequest",
            SENDREQUEST_COMPLETE,
            &going,
            // SAFETY: the headers and the body belong to the context, which lives until WinHTTP has let go
            // of the handle. The context is the one the handle already has.
            |handle, shared| unsafe {
                WinHttpSendRequest(
                    handle,
                    shared.headers.as_ptr(),
                    u32::MAX,
                    if shared.body.is_empty() {
                        std::ptr::null()
                    } else {
                        shared.body.as_ptr().cast()
                    },
                    body_len,
                    body_len,
                    (&raw const *shared).expose_provenance(),
                )
            },
        )?;
        request.run(
            "WinHttpReceiveResponse",
            HEADERS_AVAILABLE,
            &going,
            // SAFETY: a live handle.
            |handle, _| unsafe { WinHttpReceiveResponse(handle, std::ptr::null_mut()) },
        )?;

        let mut status = 0u32;
        let mut len = 4u32;
        // SAFETY: a live handle on which nothing runs; `status` has the 4 bytes said in `len`.
        let ok = unsafe {
            WinHttpQueryHeaders(
                request.handle.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                std::ptr::null(),
                (&raw mut status).cast(),
                &mut len,
                std::ptr::null_mut(),
            )
        };
        check(ok != 0, "WinHttpQueryHeaders")?;
        if status != 200 {
            let limits = super::Limits::from_headers(|name| header(request.handle.0, name));
            return Err(HttpError::Status {
                code: status,
                limits,
            });
        }
        let mut total = 0u64;
        let mut len = 8u32;
        // SAFETY: as above, with 8 bytes.
        let ok = unsafe {
            WinHttpQueryHeaders(
                request.handle.0,
                WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER64,
                std::ptr::null(),
                (&raw mut total).cast(),
                &mut len,
                std::ptr::null_mut(),
            )
        };
        let total = (ok != 0).then_some(total);
        progress(0, total)?;

        let mut body = Vec::with_capacity(total.unwrap_or(0).min(256 << 20) as usize);
        loop {
            // (Reading alone would wait until the buffer is full, however slowly it fills.)
            let ready = request.run(
                "WinHttpQueryDataAvailable",
                DATA_AVAILABLE,
                &going,
                // SAFETY: a live handle; the number comes with the notification.
                |handle, _| unsafe { WinHttpQueryDataAvailable(handle, std::ptr::null_mut()) },
            )?;
            if ready == 0 {
                break;
            }
            let read = request.run(
                "WinHttpReadData",
                READ_COMPLETE,
                &going,
                // SAFETY: the buffer belongs to the context, has at least the size given, and may be
                // written through a shared reference (cells).
                |handle, shared| unsafe {
                    WinHttpReadData(
                        handle,
                        UnsafeCell::raw_get(shared.buffer.as_ptr()).cast(),
                        ready.min(BUFFER as u32),
                        std::ptr::null_mut(),
                    )
                },
            )?;
            if read == 0 {
                break;
            }
            let buffer = &request.shared.buffer[..read as usize];
            // SAFETY: the read is complete, so nobody writes to the buffer until the next one.
            body.extend_from_slice(unsafe {
                std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), buffer.len())
            });
            progress(body.len() as u64, total)?;
        }
        // (WinHTTP does not mind when the connection ends before the answer does.)
        if total.is_some_and(|total| total != body.len() as u64) {
            return Err(HttpError::Network {
                code: ERROR_WINHTTP_CONNECTION_ERROR,
                text: "the answer was cut off".into(),
            });
        }
        Ok(body)
    }
}

#[cfg(all(test, windows))]
#[path = "http_tests.rs"]
mod win_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_parts() {
        assert_eq!(
            split_url("https://api.github.com/repos/a/b/releases/latest"),
            Some(("api.github.com", "/repos/a/b/releases/latest"))
        );
        assert_eq!(split_url("https://example.com"), Some(("example.com", "/")));
        assert_eq!(split_url("http://example.com/x"), None);
        assert_eq!(split_url("https:///x"), None);
    }

    #[test]
    fn addresses_of_time_stamp_servers() {
        let read = |url| {
            time_stamp_url(url).map(|a| (a.secure, a.host.to_owned(), a.port, a.path.clone()))
        };
        let is = |secure, host: &str, port, path: &str| {
            Some((secure, host.to_owned(), port, path.to_owned()))
        };
        assert_eq!(read("http://tsa.test"), is(false, "tsa.test", 80, "/"));
        assert_eq!(
            read("HTTPS://tsa.test/a/b?c=d"),
            is(true, "tsa.test", 443, "/a/b?c=d")
        );
        assert_eq!(read("http://tsa.test?x"), is(false, "tsa.test", 80, "/?x"));
        assert_eq!(
            read("http://127.0.0.1:8080/tsr"),
            is(false, "127.0.0.1", 8080, "/tsr")
        );
        assert_eq!(read("https://[::1]:99"), is(true, "[::1]", 99, "/"));
        for bad in [
            "",
            "tsa.test",
            "http://",
            "http:///x",
            "http://:80",
            "http://...",
            "ftp://tsa.test",
            "file:///c:/x",
            "http://user@tsa.test/",
            "http://user:secret@tsa.test/",
            "http://tsa.test:0",
            "http://tsa.test:",
            "http://tsa.test:+80",
            "http://tsa.test:65536",
            "http://tsa.test:80:80",
            "http://tsa.test/#x",
            "http://tsa.test/a b",
            " http://tsa.test/",
            "http://tsa.test/\r\nHost: x",
            "http://tsa.test\\@other",
            "http://ts\u{430}.test/",
            "http://[::1",
            "http://[::1]x",
            "http://[tsa]",
        ] {
            assert_eq!(read(bad), None, "{bad:?}");
        }
        // The update check stays with https and the standard port.
        assert_eq!(split_url("http://tsa.test/"), None);
    }

    fn status(code: u32) -> HttpError {
        HttpError::Status {
            code,
            limits: Limits::default(),
        }
    }

    fn network(code: u32) -> HttpError {
        HttpError::Network {
            code,
            text: format!("WinHttpSendRequest: x ({code})"),
        }
    }

    #[test]
    fn error_kinds() {
        assert_eq!(status(503).kind(), ErrorKind::ServerUnavailable);
        assert_eq!(status(500).kind(), ErrorKind::ServerUnavailable);
        assert_eq!(status(429).kind(), ErrorKind::RateLimited);
        assert_eq!(status(403).kind(), ErrorKind::Other);
        let limited = HttpError::Status {
            code: 403,
            limits: Limits {
                rate_remaining: Some(0),
                ..Limits::default()
            },
        };
        assert_eq!(limited.kind(), ErrorKind::RateLimited);
        assert_eq!(status(404).kind(), ErrorKind::NotFound);
        assert_eq!(network(12002).kind(), ErrorKind::Network);
        assert_eq!(HttpError::Other("x".into()).kind(), ErrorKind::Other);
        assert_eq!(status(503).to_string(), "HTTP 503");
        assert_eq!(
            String::from(network(12002)),
            "WinHttpSendRequest: x (12002)"
        );
    }

    #[test]
    fn retried_errors_and_delays() {
        for code in [502, 503, 504] {
            assert_eq!(status(code).retry_delay(0), Some(Duration::from_secs(2)));
        }
        assert_eq!(status(503).retry_delay(2), Some(Duration::from_secs(10)));
        assert_eq!(status(503).retry_delay(3), None);
        for code in [12002, 12029, 12030] {
            assert_eq!(network(code).retry_delay(1), Some(Duration::from_secs(5)));
        }
        // Not retried: 4xx, other 5xx, a name that cannot be resolved (offline), cancel.
        for e in [
            status(403),
            status(404),
            status(429),
            status(500),
            network(12007),
        ] {
            assert_eq!(e.retry_delay(0), None, "{e:?}");
        }
        assert_eq!(HttpError::Other("cancelled".into()).retry_delay(0), None);
        // Retry-After is honoured up to 30 s.
        let after = |secs| HttpError::Status {
            code: 503,
            limits: Limits {
                retry_after: Some(secs),
                ..Limits::default()
            },
        };
        assert_eq!(after(7).retry_delay(0), Some(Duration::from_secs(7)));
        assert_eq!(after(1).retry_delay(1), Some(Duration::from_secs(5)));
        assert_eq!(after(3600).retry_delay(0), Some(Duration::from_secs(30)));
    }

    #[test]
    fn limits_from_headers() {
        let l = Limits::from_headers(|name| match name {
            "Retry-After" => Some(" 12 ".into()),
            "X-RateLimit-Remaining" => Some("0".into()),
            "X-RateLimit-Reset" => Some("1794150000".into()),
            _ => None,
        });
        assert_eq!(
            l,
            Limits {
                retry_after: Some(12),
                rate_remaining: Some(0),
                rate_reset: Some(1_794_150_000),
            }
        );
        // An HTTP date in Retry-After is ignored.
        let l = Limits::from_headers(|name| {
            (name == "Retry-After").then(|| "Wed, 21 Oct 2015 07:28:00 GMT".to_owned())
        });
        assert_eq!(l, Limits::default());
    }

    #[test]
    fn retry_repeats_only_transient_failures() {
        // Two 503s, then success: two waits.
        let mut answers = vec![Ok(7), Err(status(503)), Err(status(503))];
        let mut waits = Vec::new();
        let r = retry(|| answers.pop().unwrap(), |d| waits.push(d.as_secs()));
        assert_eq!((r, waits), (Ok(7), vec![2, 5]));
        // A 404 is returned at once.
        let mut calls = 0;
        let r: Result<(), _> = retry(
            || {
                calls += 1;
                Err(status(404))
            },
            |_| panic!("no wait"),
        );
        assert_eq!((r, calls), (Err(status(404)), 1));
        // A lasting 503 gives up after the last retry with the last error.
        let mut calls = 0;
        let mut waits = Vec::new();
        let r: Result<(), _> = retry(
            || {
                calls += 1;
                Err(status(503))
            },
            |d| waits.push(d.as_secs()),
        );
        assert_eq!((r, calls, waits), (Err(status(503)), 4, vec![2, 5, 10]));
    }

    /// Real failures (network, httpbin.org): `cargo test real_http_errors -- --ignored`.
    #[test]
    #[ignore]
    #[cfg(windows)]
    fn real_http_errors() {
        let get = |url: &str| get(url, "*/*", || true, |_, _| true);
        let e = get("https://httpbin.org/status/404").unwrap_err();
        assert_eq!(
            (e.kind(), e.to_string()),
            (ErrorKind::NotFound, "HTTP 404".into())
        );
        let e = get("https://httpbin.org/status/503").unwrap_err();
        assert_eq!(e.kind(), ErrorKind::ServerUnavailable);
        // Retried three times (2 + 5 + 10 s, not slept here).
        let mut waits = Vec::new();
        let r = retry(|| get("https://httpbin.org/status/503"), |d| waits.push(d));
        assert_eq!(r.unwrap_err().kind(), ErrorKind::ServerUnavailable);
        assert_eq!(waits.len(), 3);
        // The headers of a refused request are read: GitHub sends its rate limit with a 404.
        let e = get("https://api.github.com/repos/MiroM73/MMPdfEdit-does-not-exist").unwrap_err();
        let HttpError::Status { code: 404, limits } = &e else {
            panic!("{e:?}")
        };
        assert!(
            limits.rate_remaining.is_some() && limits.rate_reset.is_some(),
            "{limits:?}"
        );
        let e = get("https://name.invalid/").unwrap_err();
        assert_eq!(e.kind(), ErrorKind::Network, "{e}");
    }
}
