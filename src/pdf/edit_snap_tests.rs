//! The points the measuring tools snap to (#200) in real PDFs read by PDFium: the vertices of
//! lines, rectangles, rules, curves, forms and pictures, in the space of the page as shown.
use super::*;

/// A page (`rotate`; media 300 x 200 with the crop box 10 10 290 190 of `document`) with lines, a
/// rectangle, a thin rule, a curve, a picture and a form moved by a matrix.
fn drawn(rotate: i64) -> Vec<u8> {
    let mut doc = document(1, rotate);
    let picture = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => 1,
            "Height" => 1,
            "ColorSpace" => "DeviceGray",
            "BitsPerComponent" => 8,
        },
        vec![128],
    ));
    let form = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 300.into(), 200.into()],
            "Matrix" => vec![1.into(), 0.into(), 0.into(), 1.into(), 20.into(), 0.into()],
        },
        b"0 G 1 w 100 20 m 110 40 l S".to_vec(),
    ));
    let content = "0 G 0.5 w 50 50 m 150 50 l S\n\
        200 100 40 30 re S\n\
        0 g 60 150 100 0.8 re f\n\
        5 100 m 100 100 l S\n\
        100 160 m 110 175 130 175 140 160 c S\n\
        q 40 0 0 20 200 40 cm /Im1 Do Q\n\
        /Fm1 Do\n";
    let content = doc.add_object(Stream::new(Dictionary::new(), content.as_bytes().to_vec()));
    let page = doc.page_iter().next().unwrap();
    let dict = doc.get_object_mut(page).unwrap().as_dict_mut().unwrap();
    dict.set("Contents", content);
    dict.set(
        "Resources",
        dictionary! { "XObject" => dictionary! { "Im1" => picture, "Fm1" => form } },
    );
    saved(doc)
}

/// The points of page 0 of `bytes`; `None` without PDFium.
fn points_of(bytes: &[u8]) -> Option<Vec<(f32, f32)>> {
    let path = std::env::temp_dir().join(format!(
        "mmpdfedit-snap-{}-{:?}.pdf",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::write(&path, bytes).unwrap();
    let _engine = lock_engine();
    let Ok(mut backend) = PdfiumBackend::load() else {
        eprintln!("skipped, no PDFium");
        let _ = std::fs::remove_file(&path);
        return None;
    };
    backend.open(1, &path, None).unwrap();
    let points = backend.page_snap_points(1, 0).unwrap();
    backend.close(1);
    let _ = std::fs::remove_file(&path);
    Some(points)
}

#[test]
fn the_vertices_of_the_drawing_are_the_points_to_snap_to() {
    for rotate in [0, 90] {
        let Some(points) = points_of(&drawn(rotate)) else {
            return;
        };
        // User space to the view: the crop box is the page, a turn by 90 degrees puts the bottom
        // edge on the left.
        let view = |x: f32, y: f32| {
            if rotate == 0 {
                (x - 10.0, 190.0 - y)
            } else {
                (y - 10.0, x - 10.0)
            }
        };
        let expected = [
            // The line.
            (50.0, 50.0),
            (150.0, 50.0),
            // The rectangle.
            (200.0, 100.0),
            (240.0, 100.0),
            (240.0, 130.0),
            (200.0, 130.0),
            // The thin rule: the ends of its centre line, not four corners.
            (60.0, 150.4),
            (160.0, 150.4),
            // The line that leaves the crop box: only the end inside.
            (100.0, 100.0),
            // The curve: its ends.
            (100.0, 160.0),
            (140.0, 160.0),
            // The picture.
            (200.0, 40.0),
            (240.0, 40.0),
            (240.0, 60.0),
            (200.0, 60.0),
            // The form, moved by 20.
            (120.0, 20.0),
            (130.0, 40.0),
        ];
        for (x, y) in expected {
            let (vx, vy) = view(x, y);
            assert!(
                points
                    .iter()
                    .any(|p| (p.0 - vx).abs() < 0.15 && (p.1 - vy).abs() < 0.15),
                "rotate {rotate}: ({vx}, {vy}) of ({x}, {y}) is not in {points:?}"
            );
        }
        assert_eq!(points.len(), expected.len(), "rotate {rotate}: {points:?}");
        // The controls of the curve and the corners of the rule are not points.
        let (cx, cy) = view(110.0, 175.0);
        assert!(
            !points
                .iter()
                .any(|p| (p.0 - cx).abs() < 0.5 && (p.1 - cy).abs() < 0.5)
        );
    }
}

#[test]
fn a_page_of_the_wrong_number_is_refused() {
    let bytes = drawn(0);
    let path = std::env::temp_dir().join(format!("mmpdfedit-snap-no-{}.pdf", std::process::id()));
    std::fs::write(&path, &bytes).unwrap();
    let _engine = lock_engine();
    let Ok(mut backend) = PdfiumBackend::load() else {
        let _ = std::fs::remove_file(&path);
        return;
    };
    backend.open(1, &path, None).unwrap();
    assert!(backend.page_snap_points(1, 5).is_err());
    assert!(backend.page_snap_points(2, 0).is_err());
    backend.close(1);
    let _ = std::fs::remove_file(&path);
}
