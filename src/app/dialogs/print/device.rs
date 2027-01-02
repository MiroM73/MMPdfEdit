//! Duplex and colour in the Print window (#253). Both controls show and change the `DEVMODE` of the
//! dialog, the same one the driver's property box edits, so the two always agree.

use super::{Kind, PrintDialog};
use crate::app::*;
use crate::print::devmode::{self, Sides};
use crate::print::layout::Part;

/// Why none of the settings of the printer can be changed now (a translation key).
fn blocked(dlg: &PrintDialog) -> Option<&'static str> {
    if dlg.printer.is_empty() {
        Some("print.no_printer")
    } else if dlg.device.support().is_none() {
        Some("print.device.asking")
    } else if dlg.properties.is_some() {
        Some("print.device.box_open")
    } else if !devmode::can_change(dlg.mode()) {
        Some("print.device.no_settings")
    } else {
        None
    }
}

/// Why duplex cannot be switched.
fn duplex_blocked(dlg: &PrintDialog) -> Option<&'static str> {
    blocked(dlg).or_else(|| match dlg.device.support()?.duplex {
        Some(true) => None,
        Some(false) => Some("print.duplex.none"),
        None => Some("print.duplex.unknown"),
    })
}

/// Why *Color* cannot be chosen. A driver that does not say may have it.
fn color_blocked(dlg: &PrintDialog) -> Option<&'static str> {
    let none = dlg.device.support().is_some_and(|s| s.color == Some(false));
    blocked(dlg).or(none.then_some("print.color.none"))
}

/// Whether the job is printed in colour; `None` = not known yet.
fn in_color(dlg: &PrintDialog) -> Option<bool> {
    let support = dlg.device.support()?;
    Some(support.color != Some(false) && devmode::color(dlg.mode()).unwrap_or(true))
}

/// The sides that will be printed, as far as they are known.
fn sides(dlg: &PrintDialog) -> Sides {
    let duplex = || dlg.device.support()?.duplex;
    devmode::printed_sides(dlg.mode(), duplex)
}

/// The sides a booklet job is set to, whatever the window had: over the short edge when both are
/// printed, one for the front or the back sides alone (a printer with duplex as its default would
/// put two fronts on one sheet). `None`: the printer cannot print on both sides, the settings stay.
pub(in crate::app) fn booklet_sides(dlg: &PrintDialog, part: Part) -> Option<Sides> {
    match part {
        Part::Both => {
            let duplex = dlg.device.support()?.duplex;
            (duplex == Some(true)).then_some(Sides::ShortEdge)
        }
        Part::Front | Part::Back => Some(Sides::One),
    }
}

/// The sides of the job, as far as they are known.
pub(super) fn job_sides(dlg: &PrintDialog) -> Sides {
    let booklet = (dlg.kind == Kind::Booklet)
        .then(|| booklet_sides(dlg, dlg.part))
        .flatten();
    booklet.unwrap_or_else(|| sides(dlg))
}

/// A control that is off for the reason `why`.
fn add(ui: &mut egui::Ui, why: Option<&str>, widget: impl egui::Widget) -> egui::Response {
    let response = ui.add_enabled(why.is_none(), widget);
    match why {
        Some(key) => response.on_disabled_hover_text(t!(key)),
        None => response,
    }
}

