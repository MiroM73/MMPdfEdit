//! A fake engine for tests: no `pdfium.dll` needed.

use std::path::Path;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};

use crate::print::devmode::Sides;

use super::edit::{EditError, EditInfo, EditOp, Edited, Listing, Loaded};
use super::text::PageText;
use super::{
    Bitmap, DocId, DocInfo, OutlineItem, PageSize, PdfBackend, PdfError, PrintOpened, RenderSpec,
    Rights, UnlockError,
};

/// Gates for the things the mock does on threads where it has no `self` (the printer is opened
/// by an associated function, the file check is a plain `fn`). A test registers a gate under a
/// name that is unique to it (the printer name, the file name); the code that is to be held up
/// calls [`wait_at_gate`] with that name and blocks until the test opens the gate.
static GATES: std::sync::LazyLock<Mutex<std::collections::HashMap<String, Receiver<()>>>> =
    std::sync::LazyLock::new(Default::default);

/// Registers the gate `name`; the returned sender opens it (send, or drop it).
pub fn make_gate(name: &str) -> Sender<()> {
    let (tx, rx) = std::sync::mpsc::channel();
    GATES.lock().unwrap().insert(name.to_owned(), rx);
    tx
}

/// Blocks until the gate `name` is opened. A gate that was never registered does not block.
/// Gives up after 30 s so a broken test ends with an error and not a hung process.
pub fn wait_at_gate(name: &str) {
    let gate = GATES.lock().unwrap().remove(name);
    if let Some(gate) = gate {
        let _ = gate.recv_timeout(std::time::Duration::from_secs(30));
    }
}

