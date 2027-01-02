//! Editing through the whole engine and the worker. Skipped without `pdfium.dll`.

use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use eframe::egui::FontDefinitions;

use super::super::PdfiumBackend;
use super::*;
use crate::pdf::annot::{Annot, FreeText};
use crate::pdf::appearance::Font;
use crate::pdf::composite::Composite;
use crate::pdf::dark::Dark;
use crate::pdf::edit::{Change, load_file};
use crate::pdf::pdfium::lock_engine;
use crate::pdf::service::{PdfService, Response};
#[cfg(windows)]
use crate::pdf::text::TextLine;
use crate::pdf::text::TextRect;
use crate::pdf::{PdfBackend, RenderSpec, Tile};

const PAGE: &str = "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]>>endobj
";

/// A one-page file with a correct cross-reference table (a session refuses a rebuilt one).
fn file() -> Vec<u8> {
    let mut out = PAGE.as_bytes().to_vec();
    let at = |needle: &str| PAGE.find(needle).unwrap();
    let offsets = [at("1 0 obj"), at("2 0 obj"), at("3 0 obj")];
    let xref = out.len();
    out.extend_from_slice(b"xref\n0 4\n0000000000 65535 f \n");
    for offset in offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    let trailer = format!("trailer\n<</Size 4/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n");
    out.extend_from_slice(trailer.as_bytes());
    out
}

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let name = format!("mmpdfedit-edit-{name}-{}.pdf", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, file()).unwrap();
        Self(path)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn font() -> Font {
    let fonts = FontDefinitions::default();
    let bytes = fonts.font_data["Ubuntu-Light"]
        .font
        .as_ref()
        .as_ref()
        .to_vec();
    Font::new(Arc::new(bytes), 0).unwrap()
}

fn add(text: &str) -> EditOp {
    EditOp::Apply {
        changes: vec![Change {
            key: None,
            after: Some(Annot::Text(FreeText {
                page: 0,
                rect: TextRect {
                    x0: 10.0,
                    y0: 10.0,
                    x1: 190.0,
                    y1: 40.0,
                },
                text: text.into(),
                font: font().name().into(),
                size: 16.0,
                color: [0; 3],
                fill: None,
                border: None,
                callout: None,
            })),
        }],
        fonts: vec![font()],
        author: String::new(),
    }
}

/// Dark pixels of the page, rendered like a tile of the view.
fn ink(backend: &mut PdfiumBackend, doc: u64) -> usize {
    let spec = RenderSpec {
        doc,
        page: 0,
        width: 200,
        height: 100,
        tile: Tile {
            x: 0,
            y: 0,
            w: 200,
            h: 100,
        },
        dark: Dark::Off,
        revision: 0,
        turn: crate::pageview::Turn::R0,
    };
    let bitmap = backend.render(&spec).unwrap();
    bitmap.rgba.chunks(4).filter(|p| p[0] < 128).count()
}

fn backend() -> Option<PdfiumBackend> {
    PdfiumBackend::load()
        .inspect_err(|e| eprintln!("skipped, no PDFium: {e}"))
        .ok()
}

#[test]
fn an_added_text_appears_in_a_tile_and_can_be_hidden() {
    let _engine = lock_engine();
    let Some(mut backend) = backend() else {
        return;
    };
    let temp = Temp::new("tile");
    backend.open(1, &temp.0, None).unwrap();
    assert_eq!(ink(&mut backend, 1), 0);
    // Not before the session is there.
    assert_eq!(
        backend.edit(1, &add("x")).unwrap_err(),
        EditError::NoSuchTarget
    );
    backend
        .edit_install(1, load_file(&temp.0, None).unwrap())
        .unwrap();
    let edited = backend.edit(1, &add("Ahoj žaba")).unwrap();
    assert_eq!(edited.pages, [0]);
    let key = edited.applied[0].key;
    let with_text = ink(&mut backend, 1);
    assert!(with_text > 50, "{with_text}");

    backend.edit(1, &EditOp::Hide(Some(key))).unwrap();
    assert_eq!(ink(&mut backend, 1), 0);
    // The saved bytes hold the hidden text.
    let snapshot = backend.snapshot(1).unwrap();
    assert!(!snapshot.tail.is_empty());
    assert_eq!(ink(&mut backend, 1), 0);
    backend.edit(1, &EditOp::Hide(None)).unwrap();
    assert_eq!(ink(&mut backend, 1), with_text);

    // The caches are dropped: the changes stay, though the file on disk is gone.
    std::fs::remove_file(&temp.0).unwrap();
    backend.engine.min_pages = 1;
    backend.engine.cache_limit = 0;
    assert_eq!(ink(&mut backend, 1), with_text);
    assert!(backend.engine.reopens > 0);
    assert_eq!(ink(&mut backend, 1), with_text);
    backend.close(1);
    assert!(backend.edits.is_empty());
}

