//! Tests of the dark pages that keep their pictures.

use super::tests::write_temp;
use super::*;
use crate::pdf::Tile;
use crate::pdf::dark::Dark;

/// A light pink picture on the left half of a 200 x 100 page; page 2 is the same rotated.
const IMAGE_PDF: &str = "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R 5 0 R]/Count 2>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 4 0 R/Resources<</XObject<</Im0 6 0 R>>>>>>endobj
4 0 obj<</Length 33>>stream
q 100 0 0 100 0 0 cm /Im0 Do Q
endstream
endobj
5 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Rotate 90/Contents 4 0 R/Resources<</XObject<</Im0 6 0 R>>>>>>endobj
6 0 obj<</Type/XObject/Subtype/Image/Width 1/Height 1/ColorSpace/DeviceRGB/BitsPerComponent 8/Filter/ASCIIHexDecode/Length 7>>stream
FFC8C8>
endstream
endobj
trailer<</Root 1 0 R/Size 7>>
%%EOF
";

/// Needs `pdfium.dll` (skipped without it): with `KeepImages` the picture keeps its colour while
/// the paper around it is inverted, also on a rotated page and in a tile that cuts the picture.
#[test]
fn dark_pages_keep_the_pictures() {
    let _engine = lock_engine();
    let path = write_temp("image", IMAGE_PDF);
    let Ok(mut backend) = PdfiumBackend::load() else {
        eprintln!("skipped, no PDFium");
        return;
    };
    backend.open(1, &path, None).unwrap();
    let render = |backend: &mut PdfiumBackend, page, (w, h), tile: Tile, dark| {
        backend
            .render(&RenderSpec {
                doc: 1,
                page,
                width: w,
                height: h,
                tile,
                dark,
                revision: 0,
                turn: crate::pageview::Turn::R0,
            })
            .unwrap()
    };
    let px =
        |b: &Bitmap, x: usize, y: usize| b.rgba[(y * b.width as usize + x) * 4..][..4].to_vec();
    let whole = |w, h| Tile { x: 0, y: 0, w, h };
    // Upright page: the picture is the left half.
    let kept = render(
        &mut backend,
        0,
        (200, 100),
        whole(200, 100),
        Dark::KeepImages,
    );
    assert_eq!(px(&kept, 50, 50), [255, 200, 200, 255], "picture kept");
    assert_eq!(px(&kept, 150, 50), [0, 0, 0, 255], "paper inverted");
    let all = render(&mut backend, 0, (200, 100), whole(200, 100), Dark::Invert);
    assert_ne!(
        px(&all, 50, 50),
        [255, 200, 200, 255],
        "Invert touches the picture"
    );
    // A tile that starts inside the picture and ends outside of it.
    let cut = Tile {
        x: 80,
        y: 10,
        w: 50,
        h: 40,
    };
    let part = render(&mut backend, 0, (200, 100), cut, Dark::KeepImages);
    assert_eq!(
        px(&part, 5, 5),
        [255, 200, 200, 255],
        "inside the picture (x 85)"
    );
    assert_eq!(
        px(&part, 40, 5),
        [0, 0, 0, 255],
        "outside the picture (x 120)"
    );
    // Rotated page (100 x 200): the picture is the upper half.
    let turned = render(
        &mut backend,
        1,
        (100, 200),
        whole(100, 200),
        Dark::KeepImages,
    );
    assert_eq!(
        px(&turned, 50, 50),
        [255, 200, 200, 255],
        "picture kept, rotated"
    );
    assert_eq!(
        px(&turned, 50, 150),
        [0, 0, 0, 255],
        "paper inverted, rotated"
    );
    // Two pages, rendered several times with the pictures kept: each was walked once (#35).
    assert_eq!(backend.engine.pictures.walks, 2);
    // Another zoom uses the same boxes.
    let double = render(
        &mut backend,
        0,
        (400, 200),
        whole(400, 200),
        Dark::KeepImages,
    );
    assert_eq!(px(&double, 190, 100), [255, 200, 200, 255], "zoomed");
    assert_eq!(px(&double, 210, 100), [0, 0, 0, 255], "zoomed paper");
    assert_eq!(backend.engine.pictures.walks, 2);
    // A closed document is forgotten.
    backend.close(1);
    backend.open(1, &path, None).unwrap();
    render(
        &mut backend,
        0,
        (200, 100),
        whole(200, 100),
        Dark::KeepImages,
    );
    assert_eq!(backend.engine.pictures.walks, 3);
}

