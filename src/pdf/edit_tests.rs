//! Tests of `edit.rs` and `edit_parse.rs`. The tests that compare with PDFium are skipped without
//! `pdfium.dll`.

use eframe::egui::FontDefinitions;
use lopdf::encryption::crypt_filters::{Aes128CryptFilter, Aes256CryptFilter, CryptFilter};
use lopdf::{EncryptionState, EncryptionVersion, Permissions, SaveOptions, Stream};
use pdfium_render::prelude::*;

use super::write::utf16;
use super::*;
use crate::pdf::annot::{FreeText, Markup, MarkupKind, Rotation, UserRect};
use crate::pdf::pdfium::{PdfiumBackend, lock_engine};
use crate::pdf::text::TextRect;
use lopdf::{StringFormat, dictionary};

const SLOVAK: &str = "Čťľňĺŕôžšď ČŤĽŇĹŔÔŽŠĎ";

pub(super) fn font() -> Font {
    let fonts = FontDefinitions::default();
    let bytes = fonts.font_data["Ubuntu-Light"]
        .font
        .as_ref()
        .as_ref()
        .to_vec();
    Font::new(Arc::new(bytes), 0).unwrap()
}

pub(super) fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> TextRect {
    TextRect { x0, y0, x1, y1 }
}

pub(super) fn note(page: usize, text: &str) -> Annot {
    Annot::Text(FreeText {
        page,
        rect: rect(30.0, 40.0, 190.0, 60.0),
        text: text.into(),
        font: font().name().into(),
        size: 12.0,
        color: [200, 0, 40],
        fill: None,
        border: None,
        callout: None,
    })
}

pub(super) fn text(annot: &Annot) -> &FreeText {
    annot.as_text().expect("a text box")
}

/// `pages` pages of 300 x 200 with a black square. Rotation and crop box sit on the `/Pages` node,
/// as scanners write them.
pub(super) fn document(pages: usize, rotate: i64) -> Document {
    let mut doc = Document::with_version("1.7");
    let root = doc.new_object_id();
    let mut kids = Vec::new();
    for _ in 0..pages {
        let content = doc.add_object(Stream::new(Dictionary::new(), b"40 30 60 40 re f".to_vec()));
        let page = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => root,
            "Contents" => content,
        });
        kids.push(Object::Reference(page));
    }
    let boxed = |a: i64, b: i64, c: i64, d: i64| -> Vec<Object> {
        vec![a.into(), b.into(), c.into(), d.into()]
    };
    doc.objects.insert(
        root,
        dictionary! {
            "Type" => "Pages",
            "Count" => pages as i64,
            "Kids" => kids,
            "MediaBox" => boxed(0, 0, 300, 200),
            "CropBox" => boxed(10, 10, 290, 190),
            "Rotate" => rotate,
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => root });
    doc.trailer.set("Root", catalog);
    let id = Object::String(vec![7; 16], StringFormat::Hexadecimal);
    doc.trailer.set("ID", vec![id.clone(), id]);
    doc
}

pub(super) fn saved(mut doc: Document) -> Vec<u8> {
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).unwrap();
    bytes
}

pub(super) fn modern(mut doc: Document) -> Vec<u8> {
    let mut bytes = Vec::new();
    let options = SaveOptions::builder()
        .use_object_streams(true)
        .use_xref_streams(true)
        .build();
    doc.save_with_options(&mut bytes, options).unwrap();
    bytes
}

pub(super) fn encrypted(aes256: bool, user: &str, permissions: Permissions) -> Vec<u8> {
    encrypted_with(aes256, user, permissions, |_| {})
}

/// As `encrypted`; `prepare` changes the plain document before it is encrypted.
pub(super) fn encrypted_with(
    aes256: bool,
    user: &str,
    permissions: Permissions,
    prepare: impl FnOnce(&mut Document),
) -> Vec<u8> {
    let mut doc = document(2, 0);
    prepare(&mut doc);
    let key = [9u8; 32];
    let filter: Arc<dyn CryptFilter> = if aes256 {
        Arc::new(Aes256CryptFilter)
    } else {
        Arc::new(Aes128CryptFilter)
    };
    let crypt_filters = BTreeMap::from([(b"StdCF".to_vec(), filter)]);
    let state = if aes256 {
        EncryptionState::try_from(EncryptionVersion::V5 {
            encrypt_metadata: true,
            crypt_filters,
            file_encryption_key: &key,
            stream_filter: b"StdCF".to_vec(),
            string_filter: b"StdCF".to_vec(),
            owner_password: "owner",
            user_password: user,
            permissions,
        })
    } else {
        EncryptionState::try_from(EncryptionVersion::V4 {
            document: &doc,
            encrypt_metadata: true,
            crypt_filters,
            stream_filter: b"StdCF".to_vec(),
            string_filter: b"StdCF".to_vec(),
            owner_password: "owner",
            user_password: user,
            permissions,
        })
    }
    .unwrap();
    doc.encrypt(&state).unwrap();
    saved(doc)
}