#[test]
fn a_file_changed_on_disk_is_not_edited() {
    let _engine = lock_engine();
    let Some(mut backend) = backend() else {
        return;
    };
    let temp = Temp::new("changed");
    backend.open(2, &temp.0, None).unwrap();
    let mut longer = file();
    longer.extend_from_slice(b"% more\n");
    std::fs::write(&temp.0, longer).unwrap();
    let loaded = load_file(&temp.0, None).unwrap();
    assert_eq!(
        backend.edit_install(2, loaded).unwrap_err(),
        EditError::Changed
    );
}

/// A list read from the file is checked against the file PDFium shows; with a session the
/// session's list is the answer (#13).
#[test]
fn a_listing_is_checked_against_the_document() {
    let _engine = lock_engine();
    let Some(mut backend) = backend() else {
        return;
    };
    let temp = Temp::new("listing");
    let listing = || crate::pdf::edit::list_file(&temp.0, None).unwrap();
    assert_eq!(
        backend.listed(3, listing()).unwrap_err(),
        EditError::NoSuchTarget
    );
    backend.open(3, &temp.0, None).unwrap();
    assert_eq!(backend.listed(3, listing()).unwrap(), listing());
    let mut other = listing();
    other.pages = 2;
    assert_eq!(backend.listed(3, other).unwrap_err(), EditError::Mismatch);
    let mut older = listing();
    older.stamp = None;
    assert_eq!(backend.listed(3, older).unwrap_err(), EditError::Changed);
    backend
        .edit_install(3, load_file(&temp.0, None).unwrap())
        .unwrap();
    backend.edit(3, &add("mine")).unwrap();
    // The file on disk has none; the session has the new one.
    let answer = backend.listed(3, listing()).unwrap();
    assert_eq!(answer.annots.len(), 1);
    assert!(listing().annots.is_empty());
}

