//! Edit session tests: probes, foreign and listed comments, replies (moved out of `edit_tests.rs`, #171).
use super::*;

/// Measures the session of a real file (run by hand, release build): set `PROBE_PDF` and run
/// `cargo test --release probe_session -- --ignored --nocapture`.
#[test]
#[ignore]
fn probe_session() {
    let memory = || crate::pdf::pdfium::process_memory().unwrap_or(0) / 1_048_576;
    let mut temporary = None;
    let path = match (std::env::var("PROBE_PDF"), std::env::var("PROBE_SYNTH_MB")) {
        (Ok(path), _) => path.into(),
        // A scan-like file: 300 pages of incompressible data (#64).
        (_, Ok(mb)) => {
            let bytes = synthetic_scan(300, mb.parse::<usize>().unwrap() << 20);
            temporary.insert(TempFile::new("probe", &bytes)).0.clone()
        }
        _ => return,
    };
    let before = memory();
    let start = std::time::Instant::now();
    let mut s = load_file(&path, None).unwrap().session;
    s.add_font(font());
    println!(
        "session of {:?}: {:?}, +{} MB, {} pages",
        s.base(),
        start.elapsed(),
        memory().saturating_sub(before),
        s.page_count()
    );
    s.apply(None, Some(note(0, SLOVAK))).unwrap();
    let start = std::time::Instant::now();
    let tail = s.tail().unwrap();
    println!("update: {:?}, {} bytes", start.elapsed(), tail.bytes.len());
    // Copying pages (#16): a third of the pages again, from the same file.
    if let Ok(n) = std::env::var("PROBE_INSERT") {
        let n: usize = n.parse().unwrap();
        let after_session = memory();
        let copy = std::fs::read(&path).unwrap();
        let start = std::time::Instant::now();
        let pages: Vec<usize> = (0..n).collect();
        let set = Arc::new(ImportSet::from_file(&copy, None, &pages).unwrap());
        drop(copy);
        println!(
            "import set of {n} pages: {:?}, +{} MB",
            start.elapsed(),
            memory().saturating_sub(after_session)
        );
        let before_op = memory();
        s.apply_pages(&PageOp::Insert { set, at: 0 }).unwrap();
        let start = std::time::Instant::now();
        let tail = s.tail().unwrap();
        println!(
            "insert + update: {:?}, {} bytes, +{} MB (session +{} MB)",
            start.elapsed(),
            tail.bytes.len(),
            memory().saturating_sub(before_op),
            after_session.saturating_sub(before)
        );
    }
}

/// `pages` pages that each hold one incompressible stream, `total` bytes in all.
fn synthetic_scan(pages: usize, total: usize) -> Vec<u8> {
    let mut doc = document(0, 0);
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    let tree = doc
        .get_dictionary(root)
        .unwrap()
        .get(b"Pages")
        .unwrap()
        .as_reference()
        .unwrap();
    let mut kids = Vec::new();
    let mut seed = 0x1234_5678_9abc_def0u64;
    for _ in 0..pages {
        let data: Vec<u8> = (0..total / pages)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                seed as u8
            })
            .collect();
        let content = doc.add_object(Stream::new(Dictionary::new(), data));
        let page = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => tree, "Contents" => content,
            "MediaBox" => vec![0.into(), 0.into(), 600.into(), 800.into()],
        });
        kids.push(Object::Reference(page));
    }
    let node = doc.get_dictionary_mut(tree).unwrap();
    node.set("Count", pages as i64);
    node.set("Kids", kids);
    saved(doc)
}

/// The rule the worker applies to encrypted files: the annotation bit as PDFium reports it, which
/// is set for everybody who opened the file with the owner password.
#[test]
fn only_the_owner_may_annotate_a_restricted_file() {
    let _engine = lock_engine();
    if let Err(e) = PdfiumBackend::load() {
        eprintln!("skipped, no PDFium: {e}");
        return;
    }
    let pdfium = crate::pdf::pdfium::shared();
    let may = |bytes: &[u8], password| {
        let doc = pdfium.load_pdf_from_byte_slice(bytes, password).unwrap();
        doc.permissions().annotation_bit()
    };
    for aes256 in [false, true] {
        let bytes = encrypted(aes256, "heslo", Permissions::all() - Permissions::ANNOTABLE);
        assert!(!may(&bytes, Some("heslo")), "aes256 {aes256}");
        assert!(may(&bytes, Some("owner")), "aes256 {aes256}");
    }
    assert!(may(&saved(document(1, 0)), None));
}

