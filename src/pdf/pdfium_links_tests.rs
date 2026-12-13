//! The links of a page read through PDFium (#93). Skipped without `pdfium.dll`.

use super::*;
use crate::pdf::links::{LinkTarget, PageLink};
use crate::pdf::pdfium::lock_engine;

/// Page 1 (200 x 200) holds one link of each kind; page 2 (200 x 100, turned by 90 degrees) links
/// back to the top of page 1. A named destination comes from the `/Dests` name tree.
const LINKS_PDF: &str = "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R/Names<</Dests 9 0 R>>>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R 4 0 R]/Count 2>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]/Annots[5 0 R 6 0 R 7 0 R 8 0 R 10 0 R 11 0 R 12 0 R]>>endobj
4 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Rotate 90/Annots[13 0 R]>>endobj
5 0 obj<</Type/Annot/Subtype/Link/Rect[10 10 60 30]/Dest[4 0 R/XYZ 20 80 2]>>endobj
6 0 obj<</Type/Annot/Subtype/Link/Rect[10 40 60 60]/Dest(chap2)>>endobj
7 0 obj<</Type/Annot/Subtype/Link/Rect[10 70 60 90]/A<</S/URI/URI(https://example.com/a)>>>>endobj
8 0 obj<</Type/Annot/Subtype/Link/Rect[10 100 60 120]/A<</S/Launch/F(other.pdf)>>>>endobj
9 0 obj<</Names[(chap2)[3 0 R/FitH 120]]>>endobj
10 0 obj<</Type/Annot/Subtype/Link/Rect[10 130 60 150]/A<</S/JavaScript/JS(app.alert\\(1\\))>>>>endobj
11 0 obj<</Type/Annot/Subtype/Link/Rect[10 160 60 180]/A<</S/GoToR/F(sub/remote.pdf)/D[0/Fit]>>>>endobj
12 0 obj<</Type/Annot/Subtype/Link/Rect[100 10 150 30]/A<</S/GoTo/D[4 0 R/Fit]>>>>endobj
13 0 obj<</Type/Annot/Subtype/Link/Rect[10 10 50 30]/Dest[3 0 R/XYZ null 200 0]>>endobj
trailer<</Root 1 0 R/Size 14>>
%%EOF
";

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1.0
}

fn rect(link: &PageLink) -> [f32; 4] {
    [link.rect.x0, link.rect.y0, link.rect.x1, link.rect.y1]
}

fn assert_rect(link: &PageLink, want: [f32; 4]) {
    let got = rect(link);
    assert!(
        got.iter().zip(want).all(|(a, b)| near(*a, b)),
        "{got:?} != {want:?}"
    );
}

#[test]
fn reads_the_links_and_their_targets() {
    let _engine = lock_engine();
    let path = std::env::temp_dir().join(format!("mmpdfedit-links-{}.pdf", std::process::id()));
    std::fs::write(&path, LINKS_PDF).unwrap();
    let Ok(mut backend) = PdfiumBackend::load() else {
        eprintln!("skipped, no PDFium");
        let _ = std::fs::remove_file(&path);
        return;
    };
    backend.open(1, &path, None).unwrap();
    let links = backend.page_links(1, 0).unwrap();
    let _ = std::fs::remove_file(&path);
    assert_eq!(links.len(), 7, "{links:#?}");

    // A destination on the turned page: the point is in the view of that page (y of the file
    // runs across it), the zoom is kept.
    assert_rect(&links[0], [10.0, 170.0, 60.0, 190.0]);
    let LinkTarget::Page { page, at, zoom } = &links[0].target else {
        panic!("{:?}", links[0].target);
    };
    assert_eq!((*page, *zoom), (1, Some(2.0)));
    let (x, y) = at.unwrap();
    assert!(near(x.unwrap(), 80.0) && near(y.unwrap(), 20.0), "{at:?}");

    // A named destination (name tree): page 1, the top at y = 200 - 120, nothing across.
    let LinkTarget::Page { page, at, zoom } = &links[1].target else {
        panic!("{:?}", links[1].target);
    };
    assert_eq!((*page, *zoom), (0, None));
    let (x, y) = at.unwrap();
    assert!(x.is_none() && near(y.unwrap(), 80.0), "{at:?}");

    assert_eq!(
        links[2].target,
        LinkTarget::Uri("https://example.com/a".into())
    );
    assert_eq!(
        links[3].target,
        LinkTarget::File {
            path: "other.pdf".into()
        }
    );
    assert_eq!(links[4].target, LinkTarget::Unsupported);
    // PDFium writes the separators of the system (`sub\\remote.pdf` on Windows).
    let LinkTarget::File { path } = &links[5].target else {
        panic!("{:?}", links[5].target);
    };
    assert_eq!(path.replace('\\', "/"), "sub/remote.pdf");
    // A GoTo action with a /Fit destination: the page only.
    assert_eq!(
        links[6].target,
        LinkTarget::Page {
            page: 1,
            at: None,
            zoom: None
        }
    );

    // On the turned page the area of the link turns with it; the destination has no zoom.
    let back = backend.page_links(1, 1).unwrap();
    assert_eq!(back.len(), 1);
    assert_rect(&back[0], [10.0, 10.0, 30.0, 50.0]);
    let LinkTarget::Page { page, at, zoom } = &back[0].target else {
        panic!("{:?}", back[0].target);
    };
    assert_eq!((*page, *zoom), (0, None));
    let (x, y) = at.unwrap();
    assert!(x.is_none() && near(y.unwrap(), 0.0), "{at:?}");

    assert_eq!(backend.page_links(1, 5), Err(PdfError::NoSuchTarget));
}