#[derive(Default)]
pub struct MockBackend {
    /// When set, the first `render` blocks until something arrives here.
    pub gate: Option<Mutex<Receiver<()>>>,
    /// Signalled when the gated render has been entered (before it blocks on the gate), so a
    /// test can wait for the worker to be busy instead of sleeping.
    pub entered: Option<Sender<()>>,
    /// The page numbers of the renders that really ran, in order.
    pub log: Arc<Mutex<Vec<usize>>>,
    /// The print calls in order: "start", "page N", "end", "abort".
    pub prints: Arc<Mutex<Vec<String>>>,
    /// The opens and closes that reached the engine: "open <file name>", "close <id>".
    pub docs: Arc<Mutex<Vec<String>>>,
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
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        self.docs.lock().unwrap().push(format!("open {name}"));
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
            has_form: false,
            xfa: false,
            signature_fields: 0,
            signatures: 0,
            may_print: true,
            may_copy: true,
            // Files whose name contains "restricted" forbid printing and copying (owner "owner").
            rights: if path.to_string_lossy().contains("restricted") {
                Rights {
                    may_print: false,
                    may_copy: false,
                    ..Rights::ALL
                }
            } else {
                Rights::ALL
            },
            labels: Vec::new(),
            title: String::new(),
            right_to_left: false,
        })
    }

    fn unlock(&mut self, _doc: DocId, password: &str) -> Result<Rights, UnlockError> {
        if password == "owner" {
            Ok(Rights::ALL)
        } else {
            Err(UnlockError::Password)
        }
    }

    fn render(&mut self, spec: &RenderSpec) -> Result<Bitmap, PdfError> {
        if let Some(gate) = self.gate.take() {
            if let Some(entered) = &self.entered {
                let _ = entered.send(());
            }
            let _ = gate.lock().unwrap().recv();
        }
        self.log.lock().unwrap().push(spec.page);
        let (width, height) = (spec.tile.w, spec.tile.h);
        Ok(Bitmap {
            width,
            height,
            rgba: vec![255; (width * height * 4) as usize],
        })
    }

    /// Two chapters (the first with a section), the last one points nowhere.
    fn outline(&mut self, doc: DocId) -> Result<Vec<OutlineItem>, PdfError> {
        if doc == 999 {
            return Err(PdfError::Failed("no outline for you".into()));
        }
        let item = |title: &str, page: Option<usize>, children: Vec<OutlineItem>| OutlineItem {
            title: title.into(),
            page,
            children,
            ..OutlineItem::default()
        };
        Ok(vec![
            item(
                "Chapter 1",
                Some(0),
                vec![item("Section 1.1", Some(1), vec![])],
            ),
            item("Chapter 2", Some(2), vec![]),
            item("Appendix", None, vec![]),
        ])
    }

    /// Page 0 says "Hello world", page 1 "second hello"; the others have no text.
    fn page_text(&mut self, _doc: DocId, page: usize) -> Result<PageText, PdfError> {
        Ok(match page {
            0 => super::text::sample("Hello world"),
            1 => super::text::sample("second hello"),
            _ => PageText::default(),
        })
    }

    fn open_print(
        _doc: DocId,
        settings: &crate::print::PrintSettings,
    ) -> Result<PrintOpened, PdfError> {
        if settings.printer == "broken" {
            return Err(PdfError::Failed("no such printer".into()));
        }
        // A driver that shows a box and waits for the user: the test opens the gate (`make_gate`
        // with the printer name) when it has seen what it wants to see.
        if settings.printer.starts_with("gated") {
            wait_at_gate(&settings.printer);
        }
        Ok(PrintOpened::default())
    }

    fn print_start(
        &mut self,
        _id: super::PrintId,
        _doc: DocId,
        settings: &crate::print::PrintSettings,
        _opened: PrintOpened,
    ) -> Result<Sides, PdfError> {
        self.prints.lock().unwrap().push("start".into());
        // The bytes are the structure the printer uses, as with a real one.
        Ok(crate::print::devmode::sides(&settings.devmode).unwrap_or_default())
    }

    fn print_side(
        &mut self,
        _id: super::PrintId,
        side: &crate::print::layout::Side,
    ) -> Result<(), PdfError> {
        let what = match side.pages.as_slice() {
            _ if side.is_blank() => "blank".into(),
            [Some(page)] => format!("page {page}"),
            pages => {
                let shown = pages
                    .iter()
                    .map(|p| p.map_or("-".into(), |p| p.to_string()));
                let back = if side.back { " back" } else { "" };
                format!("side {}{back}", shown.collect::<Vec<_>>().join(" "))
            }
        };
        self.prints.lock().unwrap().push(what);
        Ok(())
    }

    fn print_end(&mut self, _id: super::PrintId) -> Result<(), PdfError> {
        self.prints.lock().unwrap().push("end".into());
        Ok(())
    }

    fn print_abort(&mut self, _id: super::PrintId) {
        self.prints.lock().unwrap().push("abort".into());
    }

    fn edit_install(&mut self, doc: DocId, loaded: Loaded) -> Result<EditInfo, EditError> {
        self.docs.lock().unwrap().push(format!("editing {doc}"));
        Ok(EditInfo {
            annots: loaded.session.annotations(),
            certified: loaded.session.certified(),
            pages_allowed: true,
            pages: loaded.session.page_state().clone(),
            stamp: loaded.stamp,
            outline: loaded.session.outline().to_vec(),
            label_ranges: loaded.session.label_ranges(),
            viewports: loaded.session.viewports(),
        })
    }

    fn edit(&mut self, doc: DocId, _op: &EditOp) -> Result<Edited, EditError> {
        self.docs.lock().unwrap().push(format!("edit {doc}"));
        Ok(Edited {
            imported: None,
            applied: Vec::new(),
            reorganised: None,
            pages: vec![0],
            meta: Vec::new(),
            info: None,
            outline: None,
        })
    }

    /// Every document has three pages.
    fn listed(&mut self, doc: DocId, listing: Listing) -> Result<Listing, EditError> {
        self.docs.lock().unwrap().push(format!("listed {doc}"));
        if listing.pages != 3 {
            return Err(EditError::Mismatch);
        }
        Ok(listing)
    }

    fn close(&mut self, doc: DocId) {
        self.docs.lock().unwrap().push(format!("close {doc}"));
    }
}
