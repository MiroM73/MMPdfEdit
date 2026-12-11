//! Pages made of scanned pictures (#17): as a file of their own, and inserted into a document.

use super::tests::{document, look, saved, session, whole};
use super::*;
use crate::scan::{ColorMode, ScanImage, ScannedPage, encode_page};

/// A picture with a dark left half and a light right half, as large as `w` x `h` at `dpi`.
fn picture(w: u32, h: u32, dpi: f32) -> ScanImage {
    let mut rgb = Vec::new();
    for _ in 0..h {
        for x in 0..w {
            rgb.extend(if x < w / 2 {
                [20, 20, 20]
            } else {
                [235, 235, 235]
            });
        }
    }
    ScanImage {
        width: w,
        height: h,
        dpi_x: dpi,
        dpi_y: dpi,
        rgb,
    }
}

fn pages(mode: ColorMode, count: usize) -> Vec<ScannedPage> {
    (0..count)
        .map(|_| encode_page(&picture(150, 200, 150.0), mode, 80).unwrap())
        .collect()
}

#[test]
fn scanned_pages_become_a_file_of_the_size_on_paper() {
    for mode in [ColorMode::Colour, ColorMode::Grey, ColorMode::BlackWhite] {
        let set = ImportSet::from_scans(pages(mode, 2));
        assert_eq!(set.len(), 2);
        let bytes = set.into_pdf().unwrap();
        let doc = Document::load_mem(&bytes).unwrap();
        assert_eq!(doc.get_pages().len(), 2);
        // 150 x 200 px at 150 dpi = 1 x 1.333 inch = 72 x 96 points.
        if let Some(seen) = look(&bytes, None, 1) {
            assert_eq!(seen.pages, 2);
            assert!((seen.size.0 - 72.0).abs() < 0.5 && (seen.size.1 - 96.0).abs() < 0.5);
            // The picture shows: the dark half is dark, the light half light (left / right).
            let width = 600usize;
            let row = &seen.bare[(seen.bare.len() / 2 / (width * 4)) * width * 4..][..width * 4];
            assert!(row[40 * 4] < 100, "{mode:?}: left is dark");
            assert!(row[(width - 40) * 4] > 150, "{mode:?}: right is light");
        }
    }
}

#[test]
fn a_different_resolution_makes_a_different_page_size() {
    let low = encode_page(&picture(150, 200, 75.0), ColorMode::Grey, 80).unwrap();
    let bytes = ImportSet::from_scans(vec![low]).into_pdf().unwrap();
    if let Some(seen) = look(&bytes, None, 0) {
        assert!((seen.size.0 - 144.0).abs() < 0.5 && (seen.size.1 - 192.0).abs() < 0.5);
    }
}

#[test]
fn scanned_pages_are_inserted_into_a_document_and_undone() {
    let base = saved(document(2, 0));
    let mut s = session(&base, None);
    let before = s.page_state().clone();
    let set = Arc::new(ImportSet::from_scans(pages(ColorMode::Colour, 2)));
    let change = s
        .apply_pages(&PageOp::Insert {
            set: set.clone(),
            at: 1,
        })
        .unwrap();
    assert_eq!(s.page_count(), 4);
    assert!(
        s.view_size(1)
            .is_some_and(|(w, h)| (w - 72.0).abs() < 0.5 && (h - 96.0).abs() < 0.5)
    );
    let bytes = whole(&mut s);
    if let Some(seen) = look(&bytes, None, 2) {
        assert_eq!(seen.pages, 4);
        assert!(seen.bare.iter().any(|&b| b < 100));
    }
    s.apply_pages(&PageOp::Set(before)).unwrap();
    assert_eq!(s.page_count(), 2);
    s.apply_pages(&PageOp::Set(change.after)).unwrap();
    assert_eq!(s.page_count(), 4);
}

#[test]
fn a_turned_scanned_page_is_shown_turned() {
    let mut page = encode_page(&picture(150, 200, 150.0), ColorMode::Grey, 80).unwrap();
    page.turn = 90;
    let bytes = ImportSet::from_scans(vec![page]).into_pdf().unwrap();
    let doc = Document::load_mem(&bytes).unwrap();
    let id = *doc.get_pages().values().next().unwrap();
    assert_eq!(
        doc.get_dictionary(id)
            .unwrap()
            .get(b"Rotate")
            .unwrap()
            .as_i64()
            .unwrap(),
        90
    );
    if let Some(seen) = look(&bytes, None, 0) {
        // 72 x 96 pt turned: 96 wide, 72 high.
        assert!((seen.size.0 - 96.0).abs() < 0.5 && (seen.size.1 - 72.0).abs() < 0.5);
    }
}

