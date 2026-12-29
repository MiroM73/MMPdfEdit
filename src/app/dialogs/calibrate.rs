//! The Calibrate window (Comment → Measure → Calibrate, #125): a line was drawn over something of
//! known length; this asks how long it really is, and sets the scale of the page or of the whole
//! document. The scale can also be entered as a ratio (`1 : 100`), with or without a line: the
//! button *Scale…* of the style bar of the measuring tools opens the window without one (#200).
//! Nothing is written to the file: the scale is kept with the document and every measurement made
//! with it carries it.

use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::pdf::measure::{Scale, Unit, parse_ratio};

/// What the scale is given by.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum Mode {
    /// The real length of the line that was drawn.
    #[default]
    Line,
    /// The ratio of the drawing: `1 : 100`.
    Ratio,
}

/// What the window is about: the line drawn, and what was typed.
#[derive(Default)]
pub(in crate::app) struct CalibrateDialog {
    /// A line was drawn (the window was opened by it); without one only the ratio is offered.
    has_line: bool,
    mode: Mode,
    /// What was typed for the ratio: the real length of 1 of the paper.
    ratio: String,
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

/// The scale the window says now: `None` while what was typed is not a usable number.
fn chosen_scale(dlg: &CalibrateDialog) -> Option<Scale> {
    match dlg.mode {
        Mode::Line if dlg.has_line => {
            Scale::calibrated(dlg.points, parse_length(&dlg.text)?, dlg.unit)
        }
        Mode::Line => None,
        Mode::Ratio => Scale::from_ratio(parse_ratio(&dlg.ratio)?, dlg.unit),
    }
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
            has_line: true,
            mode: Mode::Line,
            ratio: scale.ratio_field().unwrap_or_default(),
            doc: Some(doc.id),
            page: line.page,
            points,
            measured: scale.length_text(&[line.from, line.to]),
            text: String::new(),
            unit,
            whole: false,
            focus: true,
        };
        self.calibrate_win.open_from(self.win.id, false);
    }

    /// *Scale…* of the style bar: the window for the page in view, without a line; the ratio is
    /// entered.
    pub(in crate::app) fn open_scale_window(&mut self) {
        let unit = self.cfg.measure_unit;
        let Some(doc) = self.doc() else {
            return;
        };
        // A line that waits for its length has its window already.
        if doc.edit.calibration_line().is_some_and(|l| l.done) && self.calibrate_win.is_open() {
            return;
        }
        let page = doc.view.current;
        let scale = doc.edit.scale_at(page, 0.0, 0.0);
        self.calibrate_dlg = CalibrateDialog {
            has_line: false,
            mode: Mode::Ratio,
            ratio: scale.ratio_field().unwrap_or_default(),
            doc: Some(doc.id),
            page,
            unit,
            focus: true,
            ..CalibrateDialog::default()
        };
        self.calibrate_win.open_from(self.win.id, false);
    }

    pub(in crate::app) fn calibrate_window(&mut self, ctx: &egui::Context) {
        if !self.calibrate_win.is_open() {
            return;
        }
        let mut dlg = std::mem::take(&mut self.calibrate_dlg);
        // The window belongs to the document the line was drawn in.
        if self.doc().map(|d| d.id) != dlg.doc {
            self.calibrate_win.close();
            if dlg.has_line
                && let Some(id) = dlg.doc
                && let Some(doc) = self.doc_by_id(id)
            {
                doc.edit.clear_calibration_line();
            }
            return;
        }
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("calibrate.title"),
            default_size: [460.0, 330.0],
            min_size: [400.0, 290.0],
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
        let (id, page, had_line) = (dlg.doc, dlg.page, dlg.has_line);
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
                    if had_line {
                        doc.edit.clear_calibration_line();
                    }
                }
                self.cfg.measure_unit = unit;
                self.cfg_dirty = true;
                self.calibrate_win.close();
                self.info(text);
                // With a line the next thing is to measure; the style bar's button leaves the
                // tool as it was.
                if had_line {
                    self.set_tool("distance");
                }
            }
            Some(Request::Close) => {
                self.calibrate_win.close();
                if had_line
                    && let Some(id) = id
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
    let mut accepted = false;
    let focus = std::mem::take(&mut dlg.focus);
    let has_line = dlg.has_line;
    // The line of the drawing: the real length of what was drawn over.
    ui.add_enabled_ui(has_line, |ui| {
        ui.radio_value(&mut dlg.mode, Mode::Line, t!("calibrate.mode_line"));
    });
    if dlg.mode == Mode::Line && has_line {
        ui.horizontal(|ui| {
            ui.add_space(uizoom::px(ui.ctx(), 18.0));
            ui.label(t!("calibrate.measured", length = dlg.measured.as_str()));
        });
        ui.horizontal(|ui| {
            ui.add_space(uizoom::px(ui.ctx(), 18.0));
            ui.label(t!("calibrate.real"));
            let field = ui.add(
                egui::TextEdit::singleline(&mut dlg.text)
                    .desired_width(uizoom::px(ui.ctx(), 110.0))
                    .hint_text("100"),
            );
            if focus {
                field.request_focus();
            }
            accepted |= field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.label(dlg.unit.label());
        });
        if parse_length(&dlg.text).is_none() && !dlg.text.trim().is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, t!("calibrate.invalid"));
        }
    }
    ui.add_space(4.0);
    ui.radio_value(&mut dlg.mode, Mode::Ratio, t!("calibrate.mode_ratio"));
    if dlg.mode == Mode::Ratio {
        ui.horizontal(|ui| {
            ui.add_space(uizoom::px(ui.ctx(), 18.0));
            ui.label("1 :");
            let field = ui.add(
                egui::TextEdit::singleline(&mut dlg.ratio)
                    .desired_width(uizoom::px(ui.ctx(), 110.0))
                    .hint_text("100"),
            );
            if focus {
                field.request_focus();
            }
            accepted |= field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        });
        if parse_ratio(&dlg.ratio).is_none() && !dlg.ratio.trim().is_empty() {
            ui.colored_label(ui.visuals().error_fg_color, t!("calibrate.invalid"));
        }
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(t!("calibrate.unit"));
        egui::ComboBox::from_id_salt("calibrate_unit")
            .selected_text(dlg.unit.label())
            .width(uizoom::px(ui.ctx(), 64.0))
            .show_ui(ui, |ui| {
                for unit in Unit::ALL {
                    ui.selectable_value(&mut dlg.unit, unit, unit.label());
                }
            });
    });
    ui.add_space(4.0);
    ui.radio_value(&mut dlg.whole, false, t!("calibrate.this_page"));
    ui.radio_value(&mut dlg.whole, true, t!("calibrate.whole"));
    ui.add_space(8.0);
    let scale = chosen_scale(dlg);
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

    #[test]
    fn the_scale_comes_from_the_line_or_from_the_ratio() {
        let mut dlg = CalibrateDialog {
            has_line: true,
            points: 100.0,
            text: "50".into(),
            ratio: "1 : 100".into(),
            unit: Unit::Cm,
            ..CalibrateDialog::default()
        };
        let line = chosen_scale(&dlg).unwrap();
        assert!((line.mm_per_point - 5.0 * 10.0 / 10.0).abs() < 1e-9);
        dlg.mode = Mode::Ratio;
        let ratio = chosen_scale(&dlg).unwrap();
        assert_eq!(ratio.unit, Unit::Cm);
        assert!((ratio.ratio() - 100.0).abs() < 1e-9);
        // Without a line only the ratio counts; nonsense gives nothing.
        dlg.has_line = false;
        assert!(chosen_scale(&dlg).is_some());
        dlg.mode = Mode::Line;
        assert!(chosen_scale(&dlg).is_none());
        dlg.mode = Mode::Ratio;
        dlg.ratio = "0".into();
        assert!(chosen_scale(&dlg).is_none());
    }
}
