//! The Calibrate window (Comment → Measure → Calibrate, #125): a line was drawn over something of
//! known length; this asks how long it really is, and sets the scale of the page or of the whole
//! document. Nothing is written to the file: the scale is kept with the document and every
//! measurement made with it carries it.

use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::pdf::measure::{Scale, Unit};

/// What the window is about: the line drawn, and what was typed.
#[derive(Default)]
pub(in crate::app) struct CalibrateDialog {
    /// The document the line was drawn in; the window goes when another one is shown.
    doc: Option<DocId>,
    /// The page of the line (view index).
    page: usize,
    /// Its length in points of the page.
    points: f64,
    /// Its length at the scale that applied when it was drawn: "125.0 mm".
    measured: String,
    /// What was typed for the real length.
    text: String,
    unit: Unit,
    /// The whole document, not this page only.
    whole: bool,
    focus: bool,
}

enum Request {
    Apply { scale: Scale, whole: bool },
    Close,
}

/// The number typed for a length: a decimal comma or point; positive and finite, else `None`.
pub(in crate::app) fn parse_length(text: &str) -> Option<f64> {
    let value: f64 = text.trim().replace(',', ".").parse().ok()?;
    (value.is_finite() && value > 0.0).then_some(value)
}

impl App {
    /// A line was drawn with the Calibrate tool: opens the window for it.
    pub(in crate::app) fn open_calibrate(&mut self) {
        let unit = self.cfg.measure_unit;
        let Some(doc) = self.doc() else {
            return;
        };
        let Some(line) = doc.edit.calibration_line().filter(|l| l.done) else {
            return;
        };
        let points = doc.edit.calibration_points().unwrap_or_default();
        let scale = doc.edit.scale_at(line.page, line.from.0, line.from.1);
        self.calibrate_dlg = CalibrateDialog {
            doc: Some(doc.id),
            page: line.page,
            points,
            measured: scale.length_text(&[line.from, line.to]),
            text: String::new(),
            unit,
            whole: false,
            focus: true,
        };
        self.calibrate_win.open();
    }

    pub(in crate::app) fn calibrate_window(&mut self, ctx: &egui::Context) {
        if !self.calibrate_win.is_open() {
            return;
        }
        let mut dlg = std::mem::take(&mut self.calibrate_dlg);
        // The window belongs to the document the line was drawn in.
        if self.doc().map(|d| d.id) != dlg.doc {
            self.calibrate_win.close();
            if let Some(id) = dlg.doc
                && let Some(doc) = self.doc_by_id(id)
            {
                doc.edit.clear_calibration_line();
            }
            return;
        }
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("calibrate.title"),
            default_size: [440.0, 250.0],
            min_size: [380.0, 220.0],
            on_top: false,
        };
        let mut window = std::mem::replace(&mut self.calibrate_win, ToolWindow::new("calibrate"));
        let mut state = std::mem::take(&mut self.cfg.calibrate_window);
        let before = state.clone();
        let mut request = None;
        window.show(ctx, native, &spec, &mut state, |ui| {
            request = calibrate_ui(ui, &mut dlg);
        });
        self.calibrate_win = window;
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.calibrate_window = state;
        let (id, page) = (dlg.doc, dlg.page);
        let unit = dlg.unit;
        self.calibrate_dlg = dlg;
        // Closed with its cross or Esc.
        let request = request.or_else(|| (!self.calibrate_win.is_open()).then_some(Request::Close));
        match request {
            Some(Request::Apply { scale, whole }) => {
                let text = t!("calibrate.done", scale = scale.ratio_text());
                if let Some(id) = id
                    && let Some(doc) = self.doc_by_id(id)
                {
                    doc.edit.calibrate((!whole).then_some(page), scale);
                    doc.edit.clear_calibration_line();
                }
                self.cfg.measure_unit = unit;
                self.cfg_dirty = true;
                self.calibrate_win.close();
                self.info(text);
                self.set_tool("distance");
            }
            Some(Request::Close) => {
                self.calibrate_win.close();
                if let Some(id) = id
                    && let Some(doc) = self.doc_by_id(id)
                {
                    doc.edit.clear_calibration_line();
                }
            }
            None => {}
        }
    }
}

fn calibrate_ui(ui: &mut egui::Ui, dlg: &mut CalibrateDialog) -> Option<Request> {
    let mut request = None;
    ui.label(t!("calibrate.measured", length = dlg.measured.as_str()));
    ui.add_space(6.0);
    ui.label(t!("calibrate.real"));
    let mut accepted = false;
    ui.horizontal(|ui| {
        let field = ui.add(
            egui::TextEdit::singleline(&mut dlg.text)
                .desired_width(uizoom::px(ui.ctx(), 110.0))
                .hint_text("100"),
        );
        if std::mem::take(&mut dlg.focus) {
            field.request_focus();
        }
        accepted = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        egui::ComboBox::from_id_salt("calibrate_unit")
            .selected_text(dlg.unit.label())
            .width(uizoom::px(ui.ctx(), 64.0))
            .show_ui(ui, |ui| {
                for unit in Unit::ALL {
                    ui.selectable_value(&mut dlg.unit, unit, unit.label());
                }
            });
    });
    let value = parse_length(&dlg.text);
    if value.is_none() && !dlg.text.trim().is_empty() {
        ui.colored_label(ui.visuals().error_fg_color, t!("calibrate.invalid"));
    }
    ui.add_space(6.0);
    ui.radio_value(&mut dlg.whole, false, t!("calibrate.this_page"));
    ui.radio_value(&mut dlg.whole, true, t!("calibrate.whole"));
    ui.add_space(8.0);
    let scale = value.and_then(|v| Scale::calibrated(dlg.points, v, dlg.unit));
    ui.horizontal(|ui| {
        let ok = ui.add_enabled(scale.is_some(), egui::Button::new(t!("calibrate.ok")));
        if (ok.clicked() || (accepted && scale.is_some()))
            && let Some(scale) = scale
        {
            request = Some(Request::Apply {
                scale,
                whole: dlg.whole,
            });
        }
        if ui.button(t!("calibrate.cancel")).clicked() {
            request = Some(Request::Close);
        }
    });
    request
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_length_takes_a_comma_or_a_point_and_refuses_the_rest() {
        assert_eq!(parse_length("100"), Some(100.0));
        assert_eq!(parse_length(" 12,5 "), Some(12.5));
        assert_eq!(parse_length("0.25"), Some(0.25));
        for bad in ["", "abc", "0", "-3", "1e400", "NaN", "inf", "1,2,3"] {
            assert_eq!(parse_length(bad), None, "{bad}");
        }
    }
}
