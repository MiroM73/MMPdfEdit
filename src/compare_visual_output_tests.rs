//! The report and the marked copy of a visual comparison (#201). Pure.

use crate::compare::{Comparison, Kind, Side};
use crate::compare_comments::annotations;
use crate::compare_report::{html_report, notes, places, summary, text_report};
use crate::compare_visual::compare_visual;
use crate::compare_visual_align::Grey;
use crate::compare_visual_synth::{Edit, Scan, page, scan, thumb};
use crate::pdf::annot::Annot;
use crate::pdf::shape::Geometry;

const W: usize = 583;
const H: usize = 826;
const SIZE: (f32, f32) = (W as f32 * 0.72, H as f32 * 0.72);

/// Four pages against four pages: a changed paragraph on page 2, a page inserted before page 4.
fn result() -> Comparison {
    let ids = [1u64, 2, 3, 4];
    let older: Vec<Grey> = ids.iter().map(|&n| page(n, W, H, &[]).img).collect();
    let mut newer: Vec<Grey> = older.clone();
    newer[1] = page(2, W, H, &[Edit::Paragraph(1)]).img;
    newer.insert(3, page(90, W, H, &[]).img);
    let newer: Vec<Grey> = newer
        .iter()
        .enumerate()
        .map(|(i, g)| scan(g, &Scan::typical(0.6), 20 + i as u64))
        .collect();
    let docs = [older, newer];
    let sizes = [vec![SIZE; docs[0].len()], vec![SIZE; docs[1].len()]];
    let pictures = |side: usize, page: usize, w: u32, h: u32| {
        Some(thumb(&docs[side][page], w as usize, h as usize))
    };
    compare_visual([&sizes[0], &sizes[1]], &pictures, &|| false, &mut |_| {}).unwrap()
}

#[test]
fn the_summary_and_the_report_name_areas_and_places_and_hold_no_text() {
    let c = result();
    assert_eq!(
        c.changes.iter().map(|c| c.kind).collect::<Vec<_>>(),
        [Kind::Changed, Kind::PagesAdded]
    );
    assert_eq!(summary(&c), "Changed area: 1 · Pages added: 1");
    assert!(notes(&c).is_empty());
    let [older, newer] = places(&c, 0);
    assert!(
        older.starts_with("x ") && newer.starts_with("x ") && older.ends_with(" mm"),
        "{older} / {newer}"
    );
    // Whole pages are on the side that has them only.
    assert_eq!(places(&c, 1), [String::new(), "whole pages".to_string()]);
    let text = text_report(&c, "old.pdf", "new.pdf");
    assert!(text.contains("1. Changed area (Pages 2)"), "{text}");
    assert!(text.contains("2. Pages added (Pages 4)"), "{text}");
    assert!(
        text.contains("The look of the pages was compared"),
        "{text}"
    );
    let html = html_report(&c, "old<.pdf", "new.pdf");
    assert!(
        html.contains("old&lt;.pdf")
            && html.contains("Changed area")
            && html.contains("whole pages")
    );
    assert!(!html.contains("<del>") && !html.contains("<ins>"));
}

#[test]
fn no_differences_say_so_and_a_page_that_could_not_be_drawn_is_a_note() {
    let doc = [page(1, W, H, &[]).img];
    let sizes = [vec![SIZE], vec![SIZE]];
    let pictures = |side: usize, page: usize, w: u32, h: u32| {
        if side == 1 {
            return None;
        }
        Some(thumb(&doc[page], w as usize, h as usize))
    };
    let c = compare_visual([&sizes[0], &sizes[1]], &pictures, &|| false, &mut |_| {}).unwrap();
    assert_eq!(notes(&c).len(), 1);
    let same = result_same();
    assert_eq!(summary(&same), "No visible differences.");
}

fn result_same() -> Comparison {
    let docs = [vec![page(1, W, H, &[]).img], vec![page(1, W, H, &[]).img]];
    let sizes = [vec![SIZE], vec![SIZE]];
    let pictures = |side: usize, page: usize, w: u32, h: u32| {
        Some(thumb(&docs[side][page], w as usize, h as usize))
    };
    compare_visual([&sizes[0], &sizes[1]], &pictures, &|| false, &mut |_| {}).unwrap()
}

#[test]
fn every_entry_is_one_comment_inside_its_page() {
    let c = result();
    let sizes = vec![SIZE; 5];
    let all = annotations(&c, &sizes);
    assert_eq!(all.len(), c.changes.len());
    let Annot::Shape(shape) = &all[0] else {
        panic!("{:?}", all[0]);
    };
    assert_eq!(shape.page, 1);
    assert!(shape.style.fill.is_none());
    assert_eq!(shape.comment, "Changed area");
    let Geometry::Rectangle(r) = &shape.geometry else {
        panic!("{:?}", shape.geometry);
    };
    assert!(r.x0 >= 0.0 && r.y0 >= 0.0 && r.x1 <= SIZE.0 && r.y1 <= SIZE.1 && r.x1 - r.x0 >= 6.0);
    // The rectangle is the box of the newer page.
    assert_eq!(c.place_at(0, Side::Newer).unwrap().1, *r);
    let Annot::Note(note) = &all[1] else {
        panic!("{:?}", all[1]);
    };
    assert_eq!(note.page, 3);
    assert!(note.comment.contains("4"), "{}", note.comment);
}