/// A file written by hand: a classic table, optionally with free entries at its end, and the
/// annotations of page 1 given as the source of the `/Annots` value.
pub(super) fn by_hand(annots: &str, objects: &[&str], free: usize) -> Vec<u8> {
    let page = format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 200]{annots}>>");
    let mut bodies = vec![
        "<</Type/Catalog/Pages 2 0 R>>",
        "<</Type/Pages/Kids[3 0 R]/Count 1>>",
        &page,
    ];
    bodies.extend_from_slice(objects);
    let mut out = b"%PDF-1.6\n".to_vec();
    let mut offsets = Vec::new();
    for (i, body) in bodies.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let size = offsets.len() + 1 + free;
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {size}\n0000000000 65535 f \n").as_bytes());
    for o in &offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    for _ in 0..free {
        out.extend_from_slice(b"0000000000 00001 f \n");
    }
    let trailer = format!("trailer\n<</Size {size}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n");
    out.extend_from_slice(trailer.as_bytes());
    out
}

pub(super) fn session(base: &[u8], password: Option<&str>) -> EditSession {
    let mut session = EditSession::load(base.to_vec(), password).unwrap();
    session.add_font(font());
    session
}

pub(super) fn whole(session: &mut EditSession) -> Vec<u8> {
    let mut bytes = session.base().to_vec();
    bytes.extend(session.tail().unwrap().bytes);
    bytes
}

/// What PDFium says about a file: the page count, and for `page` its size, the number of
/// annotations and the pixels without and with them.
pub(super) struct Seen {
    pub pages: usize,
    pub size: (f32, f32),
    pub annots: usize,
    pub bare: Vec<u8>,
    pub drawn: Vec<u8>,
}

pub(super) fn look(bytes: &[u8], password: Option<&str>, page: usize) -> Option<Seen> {
    let _engine = lock_engine();
    if let Err(e) = PdfiumBackend::load() {
        eprintln!("skipped, no PDFium: {e}");
        return None;
    }
    let pdfium = crate::pdf::pdfium::shared();
    let doc = pdfium
        .load_pdf_from_byte_slice(bytes, password)
        .expect("PDFium opens the file");
    let pages = doc.pages().len() as usize;
    let page = doc.pages().get(page as i32).unwrap();
    let render = |annotations: bool| {
        let config = PdfRenderConfig::new()
            .set_target_width(600)
            .render_annotations(annotations);
        page.render_with_config(&config).unwrap().as_rgba_bytes()
    };
    Some(Seen {
        pages,
        size: (page.width().value, page.height().value),
        annots: page.annotations().len(),
        bare: render(false),
        drawn: render(true),
    })
}

pub(super) fn dark(pixels: &[u8]) -> usize {
    pixels.chunks(4).filter(|p| p[1] < 100).count()
}