/// The picture of `IMAGE_PDF` (left half of a 200 x 100 page) inside two nested forms. Each of
/// the five transforms on the way (the `cm` and the `/Matrix` at both levels, the `cm` of the
/// picture) is needed to arrive there. Page 2 is rotated, page 3 turns the outer form by 90
/// degrees (and still covers the left half).
const FORM_IMAGE_PDF: &str = "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R 5 0 R 10 0 R]/Count 3>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 4 0 R/Resources<</XObject<</A 7 0 R>>>>>>endobj
4 0 obj<</Length 24>>stream
q 5 0 0 5 0 0 cm /A Do Q
endstream
endobj
5 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Rotate 90/Contents 4 0 R/Resources<</XObject<</A 7 0 R>>>>>>endobj
6 0 obj<</Type/XObject/Subtype/Image/Width 1/Height 1/ColorSpace/DeviceRGB/BitsPerComponent 8/Filter/ASCIIHexDecode/Length 7>>stream
FFC8C8>
endstream
endobj
7 0 obj<</Type/XObject/Subtype/Form/BBox[0 0 40 40]/Matrix[1 0 0 1 -10 -10]/Resources<</XObject<</B 8 0 R>>>>/Length 23>>stream
q 2 0 0 2 0 0 cm /B Do Q
endstream
endobj
8 0 obj<</Type/XObject/Subtype/Form/BBox[0 0 10 10]/Matrix[1 0 0 1 5 5]/Resources<</XObject<</Im0 6 0 R>>>>/Length 29>>stream
q 10 0 0 10 0 0 cm /Im0 Do Q
endstream
endobj
9 0 obj<</Length 28>>stream
q 0 5 -5 0 100 0 cm /A Do Q
endstream
endobj
10 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 9 0 R/Resources<</XObject<</A 7 0 R>>>>>>endobj
trailer<</Root 1 0 R/Size 11>>
%%EOF
";

/// Needs `pdfium.dll` (skipped without it): a picture inside Form XObjects is kept too (#36).
#[test]
fn dark_pages_keep_the_pictures_inside_forms() {
    let _engine = lock_engine();
    let path = write_temp("form-image", FORM_IMAGE_PDF);
    let Ok(mut backend) = PdfiumBackend::load() else {
        eprintln!("skipped, no PDFium");
        return;
    };
    backend.open(1, &path, None).unwrap();
    let mut render = |page, width, height| {
        backend
            .render(&RenderSpec {
                doc: 1,
                page,
                width,
                height,
                tile: Tile {
                    x: 0,
                    y: 0,
                    w: width,
                    h: height,
                },
                dark: Dark::KeepImages,
                revision: 0,
                turn: crate::pageview::Turn::R0,
            })
            .unwrap()
    };
    let px =
        |b: &Bitmap, x: usize, y: usize| b.rgba[(y * b.width as usize + x) * 4..][..4].to_vec();
    let pink = [255, 200, 200, 255];
    let black = [0, 0, 0, 255];
    for (page, what) in [(0, "nested forms"), (2, "turned form")] {
        let b = render(page, 200, 100);
        // All four corners of the picture and the paper right next to it.
        for (x, y) in [(2, 2), (97, 2), (2, 97), (97, 97)] {
            assert_eq!(px(&b, x, y), pink, "{what}: picture at {x},{y}");
        }
        assert_eq!(px(&b, 103, 50), black, "{what}: paper");
    }
    let turned = render(1, 100, 200);
    // The pictures in the forms were drawn alone, not kept as boxes (#177).
    assert_eq!(
        backend.engine.pictures.exact_pictures(),
        3,
        "isolated in nested forms"
    );
    assert_eq!(px(&turned, 50, 50), pink, "rotated page: picture");
    assert_eq!(px(&turned, 50, 150), black, "rotated page: paper");
}

