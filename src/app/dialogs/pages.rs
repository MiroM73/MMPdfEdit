//! The choice of pages of the export windows (Export to Word, Export Tables): all, the page in
//! view or a range.

use super::export::range_message;
use crate::app::document::DocView;
use crate::app::*;
use crate::print::parse_range;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Which {
    #[default]
    All,
    Current,
    Range,
}

/// The pages (from 0) of the choice; `Err` is the message about the range.
pub(super) fn chosen_pages(
    which: Which,
    range_text: &str,
    doc: &DocView,
) -> Result<Vec<usize>, String> {
    match which {
        Which::All => Ok((0..doc.pages.len()).collect()),
        Which::Current => Ok(vec![doc.view.current]),
        Which::Range => parse_range(range_text, doc.pages.len()).map_err(|e| range_message(&e)),
    }
}

/// The radio buttons; `pages` of the document and the page in view (from 0).
pub(super) fn page_choice(
    ui: &mut egui::Ui,
    busy: bool,
    which: &mut Which,
    range_text: &mut String,
    pages: usize,
    current: usize,
) {
    ui.add_enabled_ui(!busy, |ui| {
        ui.vertical(|ui| {
            ui.radio_value(which, Which::All, t!("export.all", count = pages));
            ui.radio_value(
                which,
                Which::Current,
                t!("export.current", page = current + 1),
            );
            ui.horizontal(|ui| {
                ui.radio_value(which, Which::Range, t!("export.range"));
                let edit = ui.add(
                    egui::TextEdit::singleline(range_text)
                        .hint_text(t!("insert.pages.hint"))
                        .desired_width(uizoom::px(ui.ctx(), 150.0)),
                );
                if edit.changed() {
                    *which = Which::Range;
                }
            });
        });
    });
}