#[test]
fn the_font_of_another_program_is_read_from_its_style() {
    let font = |ds| crate::pdf::edit_parse::default_style(ds).font;
    assert_eq!(
        font("font-family:Courier New;font-size:12pt;color:#000000;").as_deref(),
        Some("Courier New")
    );
    assert_eq!(
        font("font: italic bold Helvetica,sans-serif 12.0pt; color:#FF0000").as_deref(),
        Some("Helvetica Bold Italic")
    );
    assert_eq!(
        font("font-family:'Arial';font-weight:700").as_deref(),
        Some("Arial Bold")
    );
    assert_eq!(font("color:#000000"), None);
}

#[test]
fn a_foreign_typewriter_box_gets_our_padding_around_it() {
    use crate::pdf::annot::{PageGeometry, Rotation, UserRect};
    let geometry = PageGeometry::new(
        UserRect::new(0.0, 0.0, 600.0, 800.0),
        None,
        Rotation::default(),
    );
    let width = |intent: &str, ours: bool| {
        let mut dict = lopdf::dictionary! {
            "Subtype" => "FreeText",
            "IT" => intent,
            "Rect" => vec![100.into(), 700.into(), 250.into(), 730.into()],
        };
        if ours {
            dict.set("MMFont", lopdf::Object::Name(b"Calibri".to_vec()));
        }
        let doc = lopdf::Document::new();
        let parsed = crate::pdf::edit_parse::annotation(&doc, &dict, 0, geometry).unwrap();
        let rect = text(&parsed.annot).rect;
        rect.x1 - rect.x0
    };
    assert_eq!(width("FreeTextTypewriter", false), 154.5);
    assert_eq!(width("FreeTextTypeWriter", true), 150.0);
    assert_eq!(width("FreeText", false), 150.0);
}

#[test]
fn every_kind_of_comment_is_listed() {
    let s = session(&comments(), None);
    let listed = s.annotations();
    let seen: Vec<(&str, Access)> = listed
        .iter()
        .map(|l| {
            let kind = match &l.annot {
                Annot::Text(_) => "text",
                Annot::Markup(m) => match m.kind {
                    MarkupKind::Highlight => "highlight",
                    MarkupKind::Underline => "underline",
                    MarkupKind::StrikeOut => "strikeout",
                },
                Annot::Note(_) => "note",
                Annot::Shape(s) => crate::pdf::shape_ap::subject(s),
                Annot::Stamp(_) => "stamp",
                Annot::Attachment(_) => "attachment",
                Annot::Other(o) => &o.subtype,
                Annot::Field(_) => "field",
                Annot::Link(_) => "link",
                Annot::EmptySignature(_) => "empty signature",
                Annot::Redact(_) => "redact",
            };
            (kind, l.access)
        })
        .collect();
    assert_eq!(
        seen,
        [
            ("highlight", Access::Full),
            ("underline", Access::Full),
            ("strikeout", Access::Comment),
            ("note", Access::Full),
            ("note", Access::Full),
            ("Polygon", Access::Comment),
            ("text", Access::View),
            ("Rectangle", Access::Delete),
            ("note", Access::Full),
            ("note", Access::Full),
            // A link gets a key too (#96), after every comment: their keys stay as they were.
            ("link", Access::Full),
        ]
    );
    let keys: Vec<AnnotKey> = listed.iter().map(|l| l.key).collect();
    assert_eq!(keys, (1..=11).collect::<Vec<_>>());
    let first = &listed[0];
    assert_eq!(first.meta.author, "Reviewer");
    assert_eq!(first.meta.modified, "D:20260102030405Z");
    let Annot::Markup(highlight) = &first.annot else {
        panic!("{first:?}");
    };
    assert_eq!(highlight.comment, "Look\nhere");
    assert_eq!(highlight.color, [255, 255, 0]);
    // The page is 200 high: view coordinates run downwards.
    assert_eq!(
        highlight.quads,
        [
            rect(10.0, 20.0, 110.0, 32.0).into(),
            rect(10.0, 38.0, 60.0, 50.0).into()
        ]
    );
    let Annot::Markup(underline) = &listed[1].annot else {
        panic!("{:?}", listed[1]);
    };
    assert_eq!(underline.quads, [rect(10.0, 88.0, 110.0, 100.0).into()]);
    // The reply knows its parent; a circle of replies has none.
    let parents: Vec<Option<AnnotKey>> = listed.iter().map(|l| l.meta.parent).collect();
    assert_eq!(parents[4], Some(listed[3].key));
    assert!(
        parents
            .iter()
            .enumerate()
            .all(|(i, p)| i == 4 || p.is_none())
    );
}

