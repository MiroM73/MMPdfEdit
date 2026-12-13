//! The styled lines of a page for generating bookmarks (#85): the characters with their boxes
//! (the same page -> device conversion as the page text), their size with the text matrix, and a
//! sample of their weight; grouped into lines by `styles::build_lines`.

use pdfium_render::prelude::*;

use super::{PdfiumBackend, TEXT_SCALE};
use crate::pdf::styles::{self, PageStyles, StyledChar};
use crate::pdf::text::{TextDir, TextRect};
use crate::pdf::{DocId, PdfError};

/// Every how many characters the weight is asked (the font name is an allocation per call).
const BOLD_SAMPLE: usize = 3;

/// Whether a character is set in a bold font: by its weight, else by the font name or the flag
/// that asks for bold strokes.
fn is_bold(c: &PdfPageTextChar<'_>) -> bool {
    if let Some(weight) = c.font_weight() {
        let w = match weight {
            PdfFontWeight::Weight100 => 100,
            PdfFontWeight::Weight200 => 200,
            PdfFontWeight::Weight300 => 300,
            PdfFontWeight::Weight400Normal => 400,
            PdfFontWeight::Weight500 => 500,
            PdfFontWeight::Weight600 => 600,
            PdfFontWeight::Weight700Bold => 700,
            PdfFontWeight::Weight800 => 800,
            PdfFontWeight::Weight900 => 900,
            PdfFontWeight::Custom(w) => w,
        };
        if w >= 600 {
            return true;
        }
    }
    styles::bold_name(&c.font_name()) || c.font_is_bold_reenforced()
}

impl PdfiumBackend {
    pub(super) fn read_page_styles(&self, doc: DocId, page: usize) -> Result<PageStyles, PdfError> {
        let document = self.docs.get(&doc).ok_or(PdfError::NoSuchTarget)?;
        let index = i32::try_from(page).map_err(|_| PdfError::NoSuchTarget)?;
        let pdf_page = document
            .pages()
            .get(index)
            .map_err(|_| PdfError::NoSuchTarget)?;
        let text = pdf_page
            .text()
            .map_err(|e| PdfError::Failed(e.to_string()))?;
        let config = PdfRenderConfig::new().set_target_size(
            (pdf_page.width().value * TEXT_SCALE).round() as i32,
            (pdf_page.height().value * TEXT_SCALE).round() as i32,
        );
        let device = |x: PdfPoints, y: PdfPoints| {
            pdf_page
                .points_to_pixels(x, y, &config)
                .ok()
                .map(|(px, py)| (px as f32 / TEXT_SCALE, py as f32 / TEXT_SCALE))
        };
        let rotate = match pdf_page.rotation() {
            Ok(PdfPageRenderRotation::Degrees90) => 90,
            Ok(PdfPageRenderRotation::Degrees180) => 180,
            Ok(PdfPageRenderRotation::Degrees270) => 270,
            _ => 0,
        };
        let mut chars = Vec::new();
        for (i, c) in text
            .chars()
            .iter()
            .take(crate::pdf::text::MAX_PAGE_CHARS)
            .enumerate()
        {
            let ch = c.unicode_char().unwrap_or(char::REPLACEMENT_CHARACTER);
            let rect = c
                .loose_bounds()
                .ok()
                .and_then(|b| {
                    let (ax, ay) = device(b.left(), b.bottom())?;
                    let (bx, by) = device(b.right(), b.top())?;
                    Some(TextRect {
                        x0: ax.min(bx),
                        y0: ay.min(by),
                        x1: ax.max(bx),
                        y1: ay.max(by),
                    })
                })
                .unwrap_or_default();
            let visible = !ch.is_whitespace() && !rect.is_empty();
            // The size with the text matrix: `1 Tf` and a scaling `Tm` is a 24 pt heading too.
            let size = if visible {
                let scale = c.matrix().map_or(1.0, |m| m.b().hypot(m.d()));
                c.unscaled_font_size().value * if scale > 0.0 { scale } else { 1.0 }
            } else {
                0.0
            };
            let bold = (visible && i % BOLD_SAMPLE == 0).then(|| is_bold(&c));
            let dir = c
                .angle_degrees()
                .map_or(TextDir::Right, |a| TextDir::from_angle(a, rotate));
            chars.push(StyledChar {
                ch,
                rect,
                size,
                bold,
                dir,
            });
        }
        // The engine gives the size of the page as shown (turned).
        Ok(PageStyles {
            width: pdf_page.width().value,
            height: pdf_page.height().value,
            lines: styles::build_lines(&chars),
            links: self.read_page_links(doc, page).unwrap_or_default(),
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::pdf::PdfBackend;
    use crate::pdf::pdfium::{PdfiumBackend, lock_engine};
    use crate::pdf::styles::StyledLine;

    /// Page 1: headings of 24 pt (bold), 18 pt, 11 pt bold and one drawn as `1 Tf` with a `Tm`
    /// that scales it to 24 pt, body text of 11 pt, a running header and a page number. Page 2: a
    /// table of contents with leaders and with a right-aligned number.
    fn pdf() -> String {
        let one = "BT /F2 9 Tf 72 815 Td (Running Head) Tj ET \
                   BT /F2 24 Tf 72 750 Td (1 Introduction) Tj ET \
                   BT /F1 11 Tf 72 720 Td (Body text of the first chapter goes here.) Tj ET \
                   BT /F1 11 Tf 72 705 Td (More body text that fills the line.) Tj ET \
                   BT /F1 18 Tf 72 660 Td (1.1 Background) Tj ET \
                   BT /F2 11 Tf 72 620 Td (Bold Heading) Tj ET \
                   BT /F1 11 Tf 72 600 Td (Even more body text.) Tj ET \
                   BT /F1 1 Tf 24 0 0 24 72 520 Tm (Scaled Heading) Tj ET \
                   BT /F1 9 Tf 290 30 Td (1) Tj ET";
        let two = "BT /F1 18 Tf 72 750 Td (Contents) Tj ET \
                   BT /F1 11 Tf 72 700 Td (Chapter One ........................ 3) Tj ET \
                   BT /F1 11 Tf 72 680 Td (Chapter Two) Tj ET \
                   BT /F1 11 Tf 500 680 Td (7) Tj ET";
        let fonts = "/Font<</F1<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>\
                     /F2<</Type/Font/Subtype/Type1/BaseFont/Helvetica-Bold>>>>";
        format!(
            "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R 5 0 R]/Count 2>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]/Resources<<{fonts}>>/Contents 4 0 R>>endobj
4 0 obj<</Length {}>>stream
{one}
endstream
endobj
5 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]/Resources<<{fonts}>>/Contents 6 0 R>>endobj
6 0 obj<</Length {}>>stream
{two}
endstream
endobj
trailer<</Root 1 0 R/Size 7>>
%%EOF
",
            one.len(),
            two.len()
        )
    }

    fn find<'a>(lines: &'a [StyledLine], text: &str) -> &'a StyledLine {
        lines
            .iter()
            .find(|l| l.text.contains(text))
            .unwrap_or_else(|| panic!("no line with {text:?} in {lines:#?}"))
    }

