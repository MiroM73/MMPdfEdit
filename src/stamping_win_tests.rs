//! Adding a time stamp (#173) with a server on this computer that exists for the test only: the good answer,
//! and every bad one, after which there must be no signature at all.

use std::cell::Cell;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::{Receiver, channel};

use super::*;
use crate::cms_win::tests::{ETSI, FILE, GAP, answer, usages};
use crate::der::tests::tlv;
use crate::der::{BIT_STRING, INTEGER, OCTET_STRING, Reader, SEQUENCE, UTF8_STRING, single};
use crate::http::HttpError;
use crate::sign_win::WinSigner;
use crate::sign_win::tests::{Kind, test_signer};
use crate::sigverify::{Note, State};
use crate::sigverify_win::tests::TrustedRoot;
use crate::timestamp::TIME_STAMPING;
use crate::timestamp::tests::{Fields, imprint};
use crate::timestamp_win::tests::{ALWAYS, Server};

/// A time stamp server that answers the given number of requests.
pub(crate) struct Http {
    pub url: String,
    /// The certificate of the server.
    pub cert: Vec<u8>,
    /// The head of each request.
    heads: Receiver<String>,
}

/// Starts a server; `reply` makes the whole HTTP answer from the body of the request.
pub(crate) fn serve(
    make: impl FnOnce() -> Server + Send + 'static,
    reply: impl Fn(&Server, &[u8]) -> Vec<u8> + Send + 'static,
) -> Http {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/tsr?x=1", listener.local_addr().unwrap());
    let (send_cert, cert) = channel();
    let (send_head, heads) = channel();
    std::thread::spawn(move || {
        let server = make();
        send_cert.send(server.cert.clone()).unwrap();
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut data = Vec::new();
            let mut block = [0; 4096];
            let (head, body) = loop {
                let n = stream.read(&mut block).unwrap_or(0);
                data.extend_from_slice(&block[..n]);
                if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8(data[..at].to_vec()).unwrap();
                    let length = head
                        .lines()
                        .find_map(|l| l.strip_prefix("Content-Length: "))
                        .map_or(0, |n| n.parse().unwrap());
                    if data.len() >= at + 4 + length {
                        break (head, data[at + 4..].to_vec());
                    }
                }
                if n == 0 {
                    return;
                }
            };
            if send_head.send(head).is_err() {
                return;
            }
            let _ = stream.write_all(&reply(&server, &body));
        }
    });
    Http {
        url,
        cert: cert.recv().unwrap(),
        heads,
    }
}

pub(crate) fn ok(body: &[u8]) -> Vec<u8> {
    // (The type is a wrong one: it is not looked at.)
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    [head.as_bytes(), body].concat()
}

/// What the request asks for: the fields of a right token.
fn asked(request: &[u8]) -> Fields {
    let mut reader = Reader::new(single(request, SEQUENCE).unwrap());
    reader.take(INTEGER).unwrap();
    let imprint = reader.raw(SEQUENCE).unwrap().to_vec();
    let nonce = reader.raw(INTEGER).unwrap().to_vec();
    let now = chrono::Utc::now().format("%Y%m%d%H%M%SZ").to_string();
    let mut fields = Fields::new(imprint, &now);
    fields.rest = vec![nonce];
    fields
}

fn granted(token: &[u8]) -> Vec<u8> {
    let status = tlv(SEQUENCE, &[&tlv(INTEGER, &[&[0]])]);
    tlv(SEQUENCE, &[&status, token])
}

/// The answer of a server that does what it is asked.
pub(crate) fn good(server: &Server, request: &[u8]) -> Vec<u8> {
    ok(&granted(&server.token(&asked(request))))
}

/// Signs [`FILE`] with a time stamp.
fn sign(url: &str, signer: &dyn Signer) -> Result<Vec<u8>, SignError> {
    let (cancel, waiting) = (AtomicBool::new(false), AtomicBool::new(false));
    let stamping = Stamping {
        signer,
        url,
        cancel: &cancel,
        waiting: &waiting,
    };
    let made = stamping.sign([&FILE[..GAP.start], &FILE[GAP.end..]]);
    assert!(!waiting.load(Ordering::Relaxed));
    made
}