/// Marked text of a session is printed with the annotations and left out without them (#13):
/// through the "Microsoft Print to PDF" driver into a file. Skipped without PDFium or the driver.
#[cfg(windows)]
#[test]
fn marked_text_is_printed_with_the_annotations() {
    use crate::pdf::annot::{Markup, MarkupKind};
    use crate::print::{PrintSettings, Scaling, layout::Side};
    const DRIVER: &str = "Microsoft Print to PDF";
    let _engine = lock_engine();
    let Some(mut backend) = backend() else {
        return;
    };
    if !crate::pdf::winprint::list_printers()
        .iter()
        .any(|p| p == DRIVER)
    {
        eprintln!("skipped, no {DRIVER}");
        return;
    }
    let temp = Temp::new("print-marks");
    backend.open(5, &temp.0, None).unwrap();
    backend
        .edit_install(5, load_file(&temp.0, None).unwrap())
        .unwrap();
    let highlight = Annot::Markup(Markup {
        page: 0,
        kind: MarkupKind::Highlight,
        quads: vec![TextLine::from(TextRect {
            x0: 10.0,
            y0: 10.0,
            x1: 190.0,
            y1: 90.0,
        })],
        color: [255, 238, 88],
        comment: String::new(),
    });
    let op = EditOp::Apply {
        changes: vec![Change {
            key: None,
            after: Some(highlight),
        }],
        fonts: Vec::new(),
        author: String::new(),
    };
    backend.edit(5, &op).unwrap();
    for (id, annotations) in [(11, true), (12, false)] {
        let name = format!("mmpdfedit-print-marks-{id}-{}.pdf", std::process::id());
        let out = std::env::temp_dir().join(name);
        let settings = PrintSettings {
            printer: DRIVER.into(),
            devmode: Vec::new(),
            scaling: Scaling::Fit,
            sheet: Default::default(),
            annotations,
            auto_rotate: true,
            grey: false,
            ask_sides: false,
            job_name: "MM PdfEdit test".into(),
            output: Some(out.clone()),
        };
        backend.print_start_threaded(id, 5, &settings).unwrap();
        backend.print_side(id, &Side::single(Some(0))).unwrap();
        backend.print_end(id).unwrap();
        let doc = id + 100;
        let info = backend.open(doc, &out, None).unwrap();
        let (w, h) = (
            info.pages[0].width as u32 / 4,
            info.pages[0].height as u32 / 4,
        );
        let spec = RenderSpec {
            doc,
            page: 0,
            width: w,
            height: h,
            tile: Tile { x: 0, y: 0, w, h },
            dark: Dark::Off,
            revision: 0,
            turn: crate::pageview::Turn::R0,
        };
        let bitmap = backend.render(&spec).unwrap();
        let yellow = bitmap
            .rgba
            .chunks(4)
            .filter(|p| p[0] > 200 && p[1] > 200 && p[2] < 150)
            .count();
        backend.close(doc);
        let _ = std::fs::remove_file(&out);
        assert_eq!(yellow > 100, annotations, "{yellow} yellow pixels");
    }
}