    #[test]
    fn styled_lines_have_their_size_weight_and_page_numbers() {
        let _engine = lock_engine();
        let path =
            std::env::temp_dir().join(format!("mmpdfedit-styles-{}.pdf", std::process::id()));
        std::fs::write(&path, pdf()).unwrap();
        let Ok(mut backend) = PdfiumBackend::load() else {
            eprintln!("skipped, no PDFium");
            let _ = std::fs::remove_file(&path);
            return;
        };
        backend.open(1, &path, None).unwrap();
        let one = backend.page_styles(1, 0).unwrap();
        let two = backend.page_styles(1, 1).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!((one.width, one.height), (595.0, 842.0));
        let l = find(&one.lines, "Introduction");
        assert_eq!((l.size, l.bold), (24.0, true));
        assert!(l.rect.y0 > 60.0 && l.rect.y1 < 100.0, "{:?}", l.rect);
        let l = find(&one.lines, "Background");
        assert_eq!((l.size, l.bold), (18.0, false));
        let l = find(&one.lines, "Bold Heading");
        assert_eq!((l.size, l.bold), (11.0, true));
        let l = find(&one.lines, "Body text");
        assert_eq!((l.size, l.bold), (11.0, false));
        // `1 Tf` with a text matrix that scales by 24.
        let l = find(&one.lines, "Scaled Heading");
        assert_eq!(l.size, 24.0, "{l:?}");
        assert_eq!(find(&one.lines, "Running Head").size, 9.0);
        let toc = find(&two.lines, "Chapter One");
        let t = toc.trailing.as_ref().expect("leaders and a number");
        assert_eq!((t.number.as_str(), t.leaders), ("3", true));
        let toc = find(&two.lines, "Chapter Two");
        let t = toc.trailing.as_ref().expect("a right-aligned number");
        assert_eq!((t.number.as_str(), t.leaders), ("7", false));
        assert!(t.gap > 300.0, "{t:?}");
    }
}