/// Keeps what the signer made, and counts how often its key was used.
struct Watched {
    signer: WinSigner,
    made: Cell<Vec<u8>>,
    used: Cell<u32>,
}

impl Watched {
    fn new(kind: Kind) -> Self {
        Self {
            signer: test_signer("Person", kind),
            made: Cell::default(),
            used: Cell::default(),
        }
    }
}

impl Signer for Watched {
    fn reserve(&self) -> usize {
        self.signer.reserve()
    }

    fn sign(&self, ranges: [&[u8]; 2]) -> Result<Vec<u8>, SignError> {
        self.used.set(self.used.get() + 1);
        let made = self.signer.sign(ranges)?;
        self.made.set(made.clone());
        Ok(made)
    }
}

#[test]
fn a_signature_gets_a_time_stamp_and_stays_the_same() {
    let http = serve(Server::new, good);
    for kind in [Kind::Rsa, Kind::Ecdsa] {
        let signer = Watched::new(kind);
        let cert = signer.signer.certificate();
        let _root = TrustedRoot::of(&[&cert, &http.cert]);
        let stamped = sign(&http.url, &signer).unwrap();
        assert_eq!(signer.used.get(), 1);
        let plain = signer.made.take();
        let (before, after) = (
            message_parts(&plain).unwrap(),
            message_parts(&stamped).unwrap(),
        );
        assert_eq!((before.head, before.signer), (after.head, after.signer));
        assert_eq!((before.unsigned.len(), after.unsigned.len()), (0, 1));
        let (state, crypto) = answer(stamped, ETSI, None);
        assert_eq!(state, State::Valid, "{:?}", crypto.notes);
        assert!(crypto.stamp.unwrap().proven);
        // Only the request is sent, to the address that was entered.
        let head = http.heads.recv().unwrap();
        assert!(head.starts_with("POST /tsr?x=1 HTTP/1.1\r\n"), "{head}");
        assert!(head.contains("Content-Type: application/timestamp-query"));
        let names: Vec<&str> = head
            .lines()
            .skip(1)
            .filter_map(|l| Some(l.split_once(':')?.0))
            .collect();
        for name in &names {
            let known = [
                "Connection",
                "Content-Type",
                "Accept",
                "User-Agent",
                "Content-Length",
                "Host",
            ];
            assert!(known.contains(name), "{head}");
        }
    }
}

#[test]
fn a_server_windows_does_not_trust_is_accepted_and_proves_nothing() {
    let http = serve(Server::new, good);
    let signer = test_signer("Person", Kind::Ecdsa);
    let _root = TrustedRoot::new(&signer.certificate());
    let (state, crypto) = answer(sign(&http.url, &signer).unwrap(), ETSI, None);
    assert_eq!(state, State::Valid);
    let stamp = crypto.stamp.unwrap();
    assert!(!stamp.proven && stamp.time.is_some());
    assert!(stamp.notes.contains(&Note::UntrustedRoot));
}

