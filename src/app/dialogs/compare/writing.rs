//! Compare Documents (#124, #202): the buttons that write the result (the report and the marked
//! copy) and what they do. A child of `compare.rs`: it works on the private types of the window.

use super::*;
use crate::app::saving::MarkedCopy;

impl App {
    /// *Save report…*: HTML or text, as the name of the file says.
    pub(super) fn save_compare_report(&mut self) {
        if !matches!(self.compare_dlg.phase, Phase::Done(_)) {
            return;
        }
        let dialog = rfd::FileDialog::new()
            .set_title(t!("compare.save_report"))
            .set_file_name("comparison.html")
            .add_filter(t!("compare.filter.html"), &["html"])
            .add_filter(t!("compare.filter.text"), &["txt"]);
        let Some(path) = self.save_target(dialog) else {
            return;
        };
        let text = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("txt"));
        let Phase::Done(done) = &self.compare_dlg.phase else {
            return;
        };
        let [older, newer] = &done.names;
        let content = if text {
            report::text_report(&done.cmp, older, newer)
        } else {
            report::html_report(&done.cmp, older, newer)
        };
        match save::write(&path, &Content::Bytes(content.into_bytes()), None) {
            Ok(_) => self.info(t!("compare.report_saved", path = path.display())),
            Err(e) => self.info(t!("compare.report_failed", error = e)),
        }
    }

    /// *Save marked copy…*: the newer document with a comment for every difference, written to a
    /// new file. The copy is made of the revision that was compared, whichever tab is active.
    pub(super) fn save_marked_copy(&mut self) {
        let Phase::Done(done) = &self.compare_dlg.phase else {
            return;
        };
        let (id, revision) = done.ids[index(Side::Newer)];
        if self.compare_stale(done) {
            self.info(t!("compare.marked_stale"));
            return;
        }
        let Some(doc) = self.compare_doc(id) else {
            return;
        };
        let marked = MarkedCopy {
            cmp: done.cmp.clone(),
            sizes: doc.pages.iter().map(|p| (p.width, p.height)).collect(),
            revision,
        };
        self.start_marked_copy(id, marked);
    }
}

/// *Save report…* and *Save marked copy…*, each with the reason when it is switched off.
pub(super) fn save_buttons(
    ui: &mut egui::Ui,
    dlg: &CompareDialog,
    view: &View,
    request: &mut Option<Request>,
) {
    let Phase::Done(done) = &dlg.phase else {
        ui.add_enabled(false, egui::Button::new(t!("compare.save_marked")));
        ui.add_enabled(false, egui::Button::new(t!("compare.save_report")));
        return;
    };
    let marked = ui.add_enabled(
        !view.copy_denied && !view.stale && !view.comment_denied && !done.cmp.changes.is_empty(),
        egui::Button::new(t!("compare.save_marked")),
    );
    if marked.clicked() {
        *request = Some(Request::SaveMarked);
    }
    if view.copy_denied {
        marked.on_disabled_hover_text(t!("compare.marked_denied"));
    } else if view.comment_denied {
        marked.on_disabled_hover_text(t!("compare.marked_no_comments"));
    } else if view.stale {
        marked.on_disabled_hover_text(t!("compare.marked_stale"));
    } else if done.cmp.changes.is_empty() {
        marked.on_disabled_hover_text(t!("compare.marked_none"));
    }
    let report = ui.add_enabled(
        !view.copy_denied && !view.stale,
        egui::Button::new(t!("compare.save_report")),
    );
    if report.clicked() {
        *request = Some(Request::SaveReport);
    }
    if view.copy_denied {
        report.on_disabled_hover_text(t!("compare.report_denied"));
    }
}