/// A 200 x 100 picture of which a clip path shows the left quarter (page 1), and the same inside
/// a form whose `/BBox` is the left quarter (page 2) and one that a `/Matrix` moves 100 to the
/// right (page 3).
const CLIPPED_IMAGE_PDF: &str = "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R 5 0 R 10 0 R]/Count 3>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 4 0 R/Resources<</XObject<</Im0 6 0 R>>>>>>endobj
4 0 obj<</Length 58>>stream
q 0 0 50 100 re W n 200 0 0 100 0 0 cm /Im0 Do Q
endstream
endobj
5 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 8 0 R/Resources<</XObject<</A 7 0 R>>>>>>endobj
6 0 obj<</Type/XObject/Subtype/Image/Width 1/Height 1/ColorSpace/DeviceRGB/BitsPerComponent 8/Filter/ASCIIHexDecode/Length 7>>stream
FFC8C8>
endstream
endobj
7 0 obj<</Type/XObject/Subtype/Form/BBox[0 0 50 100]/Resources<</XObject<</Im0 6 0 R>>>>/Length 33>>stream
q 200 0 0 100 0 0 cm /Im0 Do Q
endstream
endobj
8 0 obj<</Length 9>>stream
/A Do
endstream
endobj
9 0 obj<</Type/XObject/Subtype/Form/BBox[0 0 50 100]/Matrix[1 0 0 1 100 0]/Resources<</XObject<</Im0 6 0 R>>>>/Length 33>>stream
q 200 0 0 100 0 0 cm /Im0 Do Q
endstream
endobj
10 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 11 0 R/Resources<</XObject<</A 9 0 R>>>>>>endobj
11 0 obj<</Length 9>>stream
/A Do
endstream
endobj
trailer<</Root 1 0 R/Size 12>>
%%EOF
";

/// Needs `pdfium.dll` (skipped without it): only the visible part of a cropped picture keeps its
/// colour, whether a clip path or the box of a form crops it (#51).
#[test]
fn dark_pages_keep_only_the_visible_part_of_a_cropped_picture() {
    let _engine = lock_engine();
    let path = write_temp("clipped", CLIPPED_IMAGE_PDF);
    let Ok(mut backend) = PdfiumBackend::load() else {
        eprintln!("skipped, no PDFium");
        return;
    };
    backend.open(1, &path, None).unwrap();
    let pink = [255, 200, 200, 255];
    let black = [0, 0, 0, 255];
    for (page, what) in [(0, "clip path"), (1, "form box")] {
        let b = backend
            .render(&RenderSpec {
                doc: 1,
                page,
                width: 200,
                height: 100,
                tile: Tile {
                    x: 0,
                    y: 0,
                    w: 200,
                    h: 100,
                },
                dark: Dark::KeepImages,
                revision: 0,
                turn: crate::pageview::Turn::R0,
            })
            .unwrap();
        let px = |x: usize, y: usize| b.rgba[(y * 200 + x) * 4..][..4].to_vec();
        assert_eq!(px(25, 50), pink, "{what}: the visible part");
        assert_eq!(px(150, 50), black, "{what}: the hidden part is paper");
    }
    // The form is moved 100 to the right by its matrix: the picture shows at 100..150.
    let b = backend
        .render(&RenderSpec {
            doc: 1,
            page: 2,
            width: 200,
            height: 100,
            tile: Tile {
                x: 0,
                y: 0,
                w: 200,
                h: 100,
            },
            dark: Dark::KeepImages,
            revision: 0,
            turn: crate::pageview::Turn::R0,
        })
        .unwrap();
    let px = |x: usize, y: usize| b.rgba[(y * 200 + x) * 4..][..4].to_vec();
    assert_eq!(px(125, 50), pink, "moved form box: the visible part");
    assert_eq!(px(50, 50), black, "moved form box: left of it");
    assert_eq!(px(175, 50), black, "moved form box: right of it");
}