#[test]
fn a_wrong_answer_is_an_error() {
    fn status(parts: &[&[u8]]) -> Vec<u8> {
        ok(&tlv(SEQUENCE, &[&tlv(SEQUENCE, parts)]))
    }
    fn other(change: fn(&mut Fields)) -> impl Fn(&Server, &[u8]) -> Vec<u8> + Send {
        move |server, request| {
            let mut fields = asked(request);
            change(&mut fields);
            ok(&granted(&server.token(&fields)))
        }
    }
    type Reply = Box<dyn Fn(&Server, &[u8]) -> Vec<u8> + Send>;
    type Expected = fn(&StampError) -> bool;
    let cases: Vec<(Reply, Expected)> = vec![
        (
            Box::new(|_, _| {
                let text = tlv(SEQUENCE, &[&tlv(UTF8_STRING, &[b"No more today"])]);
                let bits = tlv(BIT_STRING, &[&[1, 0, 2]]);
                status(&[&tlv(INTEGER, &[&[2]]), &text, &bits])
            }),
            |e| {
                *e == StampError::Refused("No more today; timeNotAvailable; PKIStatus 2".to_owned())
            },
        ),
        (
            Box::new(other(|f| f.rest = vec![tlv(INTEGER, &[&[1]])])),
            |e| *e == StampError::Another,
        ),
        (Box::new(other(|f| f.rest.clear())), |e| {
            *e == StampError::Another
        }),
        (
            Box::new(other(|f| {
                f.imprint = imprint(timestamp::SHA256, &[7; 32]);
            })),
            |e| *e == StampError::Another,
        ),
        // A digest that was not asked for.
        (
            Box::new(other(|f| f.imprint = imprint("1.3.14.3.2.26", &[7; 20]))),
            |e| *e == StampError::Another,
        ),
        (
            Box::new(other(|f| f.version = tlv(INTEGER, &[&[2]]))),
            |e| *e == StampError::Bad(vec![Note::NotATimeStamp]),
        ),
        // Cut off, but in one piece as far as HTTP knows.
        (
            Box::new(|server, request| {
                let token = granted(&server.token(&asked(request)));
                ok(&token[..token.len() - 9])
            }),
            |e| *e == StampError::Unreadable,
        ),
        (Box::new(|_, _| ok(b"<html>hello</html>")), |e| {
            *e == StampError::Unreadable
        }),
        (Box::new(|_, _| ok(b"")), |e| *e == StampError::Unreadable),
        (
            Box::new(|_, _| ok(&vec![0x30; (1 << 20) + 1])),
            |e| matches!(e, StampError::Server(t) if t.contains("too large")),
        ),
        (
            Box::new(|_, _| b"HTTP/1.1 500 Error\r\nContent-Length: 0\r\n\r\n".to_vec()),
            |e| *e == StampError::Server("HTTP 500".into()),
        ),
        // Another server is never asked, nor is the user's account given.
        (
            Box::new(|_, _| {
                b"HTTP/1.1 307 Go\r\nLocation: http://127.0.0.1:9/\r\nContent-Length: 0\r\n\r\n"
                    .to_vec()
            }),
            |e| *e == StampError::Server("HTTP 307".into()),
        ),
        (
            Box::new(|_, _| {
                b"HTTP/1.1 401 No\r\nWWW-Authenticate: Negotiate\r\nContent-Length: 0\r\n\r\n"
                    .to_vec()
            }),
            |e| *e == StampError::Server("HTTP 401".into()),
        ),
        // A good token that is too large for the file.
        (
            Box::new(|server, request| {
                let mut fields = asked(request);
                let filler = tlv(OCTET_STRING, &[&vec![7; 3 * ROOM]]);
                let one = tlv(SEQUENCE, &[&crate::der::tests::oid("1.2.3"), &filler]);
                fields.rest.push(tlv(0xA1, &[&one]));
                ok(&granted(&server.token(&fields)))
            }),
            |e| *e == StampError::TooLarge,
        ),
    ];
    let signer = test_signer("Person", Kind::Ecdsa);
    for (at, (reply, expected)) in cases.into_iter().enumerate() {
        let http = serve(Server::new, reply);
        let _root = TrustedRoot::of(&[&signer.certificate(), &http.cert]);
        match sign(&http.url, &signer) {
            Err(SignError::TimeStamp(e)) => assert!(expected(&e), "{at}: {e:?}"),
            other => panic!("{at}: {other:?}"),
        }
        assert!(http.heads.recv().is_ok());
        assert!(http.heads.try_recv().is_err(), "{at}: asked once");
    }
}

