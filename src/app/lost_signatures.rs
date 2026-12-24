//! After a document was opened: does its file hold signatures the document does not list any more (#230)?
//! The status bar warns then. The search runs on a thread of its own and verifies nothing; the
//! Signatures window does that.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{Receiver, Sender, channel};

use crate::app::*;
use crate::siglost::{self, Lost};

/// The answers of the searches.
pub(in crate::app) struct LostSignatures {
    send: Sender<(DocId, Lost)>,
    arrived: Receiver<(DocId, Lost)>,
}

impl Default for LostSignatures {
    fn default() -> Self {
        let (send, arrived) = channel();
        Self { send, arrived }
    }
}

impl App {
    /// Starts the search for a document that was just opened.
    pub(in crate::app) fn look_for_lost_signatures(&self, ctx: &egui::Context, id: DocId) {
        let Some((path, password)) = self.pdf.source_of(id) else {
            return;
        };
        let (send, repaint) = (self.lost_signatures.send.clone(), ctx.clone());
        let search = move || {
            let look = || siglost::in_file(&path, password.as_deref());
            // Without an answer nothing is said: the Signatures window tells what is wrong.
            if let Ok(Some(lost)) = catch_unwind(AssertUnwindSafe(look)) {
                let _ = send.send((id, lost));
                repaint.request_repaint();
            }
        };
        let _ = std::thread::Builder::new()
            .name("lost-signatures".into())
            .spawn(search);
    }

    /// Every frame: notes what was found. The document may be closed by now.
    pub(in crate::app) fn lost_signatures_frame(&mut self) {
        while let Ok((id, lost)) = self.lost_signatures.arrived.try_recv() {
            if let Some(doc) = self.doc_by_id(id) {
                doc.lost_signatures = lost.told(doc.signatures);
            }
        }
    }
}
