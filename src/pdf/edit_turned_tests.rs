//! Edit session tests: annotations on turned pages (moved out of `edit_tests.rs`, #171).
use super::*;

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