#[test]
fn a_server_with_the_wrong_certificate_is_refused() {
    let signer = test_signer("Person", Kind::Ecdsa);
    type Make = fn() -> Server;
    let makers: [(Make, Note); 3] = [
        (|| Server::with(ALWAYS, &[]), Note::StampUsage),
        (
            || Server::with(ALWAYS, &[usages(&["1.3.6.1.5.5.7.3.1"])]),
            Note::StampUsage,
        ),
        (
            || {
                let old = ("150101000000Z", "201231000000Z");
                Server::with(old, &[usages(&[TIME_STAMPING])])
            },
            Note::StampExpired,
        ),
    ];
    for (make, note) in makers {
        let http = serve(make, good);
        for trusted in [true, false] {
            let own = signer.certificate();
            let mut roots = vec![&own[..]];
            if trusted {
                roots.push(&http.cert);
            }
            let _root = TrustedRoot::of(&roots);
            match sign(&http.url, &signer) {
                Err(SignError::TimeStamp(StampError::Bad(notes))) => {
                    assert!(notes.contains(&note), "{notes:?}");
                }
                other => panic!("{other:?}"),
            }
        }
    }
}

#[test]
fn an_address_that_is_none_is_refused_before_the_key_is_used() {
    let signer = Watched::new(Kind::Ecdsa);
    for url in ["", "ftp://127.0.0.1/", "http://user@127.0.0.1/"] {
        let refused = sign(url, &signer).unwrap_err();
        assert_eq!(refused, SignError::TimeStamp(StampError::Address));
    }
    assert_eq!(signer.used.get(), 0);
}

#[test]
fn a_cancelled_signing_ends_before_and_after_the_request() {
    let http = serve(Server::new, |server, request| {
        std::thread::sleep(Duration::from_millis(1500));
        good(server, request)
    });
    let signer = test_signer("Person", Kind::Ecdsa);
    let (cancel, waiting) = (AtomicBool::new(true), AtomicBool::new(false));
    let stamping = Stamping {
        signer: &signer,
        url: &http.url,
        cancel: &cancel,
        waiting: &waiting,
    };
    assert_eq!(stamping.sign([b"a", b"b"]), Err(SignError::Cancelled));
    assert!(http.heads.try_recv().is_err(), "no server was asked");
    // While the server is waited for: the answer comes, but nobody wants it any more.
    cancel.store(false, Ordering::Relaxed);
    let (cancel, waiting) = (&cancel, &waiting);
    std::thread::scope(|scope| {
        scope.spawn(move || {
            while !waiting.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(1));
            }
            cancel.store(true, Ordering::Relaxed);
        });
        assert_eq!(stamping.sign([b"a", b"b"]), Err(SignError::Cancelled));
    });
}

/// A request that is not wanted any more when it is about to be sent does not reach the server.
#[test]
fn an_unwanted_request_is_not_sent() {
    let http = serve(Server::new, good);
    let failed = http::post_time_stamp(&http.url, b"x", || false).unwrap_err();
    assert_eq!(failed, HttpError::Other("cancelled".into()));
    assert!(http.heads.try_recv().is_err(), "the server was asked");
}

/// The connection ends before the answer does.
#[test]
fn a_broken_connection_is_an_error() {
    let http = serve(Server::new, |_, _| {
        b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n0123".to_vec()
    });
    let failed = http::post_time_stamp(&http.url, b"x", || true).unwrap_err();
    assert!(matches!(failed, HttpError::Network { .. }), "{failed:?}");
    // And a server that says it will send far too much.
    let http = serve(Server::new, |_, _| {
        b"HTTP/1.1 200 OK\r\nContent-Length: 99999999999\r\n\r\n0123".to_vec()
    });
    let failed = http::post_time_stamp(&http.url, b"x", || true).unwrap_err();
    assert_eq!(failed, HttpError::Other("the answer is too large".into()));
}

// --- servers that do not let go -------------------------------------------------------------------

/// A server that never gives a whole answer.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Stubborn {
    Silent,
    /// One byte of the body now and then.
    SlowBody,
    /// One header line now and then.
    SlowHeader,
    /// Always 503: try again.
    Busy,
}

const STUBBORN: [Stubborn; 4] = [
    Stubborn::Silent,
    Stubborn::SlowBody,
    Stubborn::SlowHeader,
    Stubborn::Busy,
];