/// Enhance Scans (#18) replaces pages as an insertion of the new pages before a run and a deletion of
/// the originals behind them, the last run first. Each replacement sits where its original was and
/// every step is undone by its `before` state.
#[test]
fn replacing_runs_of_pages_keeps_the_order_and_is_undone_step_by_step() {
    let base = saved(document(8, 0));
    let mut s = session(&base, None);
    let original = s.page_state().order.clone();
    assert_eq!(original.len(), 8);
    let new = |n: usize| Arc::new(ImportSet::from_scans(pages(ColorMode::Colour, n)));
    let ops = [
        PageOp::Insert { set: new(1), at: 5 },
        PageOp::Delete { pages: vec![6] },
        PageOp::Insert { set: new(2), at: 1 },
        PageOp::Delete { pages: vec![3, 4] },
    ];
    let mut changes = Vec::new();
    for op in &ops {
        changes.push(s.apply_pages(op).unwrap());
    }
    let order = s.page_state().order.clone();
    assert_eq!(order.len(), 8);
    for i in [0, 3, 4, 6, 7] {
        assert_eq!(order[i], original[i], "page {i} is the original");
    }
    for i in [1, 2, 5] {
        assert!(!original.contains(&order[i]), "page {i} is a new one");
        // The new pages are as large as the picture on paper.
        let (w, h) = s.view_size(i).unwrap();
        assert!((w - 72.0).abs() < 0.5 && (h - 96.0).abs() < 0.5);
    }
    for change in changes.iter().rev() {
        s.apply_pages(&PageOp::Set(change.before.clone())).unwrap();
    }
    assert_eq!(s.page_state().order, original);
}

fn replace(targets: &[(PageId, usize)], count: usize) -> PageOp {
    PageOp::Replace {
        targets: targets.to_vec(),
        set: Arc::new(ImportSet::from_scans(pages(ColorMode::Grey, count))),
    }
}

/// #90: the new pages stand where the old ones were, in one step that undo takes back.
#[test]
fn replacing_pages_keeps_the_order_in_one_step() {
    let base = saved(document(4, 0));
    let mut s = session(&base, None);
    let change = s.apply_pages(&replace(&[(1, 0), (2, 1)], 2)).unwrap();
    assert_eq!(s.page_count(), 4);
    let order = s.page_state().order.clone();
    assert_eq!((order[0], order[3]), (0, 3));
    assert!(order[1] >= 4 && order[2] == order[1] + 1);
    let bytes = whole(&mut s);
    assert_eq!(Document::load_mem(&bytes).unwrap().get_pages().len(), 4);
    if let Some(seen) = look(&bytes, None, 1) {
        // The size of the scan (72 x 96 points), not the 300 x 200 of the page it replaced.
        assert!((seen.size.0 - 72.0).abs() < 0.5, "{:?}", seen.size);
    }
    s.apply_pages(&PageOp::Set(change.before)).unwrap();
    assert!(!s.is_dirty() && s.tail().unwrap().bytes.is_empty());
}

/// A page that was moved meanwhile is replaced where it is now; one that is gone is skipped.
#[test]
fn a_replaced_page_is_found_by_its_slot() {
    let base = saved(document(4, 0));
    let mut s = session(&base, None);
    s.apply_pages(&PageOp::Move {
        pages: vec![1],
        to: 4,
    })
    .unwrap();
    s.apply_pages(&PageOp::Delete { pages: vec![0] }).unwrap();
    // The state is now [2, 3, 1]; slot 0 is gone, slot 1 is the last page.
    s.apply_pages(&replace(&[(0, 0), (1, 1)], 2)).unwrap();
    let order = s.page_state().order.clone();
    assert_eq!(order[..2], [2, 3]);
    assert!(order[2] >= 4);
    // Every target gone: refused, nothing changes.
    let before = s.page_state().clone();
    assert!(s.apply_pages(&replace(&[(0, 0)], 1)).is_err());
    assert_eq!(s.page_state(), &before);
}

/// The turn of the old page does not travel to the picture, and undo / redo stay valid.
#[test]
fn a_replacement_drops_the_turn_and_survives_undo_and_redo() {
    let base = saved(document(2, 0));
    let mut s = session(&base, None);
    s.apply_pages(&PageOp::Rotate {
        pages: vec![0],
        quarters: 1,
    })
    .unwrap();
    let change = s.apply_pages(&replace(&[(0, 0)], 1)).unwrap();
    assert!(s.page_state().turn.is_empty());
    s.apply_pages(&PageOp::Set(change.before.clone())).unwrap();
    assert_eq!(s.page_state().turn.get(&0), Some(&90));
    s.apply_pages(&PageOp::Set(change.after)).unwrap();
    assert!(s.page_state().turn.is_empty());
}
