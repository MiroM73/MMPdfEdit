//! Rotate View (#113): pages rendered turned. Need `pdfium.dll` (skipped without it).

use super::*;
use crate::pageview::{PageTransform, Turn};
use crate::pdf::Tile;

/// A 200 x 100 page with a red 20 x 20 square in its top left corner; page 2 is a light pink
/// picture on the left half of the same page.
const MARK_PDF: &str = "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R 5 0 R]/Count 2>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 4 0 R>>endobj
4 0 obj<</Length 25>>stream
1 0 0 rg 0 80 20 20 re f
endstream
endobj
5 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 6 0 R/Resources<</XObject<</Im0 7 0 R>>>>>>endobj
6 0 obj<</Length 33>>stream
q 100 0 0 100 0 0 cm /Im0 Do Q
endstream
endobj
7 0 obj<</Type/XObject/Subtype/Image/Width 1/Height 1/ColorSpace/DeviceRGB/BitsPerComponent 8/Filter/ASCIIHexDecode/Length 7>>stream
FFC8C8>
endstream
endobj
trailer<</Root 1 0 R/Size 8>>
%%EOF
";

struct Temp(std::path::PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn spec(page: usize, turn: Turn, tile: Option<Tile>, dark: Dark) -> RenderSpec {
    let size = turn.turned(PageSize {
        width: 200.0,
        height: 100.0,
    });
    let (w, h) = (size.width as u32, size.height as u32);
    RenderSpec {
        doc: 1,
        page,
        width: w,
        height: h,
        tile: tile.unwrap_or(Tile { x: 0, y: 0, w, h }),
        dark,
        revision: 0,
        turn,
    }
}

fn px(b: &Bitmap, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * b.width + x) * 4) as usize;
    [b.rgba[i], b.rgba[i + 1], b.rgba[i + 2], b.rgba[i + 3]]
}

#[test]
fn a_turned_page_has_its_corner_where_the_view_maps_it() {
    let _engine = lock_engine();
    let path = std::env::temp_dir().join(format!("mmpdfedit-turn-{}.pdf", std::process::id()));
    std::fs::write(&path, MARK_PDF).unwrap();
    let _temp = Temp(path.clone());
    let Ok(mut backend) = PdfiumBackend::load() else {
        eprintln!("skipped, no PDFium");
        return;
    };
    backend.open(1, &path, None).unwrap();
    let page = PageSize {
        width: 200.0,
        height: 100.0,
    };
    let red = [255, 0, 0, 255];
    let white = [255, 255, 255, 255];
    for turn in [Turn::R0, Turn::R90, Turn::R180, Turn::R270] {
        let whole = backend.render(&spec(0, turn, None, Dark::Off)).unwrap();
        let size = turn.turned(page);
        assert_eq!(
            (whole.width, whole.height),
            (size.width as u32, size.height as u32),
            "{turn:?}: the bitmap is the turned page"
        );
        // The middle of the mark (10, 10 on the page) is where the transform of the view says.
        let at = PageTransform::new(page, turn, 1.0, eframe::egui::Pos2::ZERO);
        let mark = at.to_screen(10.0, 10.0);
        assert_eq!(
            px(&whole, mark.x as u32, mark.y as u32),
            red,
            "{turn:?}: mark"
        );
        let far = at.to_screen(190.0, 90.0);
        assert_eq!(
            px(&whole, far.x as u32, far.y as u32),
            white,
            "{turn:?}: corner"
        );
        // A tile of the turned page is the same part of the whole turned page.
        let tile = Tile {
            x: 3,
            y: 5,
            w: 40,
            h: 30,
        };
        let part = backend
            .render(&spec(0, turn, Some(tile), Dark::Off))
            .unwrap();
        assert_eq!((part.width, part.height), (40, 30));
        for y in 0..30 {
            for x in 0..40 {
                assert_eq!(
                    px(&part, x, y),
                    px(&whole, x + tile.x, y + tile.y),
                    "{turn:?}: tile pixel ({x}, {y})"
                );
            }
        }
        // ... also at the far corner of the turned page.
        let end = Tile {
            x: size.width as u32 - 25,
            y: size.height as u32 - 25,
            w: 25,
            h: 25,
        };
        let part = backend
            .render(&spec(0, turn, Some(end), Dark::Off))
            .unwrap();
        for (x, y) in [(0, 0), (24, 24), (12, 3)] {
            assert_eq!(
                px(&part, x, y),
                px(&whole, x + end.x, y + end.y),
                "{turn:?}: far tile pixel ({x}, {y})"
            );
        }
    }
    // Night reading that keeps the pictures: the boxes of the pictures turn with the page.
    let pink = [255, 200, 200, 255];
    let black = [0, 0, 0, 255];
    let turned = backend
        .render(&spec(1, Turn::R90, None, Dark::KeepImages))
        .unwrap();
    // The left half of the page is the top half of the page turned clockwise.
    assert_eq!(px(&turned, 50, 50), pink, "picture kept, turned");
    assert_eq!(px(&turned, 50, 150), black, "paper inverted, turned");
    let turned = backend
        .render(&spec(1, Turn::R270, None, Dark::KeepImages))
        .unwrap();
    assert_eq!(px(&turned, 50, 150), pink, "picture kept, turned back");
    assert_eq!(px(&turned, 50, 50), black, "paper inverted, turned back");
    backend.close(1);
}
