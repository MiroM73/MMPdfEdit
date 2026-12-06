//! A fake engine for tests: no `pdfium.dll` needed.

use std::path::Path;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};

use super::{Bitmap, DocId, DocInfo, PageSize, PdfBackend, PdfError};

#[derive(Default)]
pub struct MockBackend {
    /// When set, the first `render` blocks until something arrives here.
    pub gate: Option<Mutex<Receiver<()>>>,
    /// The page numbers of the renders that really ran, in order.
    pub log: Arc<Mutex<Vec<usize>>>,
}

impl PdfBackend for MockBackend {
    fn name(&self) -> String {
        "mock".into()
    }

    /// Files whose name contains "locked" need a password ("secret").
    fn open(
        &mut self,
        _doc: DocId,
        path: &Path,
        password: Option<&str>,
    ) -> Result<DocInfo, PdfError> {
        let locked = path.to_string_lossy().contains("locked");
        if locked && password != Some("secret") {
            return Err(PdfError::Password);
        }
        Ok(DocInfo {
            pages: vec![
                PageSize {
                    width: 595.0,
                    height: 842.0
                };
                3
            ],
        })
    }

    fn render(
        &mut self,
        _doc: DocId,
        page: usize,
        width: u32,
        height: u32,
    ) -> Result<Bitmap, PdfError> {
        if let Some(gate) = self.gate.take() {
            let _ = gate.lock().unwrap().recv();
        }
        self.log.lock().unwrap().push(page);
        Ok(Bitmap {
            width,
            height,
            rgba: vec![255; (width * height * 4) as usize],
        })
    }

    fn close(&mut self, _doc: DocId) {}
}
