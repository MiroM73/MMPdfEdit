//! The real engine: PDFium through `pdfium-render`.
//!
//! `pdfium.dll` (Linux: `libpdfium.so`) is loaded at run time from next to the exe. Documents
//! borrow the `Pdfium` handle, so the handle is leaked once (it lives as long as the process, and
//! the process has exactly one worker thread using it) and the documents are `'static`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use pdfium_render::prelude::*;

use super::{
    Bitmap, DocId, DocInfo, MAX_OUTLINE_DEPTH, MAX_OUTLINE_ITEMS, OutlineItem, PageSize,
    PdfBackend, PdfError, RenderSpec,
    dark::{self, Dark, PixelRect},
    text::{MAX_PAGE_CHARS, PageText, TextChar, TextRect},
};

/// Page points are converted to device units of 1/64 point to keep the precision of PDFium's
/// integer coordinate conversion.
const TEXT_SCALE: f32 = 64.0;

pub struct PdfiumBackend {
    pdfium: &'static Pdfium,
    docs: HashMap<DocId, PdfDocument<'static>>,
}

/// The places where the PDFium library is looked for, in order: next to the exe and, in debug
/// builds only, the current directory and the folder of the spike download (`target/spike`). The
/// current directory is not searched in release builds (it may be the folder of a document the
/// program was started for – a DLL could be planted there).
pub fn library_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
    {
        dirs.push(dir);
    }
    if cfg!(debug_assertions) {
        if let Ok(cwd) = std::env::current_dir() {
            dirs.push(cwd);
        }
        dirs.push(PathBuf::from("target").join("spike"));
    }
    dirs
}

impl PdfiumBackend {
    /// Loads the library; an error (no library found) is reported to the user, the program keeps
    /// running without a PDF engine.
    pub fn load() -> Result<Self, PdfError> {
        let mut last = String::from("not found");
        for dir in library_dirs() {
            let path = Pdfium::pdfium_platform_library_name_at_path(&dir);
            if !path.exists() {
                continue;
            }
            match Pdfium::bind_to_library(&path) {
                Ok(bindings) => {
                    let pdfium: &'static Pdfium = Box::leak(Box::new(Pdfium::new(bindings)));
                    return Ok(Self {
                        pdfium,
                        docs: HashMap::new(),
                    });
                }
                Err(e) => last = format!("{}: {e}", path.display()),
            }
        }
        let name = Pdfium::pdfium_platform_library_name();
        Err(PdfError::Library(format!(
            "{} ({last})",
            name.to_string_lossy()
        )))
    }
}

fn map_open_error(e: PdfiumError) -> PdfError {
    match e {
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError) => {
            PdfError::Password
        }
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::FormatError) => {
            PdfError::NotPdf
        }
        // One line, whatever the wrapper puts into the message.
        other => PdfError::Open(
            format!("{other:?}")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
        ),
    }
}

/// The page a bookmark points to: its own destination, else the destination of a "go to" action.
/// `None` for anything that is not a page of this document.
fn bookmark_page(bookmark: &PdfBookmark<'_>, page_count: usize) -> Option<usize> {
    let from_destination = bookmark.destination().and_then(|d| d.page_index().ok());
    let index = from_destination.or_else(|| {
        let action = bookmark.action()?;
        let local = action.as_local_destination_action()?;
        local.destination().ok()?.page_index().ok()
    })?;
    let index = usize::try_from(index).ok()?;
    (index < page_count).then_some(index)
}

/// Reads one level of the outline and, below each entry, its children. The tree is walked with
/// explicit `first_child` / `next_sibling` steps and one shared `budget`, so a cycle in a damaged
/// file ends after `MAX_OUTLINE_ITEMS` entries instead of running for ever.
fn read_outline_level(
    first: Option<PdfBookmark<'_>>,
    page_count: usize,
    depth: usize,
    budget: &mut usize,
) -> Vec<OutlineItem> {
    let mut items = Vec::new();
    let mut node = first;
    while let Some(bookmark) = node {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        let children = if depth + 1 < MAX_OUTLINE_DEPTH {
            read_outline_level(bookmark.first_child(), page_count, depth + 1, budget)
        } else {
            Vec::new()
        };
        items.push(OutlineItem {
            title: bookmark.title().unwrap_or_default(),
            page: bookmark_page(&bookmark, page_count),
            children,
        });
        node = bookmark.next_sibling();
    }
    items
}