/// Adds a note to `page` and checks the update: the base stays a prefix, PDFium opens the result,
/// the page itself looks the same and the text shows. A second session on the result finds the note
/// again with its style.
fn add_and_check(base: &[u8], password: Option<&str>, page: usize) {
    let mut first = session(base, password);
    let applied = first.apply(None, Some(note(page, SLOVAK))).unwrap();
    assert_eq!(applied.before, None);
    let count = first.annot_count(page);
    let bytes = whole(&mut first);
    assert!(bytes.starts_with(base) && bytes.len() > base.len());

    let mut again = session(&bytes, password);
    let listed = again.annotations();
    let found = listed.last().expect("the note is read back");
    assert_eq!(found.access, Access::Full);
    let seen = text(&found.annot);
    let wanted = applied.after.unwrap();
    let wanted = text(&wanted);
    assert_eq!(seen.text, SLOVAK);
    assert_eq!(seen.font, wanted.font);
    assert_eq!((seen.size, seen.color), (12.0, [200, 0, 40]));
    assert_eq!((seen.fill, seen.border), (None, None));
    let off = (seen.rect.x0 - wanted.rect.x0)
        .abs()
        .max((seen.rect.y1 - wanted.rect.y1).abs());
    assert!(off < 0.01, "{:?} != {:?}", seen.rect, wanted.rect);
    assert!(!again.is_dirty() && again.tail().unwrap().bytes.is_empty());

    let (Some(before), Some(after)) = (look(base, password, page), look(&bytes, password, page))
    else {
        return;
    };
    assert_eq!(after.pages, before.pages);
    assert_eq!(after.annots, before.annots + 1);
    assert_eq!(after.annots, count);
    assert!(after.bare == before.bare, "the page itself changed");
    assert!(dark(&after.drawn) > dark(&before.drawn) + 100, "no text");
    let size = first.view_size(page).unwrap();
    assert!((size.0 - after.size.0).abs() < 0.5 && (size.1 - after.size.1).abs() < 0.5);
}

#[test]
fn a_note_is_added_to_a_classic_file_and_to_object_streams() {
    add_and_check(&saved(document(1, 0)), None, 0);
    add_and_check(&modern(document(2, 0)), None, 1);
}

#[test]
fn inherited_rotation_and_crop_box_are_used() {
    for rotate in [0, 90, 180, 270] {
        add_and_check(&saved(document(2, rotate)), None, 1);
    }
}

#[test]
fn encrypted_files_stay_encrypted() {
    for aes256 in [false, true] {
        let base = encrypted(aes256, "heslo", Permissions::all());
        add_and_check(&base, Some("heslo"), 1);
        add_and_check(&base, Some("owner"), 0);
        let mut changed = session(&base, Some("heslo"));
        changed.apply(None, Some(note(0, "tajné"))).unwrap();
        let tail = changed.tail().unwrap().bytes;
        let plain = utf16("tajné");
        let plain = plain.as_str().unwrap();
        let hex: String = plain.iter().map(|b| format!("{b:02X}")).collect();
        assert!(!String::from_utf8_lossy(&tail).contains(&hex));
    }
    assert!(EditSession::load(encrypted(true, "heslo", Permissions::all()), None).is_err());
}

/// A file that only restricts what may be done opens without a password.
#[test]
fn an_empty_user_password_needs_none() {
    add_and_check(&encrypted(false, "", Permissions::all()), None, 0);
}

#[test]
fn new_objects_do_not_reuse_free_numbers() {
    let base = by_hand("", &[], 5);
    let mut s = session(&base, None);
    s.apply(None, Some(note(0, "a"))).unwrap();
    let tail = s.tail().unwrap();
    let id = tail.ids.values().next().unwrap();
    // The file claims the numbers up to 8.
    assert!(id.0 > 8, "{id:?}");
    add_and_check(&base, None, 0);
}

