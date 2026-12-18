//! Text rectangle and typewriter box tests against PDFium (moved out of `markup_tests.rs`, #171).
use super::*;

/// A page with a line of real text on a cropped page turned by `rotate`.
fn text_document(rotate: i64) -> Vec<u8> {
    let mut doc = document(1, rotate);
    let font = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let content = doc.add_object(Stream::new(
        Dictionary::new(),
        b"BT /F1 24 Tf 60 120 Td (Marked words) Tj ET".to_vec(),
    ));
    let page = doc.page_iter().next().unwrap();
    let dict = doc.get_object_mut(page).unwrap().as_dict_mut().unwrap();
    dict.set("Contents", content);
    dict.set(
        "Resources",
        dictionary! { "Font" => dictionary! { "F1" => font } },
    );
    saved(doc)
}

/// The rectangles PDFium gives for selected text are in the view coordinates of the session: a
/// highlight made from them covers the text and is read back with the same rectangles.
#[test]
fn text_rectangles_of_pdfium_are_view_coordinates() {
    for rotate in [0, 90, 180, 270] {
        let base = text_document(rotate);
        let path = std::env::temp_dir().join(format!(
            "mmpdfedit-markup-{rotate}-{}.pdf",
            std::process::id()
        ));
        std::fs::write(&path, &base).unwrap();
        let quads = {
            let _engine = lock_engine();
            let Ok(mut backend) = PdfiumBackend::load() else {
                eprintln!("skipped, no PDFium");
                let _ = std::fs::remove_file(&path);
                return;
            };
            backend.open(1, &path, None).unwrap();
            let text = backend.page_text(1, 0).unwrap();
            backend.close(1);
            text.lines(0, text.chars.len() - 1)
        };
        let _ = std::fs::remove_file(&path);
        // One line however the page is turned, with the way it runs as seen (#66: text that
        // runs down the screen was a box per character).
        let dir = match rotate {
            90 => TextDir::Down,
            180 => TextDir::Left,
            270 => TextDir::Up,
            _ => TextDir::Right,
        };
        assert_eq!(quads.len(), 1, "{rotate}: {quads:?}");
        assert_eq!(quads[0].dir, dir, "{rotate}");

        let mut s = session(&base, None);
        let annot = marked(MarkupKind::Highlight, quads.clone(), [255, 255, 0]);
        s.apply(None, Some(annot)).unwrap();
        let bytes = whole(&mut s);
        let Annot::Markup(read) = &session(&bytes, None).annotations()[0].annot else {
            panic!();
        };
        assert_eq!(read.quads.len(), quads.len());
        assert!(
            read.quads
                .iter()
                .zip(&quads)
                .all(|(r, q)| r.dir == q.dir && near(r.rect, q.rect)),
            "{rotate}: {:?}",
            read.quads
        );

        // The glyphs of the text, dark before, are inside the yellow and stay dark.
        let g = geometry(rotate);
        let Some(before) = look(&base, None, 0) else {
            return;
        };
        let after = look(&bytes, None, 0).unwrap();
        // The black square of the page is not text.
        let square = g.rect_to_view(UserRect::new(40.0, 30.0, 100.0, 70.0));
        let off_square = |x: f32, y: f32| {
            x < square.x0 - 2.0 || x > square.x1 + 2.0 || y < square.y0 - 2.0 || y > square.y1 + 2.0
        };
        let glyphs = Pixels::new(&before.drawn, g.view_size().0)
            .bounds(|x, y, p| p[0] < 100 && off_square(x, y))
            .expect("text is drawn");
        let yellow = Pixels::new(&after.drawn, g.view_size().0)
            .bounds(|_, _, p| p[0] > 200 && p[1] > 200 && p[2] < 80)
            .expect("a highlight is drawn");
        let q = quads[1..]
            .iter()
            .fold(quads[0].rect, |a, b| a.union(&b.rect));
        assert!(
            (yellow.x0 - q.x0).abs() < 1.5
                && (yellow.y0 - q.y0).abs() < 1.5
                && (yellow.x1 - q.x1).abs() < 1.5
                && (yellow.y1 - q.y1).abs() < 1.5,
            "{rotate}: yellow {yellow:?}, quad {q:?}"
        );
        assert!(
            glyphs.x0 >= q.x0 - 1.0
                && glyphs.y0 >= q.y0 - 1.0
                && glyphs.x1 <= q.x1 + 1.0
                && glyphs.y1 <= q.y1 + 1.0,
            "{rotate}: text {glyphs:?} outside the quad {q:?}"
        );
        assert!(
            dark(&after.drawn) + 50 >= dark(&before.drawn),
            "{rotate}: the text stays dark"
        );
    }
}

/// #65: PDFium draws a text box with NoRotate on a turned page where the session finds it.
#[test]
fn an_upright_text_box_is_found_where_pdfium_draws_it() {
    let text_box = "<</Type/Annot/Subtype/FreeText/F 20/Rect[150 60 210 90]/Contents(x)\
                    /DA(/Helv 12 Tf 0 g)/AP<</N 5 0 R>>>>";
    let drawing = "<</Type/XObject/Subtype/Form/BBox[0 0 60 30]/Length 18>>stream\n\
                   0 g 0 0 60 30 re f\nendstream";
    for rotate in [0, 90, 180, 270] {
        let base = by_hand(
            &format!("/Rotate {rotate}/Annots[4 0 R]"),
            &[text_box, drawing],
            0,
        );
        let found = session(&base, None).annotations()[0].clone();
        let Annot::Text(parsed) = &found.annot else {
            panic!("{found:?}");
        };
        let Some(seen) = look(&base, None, 0) else {
            return;
        };
        let changed: Vec<u8> = seen
            .drawn
            .chunks(4)
            .zip(seen.bare.chunks(4))
            .flat_map(|(a, b)| if a == b { [255; 4] } else { [0, 0, 0, 255] })
            .collect();
        let drawn = Pixels::new(&changed, seen.size.0)
            .bounds(|_, _, p| p[0] == 0)
            .expect("the box is drawn");
        let r = parsed.rect;
        assert!(
            (drawn.x0 - r.x0).abs() < 1.0
                && (drawn.y0 - r.y0).abs() < 1.0
                && (drawn.x1 - r.x1).abs() < 1.0
                && (drawn.y1 - r.y1).abs() < 1.0,
            "{rotate}: drawn at {drawn:?}, found at {r:?}"
        );
    }
}