/// The way the program does it: the session is read on its own thread, edits are answered in order.
#[test]
fn the_worker_prepares_and_edits() {
    let _engine = lock_engine();
    if backend().is_none() {
        return;
    }
    let temp = Temp::new("worker");
    let mut service = PdfService::start(PdfiumBackend::load, || {});
    let doc = service.open(temp.0.clone(), None);
    service.prepare_edit(doc);
    let wait = |wanted: fn(&Response) -> bool| {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            while let Some(answer) = service.poll() {
                if wanted(&answer) {
                    return answer;
                }
            }
            assert!(Instant::now() < end, "no answer");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let ready = wait(|r| matches!(r, Response::EditReady { .. }));
    assert!(matches!(ready, Response::EditReady { result: Ok(_), .. }));
    service.edit(doc, add("one"));
    service.edit(doc, add("two"));
    service.snapshot(doc);
    let first = wait(|r| matches!(r, Response::Edited { .. }));
    let second = wait(|r| matches!(r, Response::Edited { .. }));
    let key = |r: &Response| match r {
        Response::Edited { result, .. } => result.as_ref().unwrap().applied[0].key,
        _ => unreachable!(),
    };
    assert!(key(&first) < key(&second));
    let Response::Snapshot { result, .. } = wait(|r| matches!(r, Response::Snapshot { .. })) else {
        unreachable!()
    };
    assert!(!result.unwrap().tail.is_empty());
}

/// A signed version (#173): there is no session, so the worker refuses every change, also after the
/// file was "written" somewhere else.
#[test]
fn a_document_opened_read_only_is_never_changed() {
    let _engine = lock_engine();
    if backend().is_none() {
        return;
    }
    let temp = Temp::new("read-only");
    let mut service = PdfService::start(PdfiumBackend::load, || {});
    let doc = service.open_read_only(temp.0.clone(), None);
    service.prepare_edit(doc);
    service.edit(doc, add("one"));
    service.snapshot(doc);
    let end = Instant::now() + Duration::from_secs(10);
    let (mut refused, mut edited) = (false, false);
    loop {
        assert!(Instant::now() < end, "no answer");
        match service.poll() {
            Some(Response::EditReady { result, .. }) => {
                assert_eq!(result.unwrap_err(), EditError::SignedVersion);
                refused = true;
            }
            Some(Response::Edited { result, .. }) => {
                assert!(result.is_err());
                edited = true;
            }
            Some(Response::Snapshot { result, .. }) => {
                // The file as it is.
                let snapshot = result.unwrap();
                assert!(snapshot.tail.is_empty() && snapshot.file.is_some());
                break;
            }
            Some(_) => {}
            None => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    assert!(refused && edited);
}

#[test]
fn a_read_goes_on_from_the_base_into_the_update() {
    let mut both = Composite::new(Arc::new(b"abc".to_vec().into()), Arc::new(b"defg".to_vec()));
    let mut buffer = [0; 5];
    assert_eq!(both.read(&mut buffer).unwrap(), 5);
    assert_eq!(&buffer, b"abcde");
    assert_eq!(both.read(&mut buffer).unwrap(), 2);
    assert_eq!(&buffer[..2], b"fg");
    both.seek(SeekFrom::End(-2)).unwrap();
    assert_eq!(both.read(&mut buffer).unwrap(), 2);
    assert_eq!(both.read(&mut buffer).unwrap(), 0);
}

/// The pages of a group are all checked before anything is changed.
#[test]
fn a_group_with_a_missing_page_changes_nothing() {
    let _engine = lock_engine();
    let Some(mut backend) = backend() else {
        return;
    };
    let temp = Temp::new("group");
    backend.open(3, &temp.0, None).unwrap();
    backend
        .edit_install(3, load_file(&temp.0, None).unwrap())
        .unwrap();
    let EditOp::Apply {
        mut changes,
        fonts,
        author,
    } = add("one")
    else {
        panic!("not a change");
    };
    let mut elsewhere = changes[0].clone();
    if let Some(Annot::Text(note)) = &mut elsewhere.after {
        note.page = 1;
    }
    changes.push(elsewhere);
    let op = EditOp::Apply {
        changes,
        fonts,
        author,
    };
    let refused = backend.edit(3, &op);
    assert_eq!(refused.unwrap_err(), EditError::NoSuchTarget);
    assert_eq!(ink(&mut backend, 3), 0);
    assert!(backend.snapshot(3).unwrap().tail.is_empty());

    backend.edit(3, &add("Ahoj")).unwrap();
    assert!(ink(&mut backend, 3) > 20);
}

/// A file of `n` pages, the page `i` is `100 + 10 i` points wide (so the pages can be told apart),
/// with a correct cross-reference table.
fn pages_file(n: usize) -> Vec<u8> {
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    let kids: String = (0..n).map(|i| format!("{} 0 R ", 3 + i)).collect();
    let mut bodies = vec![
        "<</Type/Catalog/Pages 2 0 R>>".to_owned(),
        format!("<</Type/Pages/Kids[{kids}]/Count {n}>>"),
    ];
    for i in 0..n {
        bodies.push(format!(
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 {} 100]>>",
            100 + 10 * i
        ));
    }
    for (i, body) in bodies.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", i + 1).as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).as_bytes(),
    );
    for offset in &offsets {
        out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    let trailer = format!(
        "trailer\n<</Size {}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n",
        offsets.len() + 1
    );
    out.extend_from_slice(trailer.as_bytes());
    out
}

fn width_of(backend: &PdfiumBackend, doc: u64, page: i32) -> f32 {
    let document = backend.engine.docs.get(&doc).unwrap();
    document.pages().page_size(page).unwrap().width().value
}

#[test]
fn deleting_and_turning_pages_in_the_worker_and_after_a_cache_trim() {
    use crate::pdf::edit::{PageOp, PageState};
    let _engine = lock_engine();
    let Some(mut backend) = backend() else {
        return;
    };
    let path = std::env::temp_dir().join(format!("mmpdfedit-pages-{}.pdf", std::process::id()));
    std::fs::write(&path, pages_file(4)).unwrap();
    backend.open(1, &path, None).unwrap();
    backend
        .edit_install(1, load_file(&path, None).unwrap())
        .unwrap();

    let edited = backend
        .edit(1, &EditOp::Pages(PageOp::Delete { pages: vec![0, 2] }))
        .unwrap();
    let reorganised = edited.reorganised.unwrap();
    // Pages 1 and 3 are left, in that order, and keep their pictures.
    assert_eq!(reorganised.from, vec![Some(1), Some(3)]);
    assert_eq!(reorganised.sizes, vec![(110.0, 100.0), (130.0, 100.0)]);
    assert_eq!(backend.engine.docs.get(&1).unwrap().pages().len(), 2);
    assert_eq!(width_of(&backend, 1, 1), 130.0);

    let turned = backend
        .edit(
            1,
            &EditOp::Pages(PageOp::Rotate {
                pages: vec![1],
                quarters: 1,
            }),
        )
        .unwrap();
    assert_eq!(turned.reorganised.unwrap().from, vec![Some(0), None]);
    assert_eq!((width_of(&backend, 1, 1) as u32, 100), (100, 100));

    // The engine's caches are dropped from memory, with the pages as they are now (#26).
    backend.engine.cache_limit = 0;
    backend.engine.min_pages = 1;
    let before = backend.engine.reopens;
    let spec = RenderSpec {
        doc: 1,
        page: 1,
        width: 100,
        height: 130,
        tile: Tile {
            x: 0,
            y: 0,
            w: 100,
            h: 130,
        },
        dark: Dark::Off,
        revision: 0,
        turn: crate::pageview::Turn::R0,
    };
    backend.render(&spec).unwrap();
    assert!(
        backend.engine.reopens > before,
        "the document was not reopened"
    );
    assert_eq!(backend.engine.docs.get(&1).unwrap().pages().len(), 2);
    assert_eq!(width_of(&backend, 1, 1), 100.0);

    // Moving: the pages are shown in the new order (the widths tell them apart).
    let moved = backend
        .edit(
            1,
            &EditOp::Pages(PageOp::Move {
                pages: vec![0],
                to: 2,
            }),
        )
        .unwrap();
    assert_eq!(moved.reorganised.unwrap().from, vec![Some(1), Some(0)]);
    assert_eq!(width_of(&backend, 1, 0), 100.0);
    assert_eq!(width_of(&backend, 1, 1), 110.0);

    // Undo is the old state again; a state that names no page of the session is refused.
    let state = PageState::identity(4);
    let back = backend.edit(1, &EditOp::Pages(PageOp::Set(state))).unwrap();
    assert_eq!(back.reorganised.unwrap().sizes.len(), 4);
    let wrong = PageState {
        order: vec![9],
        ..PageState::default()
    };
    assert!(backend.edit(1, &EditOp::Pages(PageOp::Set(wrong))).is_err());
    assert_eq!(backend.engine.docs.get(&1).unwrap().pages().len(), 4);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn inserting_pages_in_the_worker_and_after_a_cache_trim() {
    use crate::pdf::edit::{ImportSet, PageOp};
    let _engine = lock_engine();
    let Some(mut backend) = backend() else {
        return;
    };
    let path = std::env::temp_dir().join(format!("mmpdfedit-insert-{}.pdf", std::process::id()));
    std::fs::write(&path, pages_file(3)).unwrap();
    backend.open(1, &path, None).unwrap();
    backend
        .edit_install(1, load_file(&path, None).unwrap())
        .unwrap();

    let blank = backend
        .edit(1, &EditOp::Pages(PageOp::Blank { at: 1 }))
        .unwrap();
    let reorganised = blank.reorganised.unwrap();
    assert_eq!(reorganised.from, vec![Some(0), None, Some(1), Some(2)]);
    assert_eq!(reorganised.sizes[1], (100.0, 100.0));
    assert_eq!(width_of(&backend, 1, 1), 100.0);

    // Pages of another file, at the end.
    let other = pages_file(4);
    let set = std::sync::Arc::new(ImportSet::from_file(&other, None, &[3, 1]).unwrap());
    let inserted = backend
        .edit(1, &EditOp::Pages(PageOp::Insert { set, at: 4 }))
        .unwrap();
    assert_eq!(
        inserted.reorganised.unwrap().sizes.len(),
        6,
        "three pages, a blank one and two more"
    );
    assert_eq!(width_of(&backend, 1, 4), 130.0);
    assert_eq!(width_of(&backend, 1, 5), 110.0);

    // From memory again: the inserted pages are still there.
    backend.engine.cache_limit = 0;
    backend.engine.min_pages = 1;
    let before = backend.engine.reopens;
    let spec = RenderSpec {
        doc: 1,
        page: 5,
        width: 110,
        height: 100,
        tile: Tile {
            x: 0,
            y: 0,
            w: 110,
            h: 100,
        },
        dark: Dark::Off,
        revision: 0,
        turn: crate::pageview::Turn::R0,
    };
    backend.render(&spec).unwrap();
    assert!(
        backend.engine.reopens > before,
        "the document was not reopened"
    );
    assert_eq!(backend.engine.docs.get(&1).unwrap().pages().len(), 6);
    assert_eq!(width_of(&backend, 1, 4), 130.0);
    let _ = std::fs::remove_file(&path);
}

/// A page without comments is told so without reading the file (#70); one with a text box says 1.
#[test]
fn a_page_says_whether_it_has_comments() {
    let _engine = lock_engine();
    let Some(mut backend) = backend() else {
        return;
    };
    let temp = Temp::new("count");
    backend.open(1, &temp.0, None).unwrap();
    assert_eq!(backend.annotation_count(1, 0), Ok(0));
    assert!(backend.annotation_count(1, 5).is_err());
    backend
        .edit_install(1, load_file(&temp.0, None).unwrap())
        .unwrap();
    backend.edit(1, &add("x")).unwrap();
    assert_eq!(backend.annotation_count(1, 0), Ok(1));
    backend.close(1);
}

/// #80: the labels of the pages come with the answer to a page operation, as the engine reads them
/// from the document with the changes.
#[test]
fn the_labels_follow_the_pages_of_an_operation() {
    use crate::pdf::edit::PageOp;
    let _engine = lock_engine();
    let Some(mut backend) = backend() else {
        return;
    };
    let path = std::env::temp_dir().join(format!("mmpdfedit-labels-{}.pdf", std::process::id()));
    std::fs::write(&path, crate::pdf::edit::label_tests::numbered()).unwrap();
    let info = backend.open(1, &path, None).unwrap();
    assert_eq!(info.labels, ["i", "ii", "iii", "1", "2"]);
    backend
        .edit_install(1, load_file(&path, None).unwrap())
        .unwrap();
    let edited = backend
        .edit(1, &EditOp::Pages(PageOp::Delete { pages: vec![0] }))
        .unwrap();
    assert_eq!(edited.reorganised.unwrap().labels, ["ii", "iii", "1", "2"]);
    let _ = std::fs::remove_file(&path);
}

/// #107: the labels that are set are what the engine reads, in every style, past the letter Z: the
/// preview of Number Pages (`format_label`) is what a viewer shows.
#[test]
fn set_labels_are_shown_as_the_preview_said() {
    use crate::pdf::edit::{LabelRange, LabelStyle, PageOp, format_label, label_text_bytes};
    let _engine = lock_engine();
    let Some(mut backend) = backend() else {
        return;
    };
    let path = std::env::temp_dir().join(format!("mmpdfedit-number-{}.pdf", std::process::id()));
    std::fs::write(&path, crate::pdf::edit::label_tests::numbered()).unwrap();
    backend.open(1, &path, None).unwrap();
    backend
        .edit_install(1, load_file(&path, None).unwrap())
        .unwrap();
    let styles = [
        Some(LabelStyle::Decimal),
        Some(LabelStyle::LowerRoman),
        Some(LabelStyle::UpperRoman),
        Some(LabelStyle::LowerLetters),
        Some(LabelStyle::UpperLetters),
    ];
    let range = |start, style, prefix: &str, first| LabelRange {
        start,
        style,
        prefix: label_text_bytes(prefix),
        first,
    };
    let mut sets: Vec<Vec<LabelRange>> = styles
        .iter()
        .map(|&style| {
            vec![
                range(0, style, "", 25),
                range(3, style, "Príloha (ž) ", 1999),
            ]
        })
        .collect();
    sets.push(vec![range(0, None, "Obálka", 1)]);
    for ranges in sets {
        let edited = backend
            .edit(1, &EditOp::Pages(PageOp::SetLabels(ranges.clone())))
            .unwrap();
        let done = edited.reorganised.unwrap();
        let expected: Vec<String> = (0..5).map(|page| format_label(&ranges, page)).collect();
        assert_eq!(done.labels, expected);
        assert_eq!(done.label_ranges, ranges);
    }
    let _ = std::fs::remove_file(&path);
}

/// The document information goes through the worker (#91): the engine shows it afterwards and the
/// saved bytes hold it.
#[test]
fn the_document_information_is_edited_through_the_engine() {
    use crate::pdf::edit::InfoFields;
    let _engine = lock_engine();
    let Some(mut backend) = backend() else {
        return;
    };
    let temp = Temp::new("info");
    backend.open(7, &temp.0, None).unwrap();
    backend
        .edit_install(7, load_file(&temp.0, None).unwrap())
        .unwrap();
    let fields = InfoFields {
        title: "Žltý kôň".into(),
        author: "Ján".into(),
        ..Default::default()
    };
    let edited = backend.edit(7, &EditOp::Info(fields.clone())).unwrap();
    let change = edited.info.expect("the change is answered");
    assert_eq!(change.after, fields);
    let shown = backend.properties(7).unwrap();
    assert_eq!(
        (shown.title.as_str(), shown.author.as_str()),
        ("Žltý kôň", "Ján")
    );
    assert!(!backend.snapshot(7).unwrap().tail.is_empty());
    // Back to the file's values: no tail.
    backend.edit(7, &EditOp::Info(change.before)).unwrap();
    assert!(backend.snapshot(7).unwrap().tail.is_empty());
}

/// The outline goes through the worker (#94): the engine answers the outline of the session,
/// page numbers follow a page operation, and going back leaves no update.
#[test]
fn the_outline_is_edited_through_the_engine() {
    use crate::pdf::edit::PageOp;
    use crate::pdf::edit::outline::{OutlineNode, OutlineTarget};
    let _engine = lock_engine();
    let Some(mut backend) = backend() else {
        return;
    };
    let path = std::env::temp_dir().join(format!("mmpdfedit-outline-{}.pdf", std::process::id()));
    std::fs::write(&path, crate::pdf::edit::label_tests::numbered()).unwrap();
    backend.open(3, &path, None).unwrap();
    let info = backend
        .edit_install(3, load_file(&path, None).unwrap())
        .unwrap();
    assert!(info.outline.is_empty());
    let tree = vec![OutlineNode::new(
        "Štvrtá",
        OutlineTarget::At { slot: 3, y: 0.0 },
    )];
    let edited = backend.edit(3, &EditOp::Outline(tree)).unwrap();
    let change = edited.outline.expect("the change is answered");
    let items = backend.outline(3).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(
        (items[0].title.as_str(), items[0].page),
        ("Štvrtá", Some(3))
    );
    // The page goes to the front: the bookmark follows it.
    backend
        .edit(
            3,
            &EditOp::Pages(PageOp::Move {
                pages: vec![3],
                to: 0,
            }),
        )
        .unwrap();
    assert_eq!(backend.outline(3).unwrap()[0].page, Some(0));
    assert!(!backend.snapshot(3).unwrap().tail.is_empty());
    backend
        .edit(
            3,
            &EditOp::Pages(PageOp::Set(edited.reorganised.map_or_else(
                || crate::pdf::edit::PageState::identity(5),
                |r| r.change.before,
            ))),
        )
        .unwrap();
    backend.edit(3, &EditOp::Outline(change.before)).unwrap();
    assert!(backend.snapshot(3).unwrap().tail.is_empty());
    backend.close(3);
    let _ = std::fs::remove_file(&path);
}
