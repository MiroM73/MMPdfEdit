//! The rows of the Print window about several pages per sheet and booklet (#260).

use super::PrintDialog;
use crate::app::*;
use crate::print::layout::{COUNTS, Order, Part};

/// What the *Layout* box chooses; the rest of a [`crate::print::layout::Layout`] is chosen in the
/// row below it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum Kind {
    #[default]
    Single,
    /// Pages per sheet.
    Grid(u8),
    Booklet,
}

impl Kind {
    fn all() -> impl Iterator<Item = Kind> {
        std::iter::once(Kind::Single)
            .chain(COUNTS.map(Kind::Grid))
            .chain([Kind::Booklet])
    }

    fn label(self) -> String {
        match self {
            Kind::Single => t!("print.layout.single"),
            Kind::Grid(count) => t!("print.layout.grid", count = count),
            Kind::Booklet => t!("print.layout.booklet"),
        }
    }
}

const PARTS: [(Part, &str); 3] = [
    (Part::Both, "print.booklet.both"),
    (Part::Front, "print.booklet.front"),
    (Part::Back, "print.booklet.back"),
];

/// What to do with the paper, or why Front and Back are there (a translation key).
fn hint(dlg: &PrintDialog) -> Option<&'static str> {
    match dlg.part {
        Part::Both => {
            let duplex = dlg.device.support()?.duplex;
            (duplex == Some(false)).then_some("print.booklet.no_duplex")
        }
        Part::Front => Some("print.booklet.front.hint"),
        Part::Back => Some("print.booklet.back.hint"),
    }
}

/// The rows of the grid of the window.
pub(super) fn rows(ui: &mut egui::Ui, dlg: &mut PrintDialog, order: &mut Order, border: &mut bool) {
    ui.label(t!("print.layout"));
    egui::ComboBox::from_id_salt("print_layout")
        .selected_text(dlg.kind.label())
        .show_ui(ui, |ui| {
            for kind in Kind::all() {
                ui.selectable_value(&mut dlg.kind, kind, kind.label());
            }
        });
    ui.end_row();

    match dlg.kind {
        Kind::Single => {}
        Kind::Grid(_) => {
            ui.label(t!("print.order"));
            ui.horizontal(|ui| {
                ui.radio_value(order, Order::Across, t!("print.order.across"));
                ui.radio_value(order, Order::Down, t!("print.order.down"));
                ui.checkbox(border, t!("print.border"));
            });
            ui.end_row();
        }
        Kind::Booklet => {
            ui.label(t!("print.booklet"));
            ui.vertical(|ui| {
                let chosen = PARTS.iter().find(|(part, _)| *part == dlg.part);
                egui::ComboBox::from_id_salt("print_booklet")
                    .selected_text(chosen.map_or_else(String::new, |(_, key)| t!(key)))
                    .show_ui(ui, |ui| {
                        for (part, key) in PARTS {
                            ui.selectable_value(&mut dlg.part, part, t!(key));
                        }
                    });
                if let Some(key) = hint(dlg) {
                    ui.set_max_width(uizoom::px(ui.ctx(), 300.0));
                    ui.add(egui::Label::new(egui::RichText::new(t!(key)).weak()).wrap());
                }
            });
            ui.end_row();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::printing::Device;
    use crate::pdf::PrinterSupport;
    use crate::print::devmode::{Sides, tests::sample};

    #[test]
    fn a_booklet_sets_the_sides_and_says_what_to_do() {
        let mut dlg = PrintDialog {
            printer: "p".into(),
            kind: Kind::Booklet,
            ..Default::default()
        };
        let support = |duplex| PrinterSupport {
            duplex,
            color: None,
            defaults: sample(),
        };
        // Not known yet.
        assert_eq!(super::super::booklet_sides(&dlg, Part::Both), None);
        assert_eq!(hint(&dlg), None);
        for (duplex, both) in [
            (Some(true), Some(Sides::ShortEdge)),
            (Some(false), None),
            (None, None),
        ] {
            dlg.device = Device::pretend("p", support(duplex));
            let sides = |part| super::super::booklet_sides(&dlg, part);
            assert_eq!(sides(Part::Both), both);
            assert_eq!(sides(Part::Front), Some(Sides::One));
            assert_eq!(sides(Part::Back), Some(Sides::One));
        }
        dlg.device = Device::pretend("p", support(Some(false)));
        assert_eq!(hint(&dlg), Some("print.booklet.no_duplex"));
        dlg.part = Part::Back;
        assert_eq!(hint(&dlg), Some("print.booklet.back.hint"));
    }
}
