//! Tests of the marks on pages (#106): what the engine reads back, removing them again (also from
//! a saved file, also when another program joined the streams), undo, turned and cropped pages,
//! and the layers of a file that has some already.

use std::sync::Arc;
use std::time::Instant;

use lopdf::content::Content;
use lopdf::{Dictionary, Document, Object, Stream, dictionary};

use super::insert_tests::text_of;
use super::tests::{document, font, look, note, saved, session, whole};
use super::*;
use crate::pdf::marks::{Mark, MarkKind, MarkLook, Place};

fn look_of(kind: MarkKind) -> Arc<MarkLook> {
    Arc::new(MarkLook {
        kind,
        font: font(),
        size: 120,
        color: [0, 0, 0],
        opacity: if kind == MarkKind::Watermark { 40 } else { 100 },
        margin: [200, 100],
        angle: 45,
        behind: false,
        image: None,
    })
}

fn mark(kind: MarkKind, text: &str) -> Mark {
    let place = if kind == MarkKind::Watermark {
        Place::Middle
    } else {
        Place::BottomCentre
    };
    Mark {
        look: look_of(kind),
        texts: vec![(place, text.to_owned())],
    }
}

/// Page numbers "Strana N" (a Slovak word) on the pages `0..count`.
fn numbers(count: usize) -> PageOp {
    PageOp::Mark {
        marks: (0..count)
            .map(|p| (p, mark(MarkKind::HeaderFooter, &format!("Číslo{}", p + 1))))
            .collect(),
        replace: true,
    }
}

fn contents_of(bytes: &[u8], page: usize) -> usize {
    let doc = Document::load_mem(bytes).unwrap();
    let id = doc.get_pages().into_values().nth(page).unwrap();
    doc.get_page_contents(id).len()
}

fn text(bytes: &[u8], page: usize) -> Option<String> {
    text_of(bytes, None, page)
}

#[test]
fn three_hundred_pages_get_their_numbers_and_lose_them_after_a_save() {
    let base = saved(document(300, 0));
    let mut s = session(&base, None);
    let change = s.apply_pages(&numbers(300)).unwrap();
    assert!(s.is_dirty());
    assert!(
        change
            .after
            .same_pictures(&change.before)
            .iter()
            .all(Option::is_none)
    );
    let started = Instant::now();
    let bytes = whole(&mut s);
    eprintln!(
        "tail of 300 marked pages: {:?}, {} bytes",
        started.elapsed(),
        bytes.len() - base.len()
    );
    for page in [0, 149, 299] {
        if let Some(read) = text(&bytes, page) {
            assert!(read.contains(&format!("Číslo{}", page + 1)), "{read:?}");
        }
    }
    // Later changes of the same session keep them.
    s.apply(None, Some(note(0, "x"))).unwrap();
    assert!(whole(&mut s).len() > base.len());

    // The saved file: a new session finds the marks and takes them off.
    let mut again = session(&bytes, None);
    again
        .apply_pages(&PageOp::Unmark {
            pages: (0..300).collect(),
            kinds: MarkKind::HeaderFooter.bit(),
        })
        .unwrap();
    let cleaned = whole(&mut again);
    for page in [0, 299] {
        assert_eq!(
            contents_of(&cleaned, page),
            1,
            "only the page's own content"
        );
        if let Some(read) = text(&cleaned, page) {
            assert!(!read.contains("Číslo"), "{read:?}");
        }
    }
    // Nothing is left to take off.
    assert_eq!(
        again.apply_pages(&PageOp::Unmark {
            pages: vec![0],
            kinds: MarkKind::HeaderFooter.bit(),
        }),
        Err(EditError::Unchanged)
    );
}

#[test]
fn undo_gives_an_empty_tail_and_other_kinds_are_not_taken() {
    let base = saved(document(2, 0));
    let mut s = session(&base, None);
    let change = s.apply_pages(&numbers(2)).unwrap();
    assert_eq!(
        s.apply_pages(&PageOp::Unmark {
            pages: vec![0, 1],
            kinds: MarkKind::Watermark.bit(),
        }),
        Err(EditError::Unchanged)
    );
    s.apply_pages(&PageOp::Set(change.before)).unwrap();
    assert!(!s.is_dirty() && s.tail().unwrap().bytes.is_empty());
}

#[test]
fn kinds_are_taken_off_one_by_one_and_a_new_run_replaces_the_old() {
    let base = saved(document(1, 0));
    let mut s = session(&base, None);
    s.apply_pages(&numbers(1)).unwrap();
    s.apply_pages(&PageOp::Mark {
        marks: vec![(0, mark(MarkKind::Watermark, "Kópia"))],
        replace: true,
    })
    .unwrap();
    let both = whole(&mut s);

    // In a new session: replacing the numbers keeps the watermark of the file.
    let mut again = session(&both, None);
    again
        .apply_pages(&PageOp::Mark {
            marks: vec![(0, mark(MarkKind::HeaderFooter, "Nové7"))],
            replace: true,
        })
        .unwrap();
    let replaced = whole(&mut again);
    if let Some(read) = text(&replaced, 0) {
        assert!(read.contains("Nové7") && read.contains("Kópia"), "{read:?}");
        assert!(!read.contains("Číslo"), "{read:?}");
    }
    // The layers are listed once per kind.
    let doc = Document::load_mem(&replaced).unwrap();
    let properties = doc.catalog().unwrap().get(b"OCProperties").unwrap();
    let properties = properties.as_dict().unwrap();
    assert_eq!(
        properties.get(b"OCGs").unwrap().as_array().unwrap().len(),
        2
    );
}

