use super::report::{DocFacts, ReportInput, report_text};
use super::scrub::{Scrubber, scrub_with};
use super::*;
use std::sync::Arc;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mmpdfedit-diag-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

fn scrub(text: &str) -> String {
    scrub_with(text, &Scrubber::new(&["Miroslav"]), false)
}

#[test]
fn nothing_is_written_before_init() {
    // The tests never call `init`: the global log is off and the functions return quietly.
    assert!(GLOBAL.get().is_none());
    info("test", "nothing");
    error("test", "nothing");
    assert!(tail(10).is_empty());
    assert_eq!(doc_label(3, Path::new("C:\\a\\b.pdf")), "doc 3");
}

#[test]
fn a_line_has_time_level_process_area_and_text() {
    let dir = temp_dir("line");
    let log = Log::new(&dir, MAX_LOG_BYTES, Scrubber::default());
    log.write(Level::Warn, "open", "doc 1 failed");
    let lines = log.tail(10);
    assert_eq!(lines.len(), 1);
    let line = &lines[0];
    // 2026-12-18 14:03:22.123 WARN  <pid> open: doc 1 failed
    assert_eq!(&line[4..5], "-");
    assert_eq!(&line[19..20], ".");
    assert!(line.contains(" WARN "), "{line}");
    assert!(
        line.contains(&format!(" {} ", std::process::id())),
        "{line}"
    );
    assert!(line.ends_with("open: doc 1 failed"), "{line}");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn line_breaks_and_control_characters_cannot_forge_a_line() {
    let dir = temp_dir("escape");
    let log = Log::new(&dir, MAX_LOG_BYTES, Scrubber::default());
    log.write(
        Level::Info,
        "ev il",
        "name\n2026-01-01 00:00:00.000 ERROR 1 fake: boom\r\u{7}\u{2028}x",
    );
    let text = fs::read_to_string(log.path()).unwrap();
    assert_eq!(text.lines().count(), 1, "{text}");
    assert!(text.contains("name\\n2026-01-01"), "{text}");
    assert!(text.contains("\\r\\u{0007}\\u{2028}x"), "{text}");
    assert!(text.contains(" ev_il: "), "the area has no spaces: {text}");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn a_long_line_is_cut() {
    let dir = temp_dir("long");
    let log = Log::new(&dir, MAX_LOG_BYTES, Scrubber::default());
    log.write(Level::Info, "x", &"a".repeat(50_000));
    let text = fs::read_to_string(log.path()).unwrap();
    assert!(text.len() < 2200, "{}", text.len());
    assert!(text.trim_end().ends_with("..."));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn the_log_rolls_over_to_one_old_file() {
    let dir = temp_dir("roll");
    let log = Log::new(&dir, 2000, Scrubber::default());
    for i in 0..200 {
        log.write(Level::Info, "roll", &format!("line number {i:04}"));
    }
    let size = |p: &Path| fs::metadata(p).map(|m| m.len()).unwrap();
    assert!(size(log.path()) <= 2000, "{}", size(log.path()));
    let old = dir.join("mmpdfedit.old.log");
    assert!(old.exists());
    assert!(size(&old) <= 2000);
    // Only these two files, the newest lines are in the log, and the tail reads across both.
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
    let last = log.tail(1);
    assert!(last[0].ends_with("line number 0199"), "{last:?}");
    let all = log.tail(100);
    assert!(all.len() > 30);
    assert!(
        all.windows(2)
            .all(|w| w[0] < w[1] || w[0][..23] <= w[1][..23])
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn a_folder_that_cannot_be_written_is_no_error() {
    // The "folder" is a file: creating it fails, the call still returns.
    let dir = temp_dir("blocked");
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("file");
    fs::write(&file, b"x").unwrap();
    let log = Log::new(&file.join("log"), MAX_LOG_BYTES, Scrubber::default());
    log.write(Level::Error, "x", "y");
    assert!(log.tail(5).is_empty());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn threads_write_whole_lines() {
    let dir = temp_dir("threads");
    let log = Arc::new(Log::new(&dir, MAX_LOG_BYTES, Scrubber::default()));
    let handles: Vec<_> = (0..8)
        .map(|t| {
            let log = log.clone();
            std::thread::spawn(move || {
                for i in 0..100 {
                    log.write(
                        Level::Info,
                        "thr",
                        &format!("t{t} n{i:03} {}", "z".repeat(60)),
                    );
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    let text = fs::read_to_string(log.path()).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 800);
    assert!(
        lines
            .iter()
            .all(|l| l.ends_with(&"z".repeat(60)) && l.contains(" thr: t"))
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn two_logs_on_one_folder_like_two_processes_do_not_mix_lines() {
    let dir = temp_dir("procs");
    let a = Arc::new(Log::new(&dir, 4000, Scrubber::default()));
    let b = Arc::new(Log::new(&dir, 4000, Scrubber::default()));
    let run = |log: Arc<Log>, tag: &'static str| {
        std::thread::spawn(move || {
            for i in 0..150 {
                log.write(Level::Info, tag, &format!("n{i:03} end"));
            }
        })
    };
    let (ha, hb) = (run(a.clone(), "aaa"), run(b.clone(), "bbb"));
    ha.join().unwrap();
    hb.join().unwrap();
    // Whatever was rolled over or lost to a failed rename: every line that is there is whole.
    for name in ["mmpdfedit.log", "mmpdfedit.old.log"] {
        let Ok(text) = fs::read_to_string(dir.join(name)) else {
            continue;
        };
        for l in text.lines() {
            assert!(
                l.ends_with(" end") && (l.contains(" aaa: n") || l.contains(" bbb: n")),
                "{l}"
            );
        }
    }
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn the_logger_does_not_come_back_into_itself() {
    let dir = temp_dir("busy");
    let log = Log::new(&dir, MAX_LOG_BYTES, Scrubber::default());
    // As if a panic happened while this thread was inside the logger (the hook logs too).
    let busy = Busy::enter().unwrap();
    log.write(Level::Info, "x", "ignored");
    log.write_panic("ignored too");
    drop(busy);
    assert!(log.tail(5).is_empty());
    log.write(Level::Info, "x", "now");
    assert_eq!(log.tail(5).len(), 1);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn a_panic_entry_is_written_even_when_the_lock_is_held_or_poisoned() {
    let dir = temp_dir("panic");
    let log = Arc::new(Log::new(&dir, MAX_LOG_BYTES, Scrubber::default()));
    {
        // Another thread (or this one, inside the logger) holds the lock: no deadlock, the
        // entry is dropped after a short wait.
        let _held = log.gate.lock().unwrap();
        let started = std::time::Instant::now();
        log.write_panic("held");
        assert!(started.elapsed() < Duration::from_secs(2));
    }
    assert!(log.tail(5).is_empty());
    // A thread that panicked while it held the lock leaves it poisoned: still written.
    let l2 = log.clone();
    let _ = std::thread::spawn(move || {
        let _g = l2.gate.lock().unwrap();
        panic!("inside the logger");
    })
    .join();
    log.write_panic(&describe_panic(
        "t1",
        "boom C:\\Users\\x\\a.pdf",
        "src/a.rs:1",
        "",
    ));
    log.write(Level::Info, "x", "after");
    let lines = log.tail(5);
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(
        lines[0].contains(" ERROR ")
            && lines[0].contains("panic: thread 't1' panicked at src/a.rs:1: boom <path>")
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn the_panic_hook_text_names_thread_message_and_place() {
    let text = describe_panic(
        "pdf-worker",
        "index out of bounds",
        "src/pdf/service.rs:42",
        "",
    );
    assert_eq!(
        text,
        "thread 'pdf-worker' panicked at src/pdf/service.rs:42: index out of bounds"
    );
    assert!(describe_panic("t", "m", "p", "0: a | 1: b").ends_with("| backtrace: 0: a | 1: b"));
    assert_eq!(
        short_location("C:\\a\\b\\src\\app\\mod.rs"),
        "src/app/mod.rs"
    );
    assert_eq!(
        short_location("/rustc/abc/library/std/lib.rs"),
        "std/lib.rs"
    );
    let trace = "   0: std::panicking::x\n             at /rustc/a/b.rs:1\n   1: mmpdfedit::main\n";
    assert_eq!(
        short_backtrace(trace),
        "0: std::panicking::x | 1: mmpdfedit::main"
    );
}

#[test]
fn a_real_panic_in_a_thread_reaches_the_log_through_the_hook() {
    // A hook of our own with the same body, on an instance: the global hook is not touched.
    let dir = temp_dir("hook");
    let log = Arc::new(Log::new(&dir, MAX_LOG_BYTES, Scrubber::default()));
    let l = log.clone();
    let previous = std::panic::take_hook();
    // Other tests run at the same time: only the panic of our own thread is taken.
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().name() == Some("child-thread") {
            l.write_panic(&panic_text(info));
        }
    }));
    let joined = std::thread::Builder::new()
        .name("child-thread".into())
        .spawn(|| {
            let v: Vec<u8> = Vec::new();
            let _ = v[3];
        })
        .unwrap()
        .join();
    std::panic::set_hook(previous);
    assert!(joined.is_err());
    let lines = log.tail(5);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].contains("thread 'child-thread' panicked at src/diag/tests.rs:"),
        "{lines:?}"
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn scrub_table() {
    let cases: &[(&str, &str)] = &[
        (r"C:\Users\Jan\a.txt", "<path>"),
        (
            r"open C:\Users\Jan Novák\Documents\my file.pdf: Access is denied. (os error 5)",
            "open <path>: Access is denied. (os error 5)",
        ),
        (
            r"Failed: D:\x\y.pdf and E:\z\w.pdf done",
            "Failed: <path> and <path> done",
        ),
        (
            r#"path "C:\Program Files\App Name\x.dll" missing"#,
            r#"path "<path>" missing"#,
        ),
        (
            r"read \\server\share\folder\f.pdf failed",
            "read <path> failed",
        ),
        (r"\\?\C:\very\long\name.bin", "<path>"),
        (r"C:/Users/Jan/doc.pdf", "<path>"),
        (
            r#"Open("C:\\Users\\Jan Novák\\f.pdf")"#,
            r#"Open("<path>")"#,
        ),
        (r"(C:\Users\Jan\f.txt)", "(<path>)"),
        (
            "error at /home/jan/docs/a.pdf: denied",
            "error at <path>: denied",
        ),
        ("see ~/docs/a.txt now", "see <path> now"),
        ("/Type /Page /Root", "/Type /Page /Root"),
        ("and/or PDF/A 1/2", "and/or PDF/A 1/2"),
        ("Miroslav wrote miroslav's", "<user> wrote <user>'s"),
        ("file report.PDF broken", "file <file> broken"),
        ("a.pdf, b.pdf", "<file>, <file>"),
        ("not a path: C", "not a path: C"),
        ("the time 12:30:15", "the time 12:30:15"),
        ("application/pdf", "application/pdf"),
    ];
    for (input, want) in cases {
        assert_eq!(&scrub(input), want, "input: {input}");
    }
    // With file names allowed the name stays, the folder never does.
    let s = Scrubber::default();
    assert_eq!(
        scrub_with(r"C:\a b\c d\report.pdf failed", &s, true),
        "<path> failed"
    );
    assert_eq!(
        scrub_with("opened report.pdf", &s, true),
        "opened report.pdf"
    );
    // Short user names are left alone (they would eat words).
    assert_eq!(
        scrub_with("al is here", &Scrubber::new(&["al"]), false),
        "al is here"
    );
}

#[test]
fn the_log_scrubs_what_it_writes_and_names_only_when_allowed() {
    let dir = temp_dir("names");
    let log = Log::new(&dir, MAX_LOG_BYTES, Scrubber::new(&["Miroslav"]));
    log.write(
        Level::Error,
        "open",
        r"C:\Users\Miroslav\Desktop\Secret Plan.pdf: not found",
    );
    log.write(Level::Info, "open", "doc 1 (Secret Plan.pdf) opened");
    let text = fs::read_to_string(log.path()).unwrap();
    assert!(text.contains("open: <path>: not found"), "{text}");
    assert!(
        !text.contains("Secret") && !text.contains("Miroslav"),
        "{text}"
    );
    log.set_file_names(true);
    log.write(Level::Info, "open", "doc 2 (Plan.pdf) opened");
    let text = fs::read_to_string(log.path()).unwrap();
    assert!(text.contains("doc 2 (Plan.pdf) opened"), "{text}");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn io_errors_are_logged_by_kind() {
    let e = std::io::Error::new(std::io::ErrorKind::NotFound, r"C:\x\y.pdf");
    assert_eq!(io_kind(&e), "NotFound");
    let e = std::io::Error::from_raw_os_error(5);
    assert!(io_kind(&e).ends_with("(os error 5)"));
}

fn sample_input() -> ReportInput {
    ReportInput {
        version: "MM PdfEdit v0.13.2".into(),
        build: "windows x86_64, release".into(),
        windows: "Windows 11 (10.0.26200)".into(),
        renderer: "OpenGL (glow)".into(),
        pdfium: "144.0.7520.0".into(),
        language: "sk".into(),
        scale: 1.25,
        portable: false,
        open_documents: 3,
        document: Some(DocFacts {
            pdf_version: "1.7".into(),
            producer: "Acme PDF\u{7}\nlib C:\\Users\\Jan Novák\\Desktop\\Secret.pdf".into(),
            creator: "Writer".into(),
            pages: 12,
            flags: vec!["form".into(), "password".into()],
        }),
        log_lines: vec![
            "2026-12-18 10:00:00.000 INFO   12 start: ok".into(),
            r"2026-12-18 10:00:01.000 ERROR  12 open: C:\Users\Jan\x.pdf: gone".into(),
            "2026-12-18 10:00:02.000 INFO   12 open: doc 4 (Budget 2027.pdf) opened".into(),
        ],
    }
}

#[test]
fn the_report_has_the_facts_and_no_path_title_or_name() {
    let text = report_text(&sample_input());
    for want in [
        "MM PdfEdit: MM PdfEdit v0.13.2",
        "Windows: Windows 11 (10.0.26200)",
        "Renderer: OpenGL (glow)",
        "PDFium: 144.0.7520.0",
        "Language: sk",
        "Portable: no",
        "UI scale: 125 %",
        "Open documents: 3",
        "PDF version: 1.7",
        "Pages: 12",
        "Flags: form, password",
        "Creator application: Writer",
        "start: ok",
    ] {
        assert!(text.contains(want), "missing {want:?} in\n{text}");
    }
    for forbidden in [
        "Jan", "Novák", "Desktop", "C:\\", "Secret", "Budget", ".pdf", "\u{7}",
    ] {
        assert!(!text.contains(forbidden), "{forbidden:?} leaked:\n{text}");
    }
    assert!(text.contains("<path>") && text.contains("doc 4 opened"));
    assert_eq!(text.matches("\n## ").count() + 1, 3, "three sections");
}

#[test]
fn a_report_without_document_and_log_says_so() {
    let text = report_text(&ReportInput::default());
    assert!(text.contains("(no document open)") && text.contains("(the log is empty)"));
}

/// The messages of the standard library that quote the text they worked on.
#[test]
fn a_panic_entry_has_no_text_of_the_document() {
    let secret = "Zmluva `č. 7` \"tajné\" koniec";
    let slice = std::panic::catch_unwind(|| {
        let at = secret.find('č').unwrap() + 1;
        secret[at..].len()
    });
    let payload = slice.unwrap_err();
    let real = payload.downcast_ref::<String>().unwrap();
    for message in [
        real.clone(),
        format!("byte index 3 is not a char boundary; it is inside 'x' (bytes 2..4) of `{secret}`"),
        format!("byte index 900 is out of bounds of `{secret}`[...]"),
        format!("called `Result::unwrap()` on an `Err` value: Bad({secret:?})"),
        format!("assertion `left == right` failed\n  left: {secret:?}\n right: \"x\""),
    ] {
        let entry = describe_panic("worker", &message, "src/a.rs:1", "");
        assert!(
            !entry.contains("Zmluva") && !entry.contains("tajn"),
            "{entry}"
        );
    }
    let plain = "called `Option::unwrap()` on a `None` value";
    assert!(describe_panic("t", plain, "p", "").ends_with(plain));
}