#[test]
fn a_deleted_comment_comes_back_with_undo() {
    let base = comments();
    let mut s = session(&base, None);
    let listed = s.annotations();
    let deleted = s.apply(Some(listed[0].key), None).unwrap();
    assert!(!s.tail().unwrap().bytes.is_empty());
    s.revert(&[deleted]);
    assert!(s.tail().unwrap().bytes.is_empty());

    // New annotations are numbered after those of the file.
    let added = s.apply(None, Some(note(0, "mine"))).unwrap();
    assert!(listed.iter().all(|l| l.key < added.key));
}

/// A note and its reply, each with its popup: deleting both as one group leaves no popup behind (a
/// reader would show an orphan popup).
#[test]
fn deleting_a_note_with_its_reply_removes_both_popups() {
    let objects = [
        "<</Type/Annot/Subtype/Text/Rect[200 160 220 180]/Contents(Note)/Popup 5 0 R>>",
        "<</Type/Annot/Subtype/Popup/Rect[220 100 300 180]/Parent 4 0 R>>",
        "<</Type/Annot/Subtype/Text/Rect[200 160 220 180]/Contents(Reply)/IRT 4 0 R/Popup 7 0 R>>",
        "<</Type/Annot/Subtype/Popup/Rect[220 100 300 180]/Parent 6 0 R>>",
    ];
    let base = by_hand("/Annots[4 0 R 5 0 R 6 0 R 7 0 R]", &objects, 0);
    let mut s = session(&base, None);
    let listed = s.annotations();
    assert_eq!(listed.len(), 2, "popups are not listed");
    assert_eq!(s.annot_count(0), 4);
    let changes: Vec<Change> = listed
        .iter()
        .map(|l| Change {
            key: Some(l.key),
            after: None,
        })
        .collect();
    s.apply_group(&changes).unwrap();
    assert_eq!(s.annot_count(0), 0);
    if let Some(seen) = look(&whole(&mut s), None, 0) {
        assert_eq!(seen.annots, 0);
    }
}

/// A file in the temporary folder, deleted at the end of the test.
struct TempFile(std::path::PathBuf);

