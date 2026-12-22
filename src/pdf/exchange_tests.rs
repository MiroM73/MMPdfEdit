//! Comments to XFDF and back, and drawn into the pages (#102), looked at with PDFium.

use super::*;
use crate::pdf::annot::Border;
use crate::pdf::callout::Callout;
use crate::pdf::edit::{Imported, Security, clean, comments_of, rewrite};
use crate::pdf::shape::{Geometry, Shape, ShapeStyle};
use crate::pdf::xfdf;

/// One comment of each kind that goes through XFDF, and a reply with a state.
fn comments() -> Vec<Annot> {
    let font = font().name().to_owned();
    let text = |rect, callout: Option<Callout>| {
        Annot::Text(FreeText {
            page: 0,
            rect,
            text: "Rows & <columns>\nsecond".into(),
            font: font.clone(),
            size: 12.0,
            color: [0, 0, 230],
            fill: callout.map(|_| [255, 255, 255]),
            border: callout.map(|_| Border {
                width: 1.0,
                color: [0, 0, 230],
            }),
            callout,
        })
    };
    let shape = |geometry, fill| {
        Annot::Shape(Shape {
            page: 0,
            geometry,
            style: ShapeStyle {
                color: [230, 0, 0],
                fill,
                width: 2.0,
                dashed: fill.is_some(),
                opacity: 0.5,
            },
            comment: "shape".into(),
            measure: None,
        })
    };
    vec![
        text(rect(20.0, 20.0, 120.0, 50.0), None),
        text(
            rect(100.0, 60.0, 180.0, 90.0),
            Some(Callout {
                end: (30.0, 130.0),
                knee: (70.0, 130.0),
            }),
        ),
        Annot::Markup(Markup {
            page: 0,
            kind: MarkupKind::Highlight,
            quads: vec![rect(20.0, 140.0, 120.0, 154.0).into()],
            color: [255, 238, 0],
            comment: "marked".into(),
        }),
        shape(
            Geometry::Rectangle(rect(130.0, 100.0, 170.0, 130.0)),
            Some([0, 230, 0]),
        ),
        shape(Geometry::Oval(rect(130.0, 140.0, 170.0, 170.0)), None),
        shape(
            Geometry::Line {
                from: (20.0, 100.0),
                to: (90.0, 115.0),
                arrow: true,
            },
            None,
        ),
        shape(
            Geometry::Ink(vec![vec![(20.0, 170.0), (50.0, 180.0), (80.0, 165.0)]]),
            None,
        ),
    ]
}

/// The file of `document(1, rotate)` with the comments, a note and an accepting reply to it.
fn commented(rotate: i64) -> (Vec<u8>, Vec<u8>) {
    let base = saved(document(1, rotate));
    let mut s = session(&base, None);
    s.add_font(font());
    for annot in comments() {
        s.apply(None, Some(annot)).unwrap();
    }
    let note = StickyNote {
        page: 0,
        rect: rect(150.0, 20.0, 170.0, 38.0),
        color: [255, 238, 0],
        comment: "note".into(),
        state: String::new(),
        parent: None,
    };
    let key = s.apply(None, Some(Annot::Note(note.clone()))).unwrap().key;
    let reply = StickyNote {
        comment: String::new(),
        state: "Accepted".into(),
        parent: Some(key),
        ..note
    };
    s.apply(None, Some(Annot::Note(reply))).unwrap();
    (base, whole(&mut s))
}

/// What a comparison of two sets of items looks at: all but the names of objects and the dates.
fn essence(items: &[xfdf::Item]) -> Vec<String> {
    let mut all: Vec<String> = items
        .iter()
        .map(|item| {
            let mut one = item.clone();
            one.dict.remove(b"M");
            xfdf::write(&[one])
        })
        .collect();
    all.sort();
    all
}

#[test]
fn comments_go_to_xfdf_and_into_a_clean_copy() {
    for rotate in [0, 90] {
        let (base, bytes) = commented(rotate);
        let items = comments_of(&bytes, None).unwrap();
        assert_eq!(items.len(), 9);
        let file = xfdf::write(&items);
        let read = xfdf::read(file.as_bytes()).unwrap();
        assert_eq!(read.unknown, 0);

        let mut s = session(&base, None);
        s.add_font(font());
        let (applied, report) = s.import(&read.items, "");
        assert_eq!(
            report,
            Imported {
                added: 9,
                present: 0,
                unsupported: 0
            },
            "{rotate}"
        );
        assert_eq!(applied.len(), 9);
        // The same file again adds nothing.
        let (again, report) = s.import(&read.items, "");
        assert_eq!((again.len(), report.present), (0, 9));

        let imported = whole(&mut s);
        let back = comments_of(&imported, None).unwrap();
        assert_eq!(essence(&back), essence(&items), "{rotate}");
        // Nor does the file it came from.
        let mut same = session(&bytes, None);
        same.add_font(font());
        assert_eq!(same.import(&read.items, "").1.present, 9);

        let width = geometry(rotate).view_size().0;
        let (Some(one), Some(two)) = (look(&bytes, None, 0), look(&imported, None, 0)) else {
            return;
        };
        assert!(
            one.drawn == two.drawn,
            "{rotate}: looks different ({width})"
        );
    }
}

#[test]
fn a_flattened_copy_looks_the_same_and_has_no_comments() {
    for rotate in [0, 90, 180, 270] {
        let (_, bytes) = commented(rotate);
        let flat = rewrite(&bytes, None, None, &Security::Keep, &[], true)
            .unwrap()
            .bytes;
        assert!(comments_of(&flat, None).unwrap().is_empty());
        // Without the flag they stay.
        let kept = clean(&bytes, None, None).unwrap().bytes;
        assert_eq!(comments_of(&kept, None).unwrap().len(), 9);
        let (Some(one), Some(two)) = (look(&bytes, None, 0), look(&flat, None, 0)) else {
            return;
        };
        assert_eq!(two.annots, 0);
        let differ = one
            .drawn
            .as_chunks::<4>()
            .0
            .iter()
            .zip(two.drawn.as_chunks::<4>().0)
            .filter(|(a, b)| a.iter().zip(*b).any(|(&x, &y)| x.abs_diff(y) > 48))
            .count();
        // Edges may be smoothed a little differently.
        assert!(
            differ * 1000 < one.drawn.len() / 4,
            "{rotate}: {differ} pixels differ"
        );
        // The comments are on the page itself now.
        assert!(two.bare != one.bare, "{rotate}: nothing was drawn");
    }
}