/// The pictures of a page as rectangles of the tile `spec` asks for (tile pixels), for the dark
/// rendering that keeps their colours. The bounds are converted by PDFium itself, so the page
/// rotation and box are right.
fn image_rects(page: &PdfPage, spec: &RenderSpec) -> Vec<PixelRect> {
    let config = PdfRenderConfig::new().set_target_size(
        i32::try_from(spec.width).unwrap_or(i32::MAX),
        i32::try_from(spec.height).unwrap_or(i32::MAX),
    );
    let t = spec.tile;
    let mut rects = Vec::new();
    for object in page.objects().iter() {
        if object.as_image_object().is_none() {
            continue;
        }
        let Ok(b) = object.bounds() else { continue };
        let (Ok((ax, ay)), Ok((bx, by))) = (
            page.points_to_pixels(b.left(), b.bottom(), &config),
            page.points_to_pixels(b.right(), b.top(), &config),
        ) else {
            continue;
        };
        let rect = (
            ax.min(bx) as f32,
            ay.min(by) as f32,
            ax.max(bx) as f32,
            ay.max(by) as f32,
        );
        rects.extend(dark::clip_to_tile(rect, t.x, t.y, t.w, t.h));
    }
    rects
}

impl PdfBackend for PdfiumBackend {
    fn name(&self) -> String {
        "PDFium".into()
    }

