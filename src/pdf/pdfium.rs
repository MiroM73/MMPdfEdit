//! The real engine: PDFium through `pdfium-render`.
//!
//! `pdfium.dll` (Linux: `libpdfium.so`) is loaded at run time from next to the exe. Documents
//! borrow the `Pdfium` handle, so the handle is leaked once (it lives as long as the process, and
//! the process has exactly one worker thread using it) and the documents are `'static`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use pdfium_render::prelude::*;

use super::{Bitmap, DocId, DocInfo, PageSize, PdfBackend, PdfError};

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
        other => PdfError::Open(other.to_string()),
    }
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

    fn render(
        &mut self,
        doc: DocId,
        page: usize,
        width: u32,
        height: u32,
    ) -> Result<Bitmap, PdfError> {
        let document = self.docs.get(&doc).ok_or(PdfError::NoSuchTarget)?;
        let index = i32::try_from(page).map_err(|_| PdfError::NoSuchTarget)?;
        let page = document
            .pages()
            .get(index)
            .map_err(|_| PdfError::NoSuchTarget)?;
        let config = PdfRenderConfig::new()
            .set_target_size(
                i32::try_from(width).unwrap_or(i32::MAX),
                i32::try_from(height).unwrap_or(i32::MAX),
            )
            .set_clear_color(PdfColor::WHITE)
            .render_form_data(true);
        let bitmap = page
            .render_with_config(&config)
            .map_err(|e| PdfError::Failed(e.to_string()))?;
        Ok(Bitmap {
            width: u32::try_from(bitmap.width()).unwrap_or(0),
            height: u32::try_from(bitmap.height()).unwrap_or(0),
            rgba: bitmap.as_rgba_bytes(),
        })
    }

    fn close(&mut self, doc: DocId) {
        self.docs.remove(&doc);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let bmp = backend.render(1, 0, 200, 100).unwrap();
        assert_eq!((bmp.width, bmp.height), (200, 100));
        let px = |x: usize, y: usize| &bmp.rgba[(y * 200 + x) * 4..(y * 200 + x) * 4 + 4];
        assert_eq!(
            px(50, 50),
            [255, 0, 0, 255],
            "left half is red (RGBA order)"
        );
        assert_eq!(px(150, 50), [255, 255, 255, 255], "right half is white");
        // The size is exactly what was asked for (the aspect ratio is not kept) ...
        let squashed = backend.render(1, 0, 200, 200).unwrap();
        assert_eq!((squashed.width, squashed.height), (200, 200));
        // ... and a rotated page reports its size after the rotation.
        assert_eq!(
            info.pages[1],
            PageSize {
                width: 100.0,
                height: 200.0
            }
        );
        assert_eq!(backend.render(1, 5, 10, 10), Err(PdfError::NoSuchTarget));
        backend.close(1);
        assert_eq!(backend.render(1, 0, 10, 10), Err(PdfError::NoSuchTarget));
        let _ = std::fs::remove_file(path);
    }
}