#[test]
fn marks_in_streams_another_program_joined_are_cut_out() {
    let base = saved(document(1, 0));
    let mut s = session(&base, None);
    s.apply_pages(&numbers(1)).unwrap();
    let mut doc = Document::load_mem(&whole(&mut s)).unwrap();
    let id = doc.get_pages().into_values().next().unwrap();
    let joined = doc.get_page_content(id);
    assert!(Content::decode(&joined).is_ok());
    let one = doc.add_object(Stream::new(Dictionary::new(), joined));
    doc.get_object_mut(id)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("Contents", one);
    let bytes = saved(doc);

    let mut again = session(&bytes, None);
    again
        .apply_pages(&PageOp::Unmark {
            pages: vec![0],
            kinds: MarkKind::HeaderFooter.bit(),
        })
        .unwrap();
    let cleaned = whole(&mut again);
    if let (Some(read), Some(seen), Some(first)) = (
        text(&cleaned, 0),
        look(&cleaned, None, 0),
        look(&base, None, 0),
    ) {
        assert!(!read.contains("Číslo"), "{read:?}");
        assert!(
            seen.bare == first.bare,
            "the content of the page is as it was"
        );
    }
}

#[test]
fn a_mark_is_at_the_bottom_of_a_turned_and_cropped_page() {
    for rotate in [0, 90, 180, 270] {
        let base = saved(document(1, rotate));
        let mut s = session(&base, None);
        s.apply_pages(&PageOp::SetBox(vec![(
            0,
            Some(crate::pdf::text::TextRect {
                x0: 10.0,
                y0: 10.0,
                x1: 170.0,
                y1: 150.0,
            }),
        )]))
        .unwrap();
        let size = s.view_size(0).unwrap();
        let cropped = whole(&mut s);
        s.apply_pages(&numbers(1)).unwrap();
        let marked = whole(&mut s);
        let (Some(before), Some(after)) = (look(&cropped, None, 0), look(&marked, None, 0)) else {
            return;
        };
        // The rows of the render that changed: all near the bottom of the page.
        let width = 600;
        let height = before.bare.len() / 4 / width;
        let rows: Vec<usize> = (0..height)
            .filter(|y| {
                let row = y * width * 4..(y + 1) * width * 4;
                before.bare[row.clone()] != after.bare[row]
            })
            .collect();
        assert!(!rows.is_empty(), "rotate {rotate}: nothing is drawn");
        let points = |row: usize| row as f32 / height as f32 * size.1;
        assert!(
            points(rows[0]) > size.1 - 25.0,
            "rotate {rotate}: drawn at {} of {}",
            points(rows[0]),
            size.1
        );
    }
}

#[test]
fn layers_a_file_has_are_kept() {
    let mut doc = document(1, 0);
    let group = doc.add_object(dictionary! {
        "Type" => "OCG", "Name" => Object::string_literal("Theirs"),
    });
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    doc.get_object_mut(root)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set(
            "OCProperties",
            dictionary! {
                "OCGs" => vec![group.into()],
                "D" => dictionary! { "BaseState" => "OFF", "ON" => vec![group.into()] },
            },
        );
    let base = saved(doc);
    let mut s = session(&base, None);
    s.apply_pages(&numbers(1)).unwrap();
    let bytes = whole(&mut s);
    let doc = Document::load_mem(&bytes).unwrap();
    let properties = doc.catalog().unwrap().get(b"OCProperties").unwrap();
    let properties = properties.as_dict().unwrap();
    let count = |d: &Dictionary, key: &[u8]| d.get(key).unwrap().as_array().unwrap().len();
    assert_eq!(count(properties, b"OCGs"), 2);
    let shown = properties.get(b"D").unwrap().as_dict().unwrap();
    assert_eq!(count(shown, b"ON"), 2);
    // A base state of "off" does not hide the new layer.
    if let Some(read) = text(&bytes, 0) {
        assert!(read.contains("Číslo1"), "{read:?}");
    }
}

#[test]
fn a_picture_is_a_watermark_over_or_under_the_content() {
    use crate::pdf::picture::EncodedImage;
    // A black square, 8 x 8.
    let pixels = [0u8, 0, 0, 255].repeat(64);
    let image = Arc::new(EncodedImage::from_pixels(8, 8, 4, pixels, 100).unwrap());
    let base = saved(document(1, 0));
    for behind in [false, true] {
        let mut look_of_picture = (*look_of(MarkKind::Watermark)).clone();
        look_of_picture.opacity = 100;
        look_of_picture.angle = 0;
        look_of_picture.behind = behind;
        look_of_picture.image = Some((image.clone(), 40));
        let mark = Mark {
            look: Arc::new(look_of_picture),
            texts: Vec::new(),
        };
        let mut s = session(&base, None);
        s.apply_pages(&PageOp::Mark {
            marks: vec![(0, mark)],
            replace: true,
        })
        .unwrap();
        let bytes = whole(&mut s);
        if let (Some(before), Some(after)) = (look(&base, None, 0), look(&bytes, None, 0)) {
            let dark = super::tests::dark;
            assert!(
                dark(&after.bare) > dark(&before.bare) + 1000,
                "behind {behind}"
            );
        }
    }
}