/// The address of such a server, the number of its connections so far and of those still open.
fn stubborn(kind: Stubborn) -> (String, Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    let (count, open) = (Arc::<AtomicUsize>::default(), Arc::<AtomicUsize>::default());
    let counters = (count.clone(), open.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            count.fetch_add(1, Ordering::SeqCst);
            open.fetch_add(1, Ordering::SeqCst);
            let open = open.clone();
            std::thread::spawn(move || {
                let mut request = [0; 4096];
                let _ = stream.read(&mut request);
                let mut say = |text: &str| stream.write_all(text.as_bytes()).is_ok();
                let pause = || std::thread::sleep(Duration::from_millis(700));
                match kind {
                    Stubborn::Busy => {
                        say("HTTP/1.1 503 Busy\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                    // (Ends when the other side closes the connection.)
                    Stubborn::Silent => while stream.read(&mut request).is_ok_and(|n| n > 0) {},
                    Stubborn::SlowBody => {
                        say("HTTP/1.1 200 OK\r\nContent-Length: 5000\r\n\r\n");
                        while say("0") {
                            pause();
                        }
                    }
                    Stubborn::SlowHeader => {
                        say("HTTP/1.1 200 OK\r\n");
                        let line = format!("X-More: {}\r\n", "1".repeat(200));
                        while say(&line) {
                            pause();
                        }
                    }
                }
                open.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    (url, counters.0, counters.1)
}

/// Asks the server of this kind; Cancel is pressed after `cancel`. Gives the answer and how long it took,
/// after Cancel or from the start.
fn ask(url: &str, cancel: Option<Duration>) -> (Result<Vec<u8>, SignError>, Duration) {
    let signer = test_signer("Person", Kind::Ecdsa);
    let (stop, waiting) = (AtomicBool::new(false), AtomicBool::new(false));
    let stamping = Stamping {
        signer: &signer,
        url,
        cancel: &stop,
        waiting: &waiting,
    };
    let start = Instant::now();
    std::thread::scope(|scope| {
        if let Some(after) = cancel {
            let stop = &stop;
            scope.spawn(move || {
                std::thread::sleep(after);
                stop.store(true, Ordering::Relaxed);
            });
        }
        let answer = stamping.sign([b"a", b"b"]);
        let took = start.elapsed();
        (answer, took.saturating_sub(cancel.unwrap_or_default()))
    })
}

#[test]
fn cancel_acts_at_once_whatever_the_server_does() {
    std::thread::scope(|scope| {
        for kind in STUBBORN {
            scope.spawn(move || {
                let (url, count, _) = stubborn(kind);
                let (answer, took) = ask(&url, Some(Duration::from_millis(1000)));
                assert_eq!(answer, Err(SignError::Cancelled), "{kind:?}");
                assert!(took < Duration::from_secs(2), "{kind:?}: {took:?}");
                // Longer than the wait before the next attempt: there is none.
                std::thread::sleep(Duration::from_secs(4));
                assert_eq!(count.load(Ordering::SeqCst), 1, "{kind:?}");
            });
        }
    });
}

/// (With the real limits, so it takes a minute and a half.)
#[test]
fn a_server_that_never_answers_is_given_a_minute() {
    std::thread::scope(|scope| {
        for (kind, attempts) in STUBBORN.into_iter().zip([1..=2, 1..=1, 1..=2, 4..=4]) {
            scope.spawn(move || {
                let (url, count, open) = stubborn(kind);
                let (answer, took) = ask(&url, None);
                let Err(SignError::TimeStamp(StampError::Server(why))) = answer else {
                    panic!("{kind:?}: {answer:?}");
                };
                assert_eq!(why == "HTTP 503", kind == Stubborn::Busy, "{why}");
                assert!(
                    took < PATIENCE + Duration::from_secs(2),
                    "{kind:?}: {took:?}"
                );
                // The thread that was left alone ends by itself (with the next byte, or when the
                // headers are too long) and does not ask again.
                let asked = count.load(Ordering::SeqCst);
                assert!(attempts.contains(&asked), "{kind:?}: {asked}");
                let end = Instant::now() + Duration::from_secs(40);
                while open.load(Ordering::SeqCst) > 0 {
                    assert!(Instant::now() < end, "{kind:?}: still connected");
                    std::thread::sleep(STEP);
                }
                assert_eq!(count.load(Ordering::SeqCst), asked, "{kind:?}");
            });
        }
    });
}