/// The rows of the grid.
pub(super) fn rows(ui: &mut egui::Ui, dlg: &mut PrintDialog) {
    dlg.device.follow(&dlg.printer, ui.ctx());

    ui.label(t!("print.sides"));
    ui.horizontal(|ui| {
        let booklet = (dlg.kind == Kind::Booklet).then_some("print.duplex.booklet");
        let why = booklet.or_else(|| duplex_blocked(dlg));
        let sides = job_sides(dlg);
        let mut wanted = sides;
        let mut duplex = sides.two();
        if add(
            ui,
            why,
            egui::Checkbox::new(&mut duplex, t!("print.duplex")),
        )
        .changed()
        {
            wanted = if duplex { Sides::LongEdge } else { Sides::One };
        }
        let why = why.or((!sides.two()).then_some("print.duplex.off"));
        for (edge, label, hint) in [
            (
                Sides::LongEdge,
                "print.duplex.long",
                "print.duplex.long.hint",
            ),
            (
                Sides::ShortEdge,
                "print.duplex.short",
                "print.duplex.short.hint",
            ),
        ] {
            // While duplex is off, the edge it starts with is marked.
            let chosen = sides == edge || (!sides.two() && edge == Sides::LongEdge);
            let button = add(ui, why, egui::RadioButton::new(chosen, t!(label)));
            if button.on_hover_text(t!(hint)).clicked() {
                wanted = edge;
            }
        }
        if wanted != sides {
            dlg.change(|mode| devmode::set_sides(mode, wanted));
        }
    });
    ui.end_row();

    ui.label(t!("print.color"));
    ui.horizontal(|ui| {
        let now = in_color(dlg);
        for (color, label, why) in [
            (true, "print.color.color", color_blocked(dlg)),
            (false, "print.color.bw", blocked(dlg)),
        ] {
            let button = egui::RadioButton::new(now == Some(color), t!(label));
            // Also a click on the one that is marked: what was a default is now asked for.
            if add(ui, why, button).clicked() {
                dlg.change(|mode| devmode::set_color(mode, color));
            }
        }
    });
    ui.end_row();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::printing::Device;
    use crate::pdf::PrinterSupport;
    use crate::print::devmode::tests::sample;

    fn dialog(duplex: Option<bool>, color: Option<bool>, defaults: Vec<u8>) -> PrintDialog {
        let support = PrinterSupport {
            duplex,
            color,
            defaults,
        };
        PrintDialog {
            printer: "p".into(),
            device: Device::pretend("p", support),
            ..PrintDialog::default()
        }
    }

    #[test]
    fn what_the_printer_cannot_do_is_off_with_a_reason() {
        let dlg = dialog(Some(true), Some(true), sample());
        assert_eq!((duplex_blocked(&dlg), color_blocked(&dlg)), (None, None));
        let dlg = dialog(Some(false), Some(false), sample());
        assert_eq!(duplex_blocked(&dlg), Some("print.duplex.none"));
        assert_eq!(color_blocked(&dlg), Some("print.color.none"));
        // Black and white is there, and it is what is marked.
        assert_eq!((blocked(&dlg), in_color(&dlg)), (None, Some(false)));
        // Settings with two sides are of no use to it: nothing is ticked.
        let mut two = sample();
        devmode::set_sides(&mut two, Sides::LongEdge);
        assert_eq!(sides(&dialog(Some(false), None, two.clone())), Sides::One);
        assert_eq!(sides(&dialog(None, None, two.clone())), Sides::LongEdge);
        assert_eq!(sides(&dialog(Some(true), None, two)), Sides::LongEdge);
        let dlg = dialog(None, None, sample());
        assert_eq!(duplex_blocked(&dlg), Some("print.duplex.unknown"));
        assert_eq!((color_blocked(&dlg), in_color(&dlg)), (None, Some(true)));
        let dlg = dialog(Some(true), Some(true), Vec::new());
        assert_eq!(blocked(&dlg), Some("print.device.no_settings"));
        let mut dlg = dialog(Some(true), Some(true), sample());
        dlg.properties = Some(("p".into(), std::sync::mpsc::channel().1));
        assert_eq!(duplex_blocked(&dlg), Some("print.device.box_open"));
        dlg.device = Device::default();
        assert_eq!(duplex_blocked(&dlg), Some("print.device.asking"));
        assert_eq!(in_color(&dlg), None);
        dlg.printer.clear();
        assert_eq!(blocked(&dlg), Some("print.no_printer"));
    }

    #[test]
    fn the_window_and_the_property_box_share_the_settings() {
        let mut defaults = sample();
        devmode::set_sides(&mut defaults, Sides::ShortEdge);
        let mut dlg = dialog(Some(true), Some(true), defaults.clone());
        // Nothing was changed: the default is shown, and the job still gets no settings.
        assert_eq!(devmode::sides(dlg.mode()), Some(Sides::ShortEdge));
        assert!(dlg.devmode.is_empty());
        // A change starts from the defaults and keeps the rest of them.
        dlg.change(|mode| devmode::set_color(mode, false));
        assert_eq!(in_color(&dlg), Some(false));
        assert_eq!(devmode::sides(&dlg.devmode), Some(Sides::ShortEdge));
        assert_eq!(dlg.devmode[96..], defaults[96..]);
        // What the property box gives back is what the window shows.
        let mut answer = dlg.devmode.clone();
        devmode::set_color(&mut answer, true);
        devmode::set_sides(&mut answer, Sides::One);
        dlg.devmode = answer;
        assert_eq!(in_color(&dlg), Some(true));
        assert_eq!(devmode::sides(dlg.mode()), Some(Sides::One));
    }
}