    fn open(
        &mut self,
        doc: DocId,
        path: &Path,
        password: Option<&str>,
    ) -> Result<DocInfo, PdfError> {
        let document = self
            .pdfium
            .load_pdf_from_file(path, password)
            .map_err(map_open_error)?;
        let pages = (0..document.pages().len())
            .map(|i| {
                document
                    .pages()
                    .page_size(i)
                    .map(|r| PageSize {
                        width: r.width().value,
                        height: r.height().value,
                    })
                    .map_err(|e| PdfError::Open(e.to_string()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.docs.insert(doc, document);
        Ok(DocInfo { pages })
    }

    fn render(&mut self, spec: &RenderSpec) -> Result<Bitmap, PdfError> {
        let t = spec.tile;
        if t.w == 0 || t.h == 0 || t.x + t.w > spec.width || t.y + t.h > spec.height {
            return Err(PdfError::Failed("tile outside the page".into()));
        }
        let to_px =
            |v: u32| i32::try_from(v).map_err(|_| PdfError::Failed("page too large".into()));
        let document = self.docs.get(&spec.doc).ok_or(PdfError::NoSuchTarget)?;
        let page = document
            .pages()
            .get(i32::try_from(spec.page).map_err(|_| PdfError::NoSuchTarget)?)
            .map_err(|_| PdfError::NoSuchTarget)?;
        // The destination bitmap is only as large as the tile; the page is positioned so that the
        // tile falls into it (PDFium clips the rest and never allocates the whole page).
        let mut bitmap = PdfBitmap::empty(to_px(t.w)?, to_px(t.h)?, PdfBitmapFormat::BGRA)
            .map_err(|e| PdfError::Failed(e.to_string()))?;
        let config = PdfRenderConfig::new()
            .set_target_size(to_px(spec.width)?, to_px(spec.height)?)
            .set_origin(-to_px(t.x)?, -to_px(t.y)?)
            .set_clear_color(PdfColor::WHITE)
            .render_form_data(true);
        page.render_into_bitmap_with_config(&mut bitmap, &config)
            .map_err(|e| PdfError::Failed(e.to_string()))?;
        let mut rgba = bitmap.as_rgba_bytes();
        if spec.dark.is_on() {
            let keep = if spec.dark == Dark::KeepImages {
                image_rects(&page, spec)
            } else {
                Vec::new()
            };
            dark::invert_lightness(&mut rgba, t.w, &keep);
        }
        Ok(Bitmap {
            width: t.w,
            height: t.h,
            rgba,
        })
    }

    fn outline(&mut self, doc: DocId) -> Result<Vec<OutlineItem>, PdfError> {
        let document = self.docs.get(&doc).ok_or(PdfError::NoSuchTarget)?;
        let page_count = usize::try_from(document.pages().len()).unwrap_or(0);
        let mut budget = MAX_OUTLINE_ITEMS;
        Ok(read_outline_level(
            document.bookmarks().root(),
            page_count,
            0,
            &mut budget,
        ))
    }

    fn page_text(&mut self, doc: DocId, page: usize) -> Result<PageText, PdfError> {
        let document = self.docs.get(&doc).ok_or(PdfError::NoSuchTarget)?;
        let page = document
            .pages()
            .get(i32::try_from(page).map_err(|_| PdfError::NoSuchTarget)?)
            .map_err(|_| PdfError::NoSuchTarget)?;
        let text = page.text().map_err(|e| PdfError::Failed(e.to_string()))?;
        // The boxes are in the (unrotated) user space of the page; PDFium's own page -> device
        // conversion applies the rotation and the page box, and gives the top-left, y-down space.
        let config = PdfRenderConfig::new().set_target_size(
            (page.width().value * TEXT_SCALE).round() as i32,
            (page.height().value * TEXT_SCALE).round() as i32,
        );
        let device = |x: PdfPoints, y: PdfPoints| {
            page.points_to_pixels(x, y, &config)
                .ok()
                .map(|(px, py)| (px as f32 / TEXT_SCALE, py as f32 / TEXT_SCALE))
        };
        let mut chars = Vec::new();
        for c in text.chars().iter().take(MAX_PAGE_CHARS) {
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
            chars.push(TextChar { ch, rect });
        }
        Ok(PageText { chars })
    }

    fn close(&mut self, doc: DocId) {
        self.docs.remove(&doc);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::Tile;

    /// Page 1: 200 x 100, left half red. Page 2: the same page rotated by 90 degrees.
    const MINIMAL_PDF: &str = "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R 5 0 R]/Count 2>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 4 0 R>>endobj
4 0 obj<</Length 36>>stream
1 0 0 rg 0 0 100 100 re f
endstream
endobj
5 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Rotate 90/Contents 4 0 R>>endobj
trailer<</Root 1 0 R/Size 6>>
%%EOF
";

    /// A one-page file encrypted with the standard handler (RC4 40 bit); the user password is
    /// "secret", the owner password "owner". The page has no content, so only the /O and /U
    /// strings are encrypted.
    const ENCRYPTED_PDF: &str = "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]>>endobj
4 0 obj<</Filter/Standard/V 1/R 2/P -4
/O<92FE0F4454AD4C9644693F33C07CB54F587DCE1E2682FE9ECEA6107A1EF630DD>
/U<A2D98DD93474875EC95C60445C51FE1DF35FFAAC7DA1BACA629058B1C08A8E39>>>endobj
trailer<</Root 1 0 R/Size 5/Encrypt 4 0 R/ID[<000102030405060708090A0B0C0D0E0F><000102030405060708090A0B0C0D0E0F>]>>
%%EOF
";

    /// Needs `pdfium.dll` (skipped without it): no password and a wrong one are reported as
    /// `PdfError::Password`, the right one (user or owner) opens the file.
    #[test]
    fn encrypted_file_needs_its_password() {
        let mut backend = match PdfiumBackend::load() {
            Ok(b) => b,
            Err(e) => {
                eprintln!("skipped, no PDFium: {e}");
                return;
            }
        };
        let path = std::env::temp_dir().join(format!("mmpdfedit-enc-{}.pdf", std::process::id()));
        std::fs::write(&path, ENCRYPTED_PDF).unwrap();
        assert_eq!(
            backend.open(1, &path, None).unwrap_err(),
            PdfError::Password
        );
        assert_eq!(
            backend.open(2, &path, Some("wrong")).unwrap_err(),
            PdfError::Password
        );
        assert_eq!(
            backend.open(3, &path, Some("secret")).unwrap().pages.len(),
            1
        );
        assert_eq!(
            backend.open(4, &path, Some("owner")).unwrap().pages.len(),
            1
        );
        let _ = std::fs::remove_file(&path);
    }

    /// Needs `pdfium.dll`: skipped (with a note) where the library is not available, e.g. on CI.
    #[test]
    fn open_and_render_a_minimal_file() {
        let mut backend = match PdfiumBackend::load() {
            Ok(b) => b,
            Err(e) => {
                eprintln!("skipped, no PDFium: {e}");
                return;
            }
        };
        let path = std::env::temp_dir().join(format!("mmpdfedit-test-{}.pdf", std::process::id()));
        std::fs::write(&path, MINIMAL_PDF).unwrap();
        let info = backend.open(1, &path, None).unwrap();
        assert_eq!(info.pages.len(), 2);
        assert_eq!(
            info.pages[0],
            PageSize {
                width: 200.0,
                height: 100.0
            }
        );
        let whole = |doc, page, w, h| RenderSpec {
            doc,
            page,
            width: w,
            height: h,
            tile: Tile { x: 0, y: 0, w, h },
            dark: Default::default(),
        };
        let bmp = backend.render(&whole(1, 0, 200, 100)).unwrap();
        assert_eq!((bmp.width, bmp.height), (200, 100));
        let px = |x: usize, y: usize| &bmp.rgba[(y * 200 + x) * 4..(y * 200 + x) * 4 + 4];
        assert_eq!(
            px(50, 50),
            [255, 0, 0, 255],
            "left half is red (RGBA order)"
        );
        assert_eq!(px(150, 50), [255, 255, 255, 255], "right half is white");
        // Night reading: white paper turns black, the red stays red.
        let night = backend
            .render(&RenderSpec {
                dark: Dark::Invert,
                ..whole(1, 0, 200, 100)
            })
            .unwrap();
        assert_eq!(&night.rgba[(50 * 200 + 50) * 4..][..4], [255, 0, 0, 255]);
        assert_eq!(&night.rgba[(50 * 200 + 150) * 4..][..4], [0, 0, 0, 255]);
        // The size is exactly what was asked for (the aspect ratio is not kept) ...
        let squashed = backend.render(&whole(1, 0, 200, 200)).unwrap();
        assert_eq!((squashed.width, squashed.height), (200, 200));
        // ... a tile is the same part of the picture as in the whole page ...
        let tile = Tile {
            x: 80,
            y: 10,
            w: 50,
            h: 40,
        };
        let part = backend
            .render(&RenderSpec {
                tile,
                ..whole(1, 0, 200, 100)
            })
            .unwrap();
        assert_eq!((part.width, part.height), (50, 40));
        for y in 0..40usize {
            for x in 0..50usize {
                assert_eq!(
                    part.rgba[(y * 50 + x) * 4..(y * 50 + x) * 4 + 4],
                    bmp.rgba[((y + 10) * 200 + x + 80) * 4..((y + 10) * 200 + x + 80) * 4 + 4],
                    "tile pixel ({x}, {y})"
                );
            }
        }
        // ... a tile outside the page is refused ...
        let outside = Tile {
            x: 180,
            y: 0,
            w: 50,
            h: 40,
        };
        assert!(
            backend
                .render(&RenderSpec {
                    tile: outside,
                    ..whole(1, 0, 200, 100)
                })
                .is_err()
        );
        // ... and a rotated page reports its size after the rotation.
        assert_eq!(
            info.pages[1],
            PageSize {
                width: 100.0,
                height: 200.0
            }
        );
        assert_eq!(
            backend.render(&whole(1, 5, 10, 10)),
            Err(PdfError::NoSuchTarget)
        );
        backend.close(1);
        assert_eq!(
            backend.render(&whole(1, 0, 10, 10)),
            Err(PdfError::NoSuchTarget)
        );
        let _ = std::fs::remove_file(path);
    }

    /// Two pages; "Chapter 1" (page 1, with the section "Section" on page 2) and "Chapter 2"
    /// (page 2, given by a go-to action instead of a destination).
    const OUTLINE_PDF: &str = "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R/Outlines 6 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R 5 0 R]/Count 2>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]>>endobj
5 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]>>endobj
6 0 obj<</Type/Outlines/First 7 0 R/Last 8 0 R/Count 3>>endobj
7 0 obj<</Title(Chapter 1)/Parent 6 0 R/Next 8 0 R/First 9 0 R/Last 9 0 R/Count 1/Dest[3 0 R/Fit]>>endobj
8 0 obj<</Title(Chapter 2)/Parent 6 0 R/Prev 7 0 R/A<</S/GoTo/D[5 0 R/Fit]>>>>endobj
9 0 obj<</Title(Section)/Parent 7 0 R/Dest[5 0 R/Fit]>>endobj
trailer<</Root 1 0 R/Size 10>>
%%EOF
";

    /// The same, but the first chapter is its own next sibling (a cycle).
    fn cyclic_outline_pdf() -> String {
        OUTLINE_PDF.replace("/Next 8 0 R/First", "/Next 7 0 R/First")
    }

    fn write_temp(name: &str, text: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("mmpdfedit-{name}-{}.pdf", std::process::id()));
        std::fs::write(&path, text).unwrap();
        path
    }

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
        let Ok(mut backend) = PdfiumBackend::load() else {
            eprintln!("skipped, no PDFium");
            return;
        };
        let path = write_temp("image", IMAGE_PDF);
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
    }

    /// Needs `pdfium.dll` (skipped without it): the outline tree with pages, a document without an
    /// outline, and a damaged outline with a cycle that must end.
    #[test]
    fn reads_the_outline() {
        let Ok(mut backend) = PdfiumBackend::load() else {
            eprintln!("skipped, no PDFium");
            return;
        };
        let path = write_temp("outline", OUTLINE_PDF);
        backend.open(1, &path, None).unwrap();
        let outline = backend.outline(1).unwrap();
        let shape: Vec<(&str, Option<usize>, usize)> = outline
            .iter()
            .map(|i| (i.title.as_str(), i.page, i.children.len()))
            .collect();
        assert_eq!(
            shape,
            vec![("Chapter 1", Some(0), 1), ("Chapter 2", Some(1), 0)]
        );
        assert_eq!(outline[0].children[0].title, "Section");
        assert_eq!(outline[0].children[0].page, Some(1));
        assert_eq!(backend.outline(77), Err(PdfError::NoSuchTarget));

        let plain = write_temp("plain", MINIMAL_PDF);
        backend.open(2, &plain, None).unwrap();
        assert_eq!(backend.outline(2).unwrap(), vec![]);

        let cyclic = write_temp("cyclic", &cyclic_outline_pdf());
        backend.open(3, &cyclic, None).unwrap();
        assert!(backend.outline(3).unwrap().len() <= crate::pdf::MAX_OUTLINE_ITEMS);
        for p in [path, plain, cyclic] {
            let _ = std::fs::remove_file(p);
        }
    }
    /// Two pages with "Hello world" at (60, 100) on a MediaBox that does not start at 0, 0; the
    /// second one rotated by 90 degrees.
    fn text_pdf() -> String {
        let content = "BT /F1 20 Tf 60 100 Td (Hello world) Tj ET";
        let font = "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>";
        format!(
            "%PDF-1.4
1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj
2 0 obj<</Type/Pages/Kids[3 0 R 5 0 R]/Count 2>>endobj
3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[50 50 250 150]/Resources<</Font<</F1 {font}>>>>/Contents 4 0 R>>endobj
4 0 obj<</Length {}>>stream
{content}
endstream
endobj
5 0 obj<</Type/Page/Parent 2 0 R/MediaBox[50 50 250 150]/Rotate 90/Resources<</Font<</F1 {font}>>>>/Contents 4 0 R>>endobj
trailer<</Root 1 0 R/Size 6>>
%%EOF
",
            content.len()
        )
    }

    /// Needs `pdfium.dll` (skipped without it): the boxes of the characters are in the space of
    /// the rotated page (top left, y down), also with a page box that does not start at 0, 0.
    #[test]
    fn page_text_boxes_follow_rotation_and_page_box() {
        let Ok(mut backend) = PdfiumBackend::load() else {
            eprintln!("skipped, no PDFium");
            return;
        };
        let path = write_temp("text", &text_pdf());
        backend.open(1, &path, None).unwrap();
        let upright = backend.page_text(1, 0).unwrap();
        let text: String = upright.chars.iter().map(|c| c.ch).collect();
        assert!(text.starts_with("Hello world"), "{text:?}");
        assert_eq!(
            crate::pdf::text::find(&upright, "WORLD", Default::default()).len(),
            1
        );
        // "H": left edge 10 pt from the page edge, the baseline 50 pt from the top.
        let h = upright.chars[0].rect;
        assert!((h.x0 - 10.0).abs() < 2.0, "{h:?}");
        assert!(h.y0 > 25.0 && h.y1 < 58.0 && h.y1 > 45.0, "{h:?}");
        // The same page turned by 90 degrees clockwise: (x, y) becomes (100 - y, x).
        let turned = backend.page_text(1, 1).unwrap();
        let r = turned.chars[0].rect;
        assert!(
            (r.y0 - h.x0).abs() < 2.0 && (r.y1 - r.y0 - (h.x1 - h.x0)).abs() < 2.0,
            "{r:?}"
        );
        assert!(
            (r.x0 - (100.0 - h.y1)).abs() < 2.0 && (r.x1 - (100.0 - h.y0)).abs() < 2.0,
            "{r:?}"
        );
        assert_eq!(backend.page_text(1, 9), Err(PdfError::NoSuchTarget));
        let _ = std::fs::remove_file(path);
    }
}