impl TempFile {
    fn new(name: &str, bytes: &[u8]) -> Self {
        let name = format!("mmpdfedit-list-{name}-{}.pdf", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, bytes).unwrap();
        Self(path)
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The list read without a session has the keys a session of the same file gives: an action on a
/// listed comment is sent with them (#13, decision 4).
#[test]
fn a_listing_has_the_keys_of_a_session() {
    let base = comments();
    let file = TempFile::new("keys", &base);
    let listing = list_file(&file.0, None).unwrap();
    assert_eq!(listing.annots, session(&base, None).annotations());
    assert_eq!(listing.pages, 1);
    assert_eq!(listing.stamp, file_stamp(&file.0));
    assert!(listing.annots.len() > 5);
}

/// A damaged file is listed, read only; a file that is no PDF is not.
#[test]
fn a_damaged_file_is_listed_read_only() {
    let mut bytes = comments();
    // The table is not where the file says: it has to be rebuilt.
    let at = bytes.windows(9).rposition(|w| w == b"startxref").unwrap() + 10;
    bytes.truncate(at);
    bytes.extend_from_slice(b"999999\n%%EOF\n");
    let file = TempFile::new("damaged", &bytes);
    assert_eq!(
        EditSession::load(bytes.clone(), None).map(|_| ()),
        Err(EditError::Damaged)
    );
    let listing = list_file(&file.0, None).unwrap();
    assert!(!listing.annots.is_empty());
    assert!(listing.annots.iter().all(|l| l.access == Access::View));
    let junk = TempFile::new("junk", b"junk");
    assert!(list_file(&junk.0, None).is_err());
}

/// The comments of an encrypted file are read as plain text with its password.
#[test]
fn an_encrypted_file_is_listed_with_its_password() {
    let base = encrypted(true, "heslo", Permissions::all());
    let mut changed = session(&base, Some("heslo"));
    let mut markup = Markup {
        page: 0,
        kind: MarkupKind::Highlight,
        quads: vec![rect(10.0, 10.0, 60.0, 22.0).into()],
        color: [255, 238, 88],
        comment: "tajné".into(),
    };
    changed
        .apply(None, Some(Annot::Markup(markup.clone())))
        .unwrap();
    let file = TempFile::new("encrypted", &whole(&mut changed));
    let listing = list_file(&file.0, Some("heslo")).unwrap();
    let [listed] = &listing.annots[..] else {
        panic!("{listing:?}");
    };
    // Written and read back: the quads may differ by rounding.
    let Annot::Markup(read) = &listed.annot else {
        panic!("{listed:?}");
    };
    markup.quads.clone_from(&read.quads);
    assert_eq!(listed.annot, Annot::Markup(markup));
    assert!(list_file(&file.0, None).is_err());
}

/// Prints how the comments of a real file are written and read (run by hand): set `PROBE_PDF` and
/// run `cargo test probe_comments -- --ignored --nocapture`.
#[test]
#[ignore]
fn probe_comments() {
    use lopdf::{Document, Object};
    let Ok(path) = std::env::var("PROBE_PDF") else {
        return;
    };
    let bytes = std::fs::read(path).unwrap();
    for listed in session(&bytes, None).annotations() {
        println!("{} {:?} {:?}", listed.key, listed.access, listed.annot);
        println!("   reply to {:?}", listed.meta.parent);
    }
    let doc = Document::load_mem(&bytes).unwrap();
    let get = |o: &Object| doc.dereference(o).map(|(_, o)| o.clone()).ok();
    for (number, id) in doc.get_pages() {
        let page = doc.get_dictionary(id).unwrap();
        println!("page {number}: /Rotate {:?}", page.get(b"Rotate").ok());
        let Some(Object::Array(annots)) = page.get(b"Annots").ok().and_then(get) else {
            continue;
        };
        for object in &annots {
            let Some(Object::Dictionary(dict)) = get(object) else {
                continue;
            };
            print!("  {:?}", object.as_reference().ok());
            // No author, name or date: this output may be quoted.
            for key in [
                "Subtype",
                "F",
                "Rect",
                "QuadPoints",
                "C",
                "CA",
                "ca",
                "IT",
                "IRT",
                "RT",
                "Popup",
                "Parent",
                "Name",
                "State",
                "StateModel",
                "Open",
                "BM",
            ] {
                if let Ok(value) = dict.get(key.as_bytes()) {
                    print!(" /{key} {value:?}");
                }
            }
            println!();
            println!(
                "    other keys: {:?}",
                dict.iter()
                    .map(|(k, _)| String::from_utf8_lossy(k).into_owned())
                    .collect::<Vec<_>>()
            );
            let normal = match dict.get(b"AP").ok().and_then(get) {
                Some(Object::Dictionary(ap)) => ap.get(b"N").ok().and_then(get),
                _ => None,
            };
            let Some(Object::Stream(stream)) = normal else {
                continue;
            };
            let content = stream
                .decompressed_content()
                .unwrap_or_else(|_| stream.content.clone());
            println!(
                "    AP BBox {:?} Matrix {:?}",
                stream.dict.get(b"BBox").ok(),
                stream.dict.get(b"Matrix").ok()
            );
            let states = match stream.dict.get(b"Resources").ok().and_then(get) {
                Some(Object::Dictionary(res)) => res.get(b"ExtGState").ok().and_then(get),
                _ => None,
            };
            if let Some(Object::Dictionary(states)) = states {
                for (name, state) in states.iter() {
                    let name = String::from_utf8_lossy(name);
                    println!("    gs {name}: {:?}", get(state));
                }
            }
            let text = String::from_utf8_lossy(&content);
            println!(
                "    AP: {}",
                text.chars()
                    .take(400)
                    .collect::<String>()
                    .replace('\n', " | ")
            );
        }
    }
}

/// A reply with a review state (#69): written with `/IRT`, `/RT`, `/State` and `/StateModel`, read
/// back under its parent, and undone and redone.
#[test]
fn a_reply_with_a_review_state_is_written_and_read_back() {
    use crate::pdf::annot::StickyNote;
    let sticky = |comment: &str| StickyNote {
        page: 0,
        rect: rect(30.0, 40.0, 50.0, 58.0),
        color: [255, 220, 0],
        comment: comment.into(),
        state: String::new(),
        parent: None,
    };
    let base = by_hand("", &[], 0);
    let mut s = session(&base, None);
    let parent = s
        .apply(None, Some(Annot::Note(sticky("question"))))
        .unwrap();
    let reply = StickyNote {
        parent: Some(parent.key),
        state: "Accepted".into(),
        ..sticky("")
    };
    let applied = s.apply(None, Some(Annot::Note(reply))).unwrap();
    assert_eq!(s.meta_of(applied.key).unwrap().parent, Some(parent.key));
    s.revert(std::slice::from_ref(&applied));
    s.apply(Some(applied.key), applied.after.clone()).unwrap();
    let bytes = whole(&mut s);

    let again = session(&bytes, None);
    let listed = again.annotations();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[1].meta.parent, Some(listed[0].key));
    let Annot::Note(StickyNote { state, .. }) = &listed[1].annot else {
        panic!("a note")
    };
    assert_eq!(state, "Accepted");
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("/IRT") && text.contains("/StateModel"));
    if let (Some(before), Some(after)) = (look(&base, None, 0), look(&bytes, None, 0)) {
        assert_eq!(after.annots, before.annots + 2);
    }
}