#[test]
fn a_hybrid_reference_file_can_be_updated() {
    // Object 5 lives in an object stream (4) that only the table at /XRefStm (6) knows.
    let mut out = b"%PDF-1.5\n".to_vec();
    let mut offsets = BTreeMap::new();
    let mut add = |out: &mut Vec<u8>, n: usize, body: &[u8]| {
        offsets.insert(n, out.len());
        out.extend_from_slice(format!("{n} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    };
    add(&mut out, 1, b"<</Type/Catalog/Pages 2 0 R>>");
    add(&mut out, 2, b"<</Type/Pages/Kids[3 0 R]/Count 1>>");
    add(
        &mut out,
        3,
        b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 200]/Annots 5 0 R>>",
    );
    add(
        &mut out,
        4,
        b"<</Type/ObjStm/N 1/First 4/Length 6>>stream\n5 0 []\nendstream",
    );
    let stream_at = out.len();
    // One entry for object 5: type 2, in stream 4, index 0.
    out.extend_from_slice(
        b"6 0 obj\n<</Type/XRef/Size 7/W[1 2 1]/Index[5 1]/Root 1 0 R/Length 4>>stream\n",
    );
    out.extend_from_slice(&[2, 0, 4, 0]);
    out.extend_from_slice(b"\nendstream\nendobj\n");
    let xref = out.len();
    out.extend_from_slice(b"xref\n0 7\n0000000000 65535 f \n");
    for n in 1..=4 {
        out.extend_from_slice(format!("{:010} 00000 n \n", offsets[&n]).as_bytes());
    }
    out.extend_from_slice(b"0000000000 00000 f \n");
    out.extend_from_slice(format!("{stream_at:010} 00000 n \n").as_bytes());
    out.extend_from_slice(
        format!("trailer\n<</Size 7/Root 1 0 R/XRefStm {stream_at}>>\nstartxref\n{xref}\n%%EOF\n")
            .as_bytes(),
    );
    add_and_check(&out, None, 0);
}

#[test]
fn undo_goes_back_to_the_base() {
    let base = saved(document(1, 0));
    let mut s = session(&base, None);
    let added = s.apply(None, Some(note(0, "one"))).unwrap();
    assert!(s.is_dirty());
    let edited = s.apply(Some(added.key), Some(note(0, "two"))).unwrap();
    assert_eq!(text(edited.before.as_ref().unwrap()).text, "one");
    let first = s.tail().unwrap().bytes;
    // Undo, undo.
    s.apply(Some(added.key), edited.before).unwrap();
    s.apply(Some(added.key), added.before).unwrap();
    assert!(!s.is_dirty() && s.tail().unwrap().bytes.is_empty());
    assert!(s.annotations().is_empty());
    // Redo: the same key, and the same state gives an update of the same size.
    s.apply(Some(added.key), added.after).unwrap();
    s.apply(Some(added.key), edited.after).unwrap();
    assert_eq!(s.tail().unwrap().bytes.len(), first.len());
}

#[test]
fn a_group_with_a_refused_change_changes_nothing() {
    let mut s = session(&saved(document(1, 0)), None);
    let new = Change {
        key: None,
        after: Some(note(0, "one")),
    };
    let nowhere = Change {
        key: Some(999),
        after: None,
    };
    assert_eq!(
        s.apply_group(&[new.clone(), nowhere]),
        Err(EditError::NoSuchTarget)
    );
    assert!(s.annotations().is_empty() && !s.is_dirty());
    assert!(s.tail().unwrap().bytes.is_empty());

    // One annotation cannot be changed twice at once.
    let key = s.apply_group(std::slice::from_ref(&new)).unwrap()[0].key;
    let delete = Change {
        key: Some(key),
        after: None,
    };
    assert_eq!(
        s.apply_group(&[delete.clone(), delete]),
        Err(EditError::NoSuchTarget)
    );
    assert_eq!(s.annotations().len(), 1);
}

#[test]
fn a_group_over_two_pages_is_taken_back_whole() {
    let mut s = session(&saved(document(2, 0)), None);
    let on = |page| Change {
        key: None,
        after: Some(note(page, "x")),
    };
    let applied = s.apply_group(&[on(0), on(1)]).unwrap();
    assert_eq!((s.annot_count(0), s.annot_count(1)), (1, 1));
    assert!(!s.tail().unwrap().bytes.is_empty());
    s.revert(&applied);
    assert!(s.annotations().is_empty());
    assert!(s.tail().unwrap().bytes.is_empty());
}

#[test]
fn the_box_grows_with_the_text() {
    let mut s = session(&saved(document(1, 0)), None);
    let applied = s.apply(None, Some(note(0, "a\nb\nc\nd"))).unwrap();
    assert!(text(&applied.after.unwrap()).rect.y1 > 60.0 + 3.0 * 12.0);
}

const FOREIGN: &str = "<</Type/Annot/Subtype/FreeText/Rect[20 100 200 130]/Contents(Hello\\rthere)\
     /DA(/Helv 14 Tf 0 0 1 rg)/Popup 5 0 R/T(Somebody)/Custom 42>>";
const POPUP: &str = "<</Type/Annot/Subtype/Popup/Rect[0 0 10 10]/Parent 4 0 R>>";

/// The annotations of another program in every shape `/Annots` may have.
#[test]
fn foreign_annotations_are_changed_and_deleted() {
    let direct = format!("/Annots[{FOREIGN} 5 0 R]");
    let files = [
        // A direct array of references.
        by_hand("/Annots[4 0 R 5 0 R]", &[FOREIGN, POPUP], 0),
        // An indirect array.
        by_hand("/Annots 6 0 R", &[FOREIGN, POPUP, "[4 0 R 5 0 R]"], 0),
        // A dictionary written into the array.
        by_hand(&direct, &["null", POPUP], 0),
    ];
    for base in files {
        let mut s = session(&base, None);
        let listed = s.annotations();
        assert_eq!(listed.len(), 1);
        let old = listed[0].clone();
        assert_eq!(old.access, Access::Full);
        let note = text(&old.annot);
        assert_eq!(note.text, "Hello\nthere");
        assert_eq!((note.size, note.color), (14.0, [0, 0, 255]));

        // Deleted: the popup goes too.
        s.apply(Some(old.key), None).unwrap();
        assert_eq!(s.annot_count(0), 0);
        if let Some(seen) = look(&whole(&mut s), None, 0) {
            assert_eq!(seen.annots, 0);
        }
        // Undone: the file is untouched again.
        s.apply(Some(old.key), Some(old.annot.clone())).unwrap();
        assert!(s.tail().unwrap().bytes.is_empty());

        // Edited: unknown keys stay, the popup stays.
        let mut new = text(&old.annot).clone();
        new.font = font().name().into();
        new.text = SLOVAK.into();
        s.apply(Some(old.key), Some(new.into())).unwrap();
        let bytes = whole(&mut s);
        let doc = Document::load_mem(&bytes).unwrap();
        let page = doc.get_pages()[&1];
        let annots = doc.get_page_annotations(page).unwrap();
        assert_eq!(annots.len(), 2);
        assert_eq!(annots[0].get(b"Custom").unwrap().as_i64().unwrap(), 42);
        assert!(
            annots[0].has(b"Popup") && annots[0].has(b"AP"),
            "{annots:?}"
        );
        if let Some(seen) = look(&bytes, None, 0) {
            assert_eq!(seen.annots, 2);
        }
        let again = session(&bytes, None);
        assert_eq!(text(&again.annotations()[0].annot).text, SLOVAK);
    }
}

/// A text with something our appearance cannot draw is not rewritten.
#[test]
fn special_boxes_can_only_be_deleted() {
    let callout = "<</Type/Annot/Subtype/FreeText/Rect[20 100 200 130]/Contents(x)\
                   /IT/FreeTextCallout/CL[0 0 10 10]>>";
    let base = by_hand("/Annots[4 0 R]", &[callout], 0);
    let mut s = session(&base, None);
    let old = s.annotations()[0].clone();
    assert_eq!(old.access, Access::Delete);
    let mut new = text(&old.annot).clone();
    new.font = font().name().into();
    assert_eq!(
        s.apply(Some(old.key), Some(new.into())),
        Err(EditError::NotEditable)
    );
    s.apply(Some(old.key), None).unwrap();
    assert!(!s.tail().unwrap().bytes.is_empty());
}

#[test]
fn a_hidden_annotation_is_left_out_without_a_change() {
    let base = by_hand("/Annots[4 0 R]", &[FOREIGN], 0);
    let mut s = session(&base, None);
    let key = s.annotations()[0].key;
    s.hide(Some(key));
    assert!(!s.is_dirty());
    assert_eq!(s.annot_count(0), 0);
    assert!(!s.tail().unwrap().bytes.is_empty());
    s.hide(None);
    assert!(s.tail().unwrap().bytes.is_empty());
}

#[test]
fn damaged_files_are_refused() {
    let mut bytes = saved(document(1, 0));
    let at = bytes.windows(9).rposition(|w| w == b"startxref").unwrap();
    bytes.truncate(at - 40);
    let result = EditSession::load(bytes, None);
    assert!(matches!(
        result.map(|_| ()),
        Err(EditError::Damaged | EditError::Unreadable(_))
    ));
    assert!(EditSession::load(b"junk".to_vec(), None).is_err());
}

#[test]
fn a_certified_document_is_reported() {
    let certified = |p: i64| {
        let mut doc = document(1, 0);
        let signature = doc.add_object(dictionary! {
            "Reference" => vec![dictionary! {
                "TransformMethod" => "DocMDP",
                "TransformParams" => dictionary! { "P" => p },
            }.into()],
        });
        let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
        doc.get_dictionary_mut(root)
            .unwrap()
            .set("Perms", dictionary! { "DocMDP" => signature });
        session(&saved(doc), None).certified()
    };
    assert!(certified(1) && certified(2) && !certified(3));
}

#[test]
fn styles_are_read_from_strings() {
    let da = parse::default_appearance("/Helv 11 Tf 0.5 g 1 0 0 RG");
    assert_eq!((da.size, da.color), (Some(11.0), Some([128; 3])));
    assert_eq!(da.stroke, Some([255, 0, 0]));
    let ds = parse::default_style("font: 'Arial' 9.5pt; color:#00FF00; text-align:center");
    assert_eq!((ds.size, ds.color), (Some(9.5), Some([0, 255, 0])));
    assert!(ds.aligned);
    let plain = r#"<?xml version="1.0"?><body style="a:b"><p><span style="c:d">x</span></p>
                   <p><span style="c:d">y</span></p></body>"#;
    assert!(!parse::mixed_styles(plain));
    assert!(parse::mixed_styles(
        "<body><p>a <b>bold</b> word</p></body>"
    ));
    assert!(parse::mixed_styles(
        r#"<body><span style="a">x</span><span style="b">y</span></body>"#
    ));
}

#[test]
fn dates_are_written_in_universal_time() {
    let at = |s| pdf_date(UNIX_EPOCH + std::time::Duration::from_secs(s));
    assert_eq!(at(0), "D:19700101000000Z");
    assert_eq!(at(951_827_696), "D:20000229123456Z");
}

/// Measures the session of a real file (run by hand, release build): set `PROBE_PDF` and run
/// `cargo test --release probe_session -- --ignored --nocapture`.
#[test]
#[ignore]
fn probe_session() {
    let memory = || crate::pdf::pdfium::process_memory().unwrap_or(0) / 1_048_576;
    let bytes = match (std::env::var("PROBE_PDF"), std::env::var("PROBE_SYNTH_MB")) {
        (Ok(path), _) => std::fs::read(path).unwrap(),
        // A scan-like file: 300 pages of incompressible data (#64).
        (_, Ok(mb)) => synthetic_scan(300, mb.parse::<usize>().unwrap() << 20),
        _ => return,
    };
    let before = memory();
    let start = std::time::Instant::now();
    println!("read {} bytes in {:?}", bytes.len(), start.elapsed());
    let start = std::time::Instant::now();
    let mut s = session(&bytes, None);
    let copy = bytes.clone();
    drop(bytes);
    println!(
        "session: {:?}, +{} MB, {} pages",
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
        let start = std::time::Instant::now();
        let pages: Vec<usize> = (0..n).collect();
        let set = Arc::new(ImportSet::from_file(&copy, None, &pages).unwrap());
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

/// One comment of every sort, as other programs write them (made up, not taken from a file).
fn comments() -> Vec<u8> {
    let objects = [
        // 4: two lines marked, the corners in the order readers use.
        "<</Type/Annot/Subtype/Highlight/Rect[10 150 110 180]/C[1 1 0]/T(Reviewer)\
         /M(D:20260102030405Z)/Contents(Look\\rhere)\
         /QuadPoints[10 180 110 180 10 168 110 168 10 162 60 162 10 150 60 150]>>",
        // 5: the corners in the order of the specification.
        "<</Type/Annot/Subtype/Underline/Rect[10 100 110 112]\
         /QuadPoints[10 100 110 100 110 112 10 112]>>",
        // 6: marked text that runs at an angle.
        "<</Type/Annot/Subtype/StrikeOut/Rect[10 60 110 100]\
         /QuadPoints[10 60 100 80 95 95 5 75]>>",
        // 7, 8: a note and its popup.
        "<</Type/Annot/Subtype/Text/Rect[200 160 220 180]/Contents(Note)/Popup 8 0 R>>",
        "<</Type/Annot/Subtype/Popup/Rect[0 0 10 10]/Parent 7 0 R>>",
        // 9: a reply to it.
        "<</Type/Annot/Subtype/Text/Rect[200 160 220 180]/Contents(Reply)/IRT 7 0 R>>",
        // 10: a drawing.
        "<</Type/Annot/Subtype/Polygon/Rect[200 20 260 60]/Vertices[200 20 260 60 200 60]>>",
        // 11: locked, 12: its contents locked.
        "<</Type/Annot/Subtype/FreeText/Rect[10 20 100 40]/Contents(fixed)/F 132>>",
        "<</Type/Annot/Subtype/Square/Rect[10 20 100 40]/F 512>>",
        // 13 to 15: no comments, or not shown.
        "<</Type/Annot/Subtype/Link/Rect[0 0 10 10]>>",
        "<</Type/Annot/Subtype/Widget/Rect[0 0 10 10]>>",
        "<</Type/Annot/Subtype/Highlight/Rect[0 0 10 10]/F 2>>",
        // 16, 17: replies to each other.
        "<</Type/Annot/Subtype/Text/Rect[0 0 20 20]/IRT 17 0 R>>",
        "<</Type/Annot/Subtype/Text/Rect[0 0 20 20]/IRT 16 0 R>>",
    ];
    let list: String = (4..4 + objects.len())
        .map(|n| format!("{n} 0 R "))
        .collect();
    by_hand(&format!("/Annots[{list}]"), &objects, 0)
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

/// The expected places are where PDFium draws such an appearance.
#[test]
fn only_a_no_rotate_annotation_hangs_upright_on_a_turned_page() {
    let page = UserRect::new(0.0, 0.0, 300.0, 200.0);
    let doc = lopdf::Document::new();
    let at = |kind: &str, flags: i64, rotate| {
        let dict = lopdf::dictionary! {
            "Type" => "Annot",
            "Subtype" => kind,
            "F" => flags,
            "Rect" => vec![180.into(), 90.into(), 200.into(), 108.into()],
        };
        let geometry = PageGeometry::new(page, None, rotate);
        let parsed = crate::pdf::edit_parse::annotation(&doc, &dict, 0, geometry).unwrap();
        match parsed.annot {
            Annot::Note(note) => note.rect,
            Annot::Other(other) => other.rect,
            annot => panic!("{annot:?}"),
        }
    };
    for kind in ["Text", "Stamp"] {
        let upright = |rotate| at(kind, 28, rotate);
        assert_eq!(upright(Rotation::None), rect(180.0, 92.0, 200.0, 110.0));
        assert_eq!(upright(Rotation::Quarter), rect(108.0, 180.0, 128.0, 198.0));
        assert_eq!(upright(Rotation::Half), rect(120.0, 108.0, 140.0, 126.0));
        assert_eq!(
            upright(Rotation::ThreeQuarters),
            rect(92.0, 120.0, 112.0, 138.0)
        );
        let turned = |rotate| at(kind, 4, rotate);
        assert_eq!(turned(Rotation::Quarter), rect(90.0, 180.0, 108.0, 200.0));
        assert_eq!(turned(Rotation::Half), rect(100.0, 90.0, 120.0, 108.0));
        assert_eq!(
            turned(Rotation::ThreeQuarters),
            rect(92.0, 100.0, 110.0, 120.0)
        );
    }
}

/// #65: a text box with NoRotate stays upright on a turned page. It is found where PDFium draws it
/// (the places of the test above) and can only be deleted, since our appearance turns with the page.
#[test]
fn an_upright_text_box_on_a_turned_page_can_only_be_deleted() {
    let box_ = "<</Type/Annot/Subtype/FreeText/F 20/Rect[180 90 200 108]/Contents(x)\
                /DA(/Helv 12 Tf 0 g)>>";
    let flat = session(&by_hand("/Annots[4 0 R]", &[box_], 0), None);
    let found = flat.annotations()[0].clone();
    assert_eq!(found.access, Access::Full);
    assert_eq!(text(&found.annot).rect, rect(180.0, 92.0, 200.0, 110.0));

    let base = by_hand("/Rotate 90/Annots[4 0 R]", &[box_], 0);
    let mut s = session(&base, None);
    let old = s.annotations()[0].clone();
    assert_eq!(old.access, Access::Delete);
    assert_eq!(text(&old.annot).rect, rect(108.0, 180.0, 128.0, 198.0));
    let mut moved = text(&old.annot).clone();
    moved.rect = rect(10.0, 10.0, 30.0, 28.0);
    assert_eq!(
        s.apply(Some(old.key), Some(moved.into())),
        Err(EditError::NotEditable)
    );
    s.apply(Some(old.key), None).unwrap();
    assert!(s.annotations().is_empty());
}

#[path = "markup_tests.rs"]
mod markup_writing;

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
