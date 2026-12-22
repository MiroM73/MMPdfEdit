//! The style bar of the shape tools (#97): line colour, fill, width, dash and opacity. A choice
//! changes the picked shape and is remembered for the new shapes of its kind.

use crate::app::*;
use crate::pdf::shape::ShapeStyle;

/// The line colours offered: black and the colours of the comments.
const LINE_COLORS: [[u8; 3]; 9] = [
    [0, 0, 0],
    [230, 40, 40],
    [255, 160, 64],
    [255, 238, 88],
    [128, 222, 92],
    [92, 206, 245],
    [40, 90, 230],
    [255, 140, 200],
    [140, 140, 140],
];
const WIDTHS: [f32; 8] = [0.5, 1.0, 2.0, 3.0, 4.0, 6.0, 8.0, 12.0];
const OPACITIES: [f32; 4] = [1.0, 0.75, 0.5, 0.25];

/// A square of a colour to choose; `true` when it was clicked.
fn swatch(ui: &mut egui::Ui, color: [u8; 3], current: bool) -> bool {
    let [r, g, b] = color;
    let button = egui::Button::new("")
        .fill(egui::Color32::from_rgb(r, g, b))
        .stroke(if current {
            ui.visuals().selection.stroke
        } else {
            ui.visuals().widgets.noninteractive.bg_stroke
        })
        .min_size(egui::Vec2::splat(uizoom::px(ui.ctx(), 18.0)));
    ui.add(button).clicked()
}

impl App {
    /// What the style bars of the four measuring tools share (#125, #200): the unit, the scale
    /// that applies, the button that opens the window for entering it, and the snapping.
    fn measure_controls(&mut self, ui: &mut egui::Ui, scale_text: &str) {
        ui.label(t!("shapebar.unit"));
        let mut unit = self.cfg.measure_unit;
        egui::ComboBox::from_id_salt("measure_unit")
            .width(uizoom::px(ui.ctx(), 56.0))
            .selected_text(unit.label())
            .show_ui(ui, |ui| {
                for u in crate::pdf::measure::Unit::ALL {
                    ui.selectable_value(&mut unit, u, u.label());
                }
            });
        if unit != self.cfg.measure_unit {
            self.cfg.measure_unit = unit;
            self.cfg_dirty = true;
        }
        ui.weak(t!("shapebar.scale", scale = scale_text));
        if ui
            .button(t!("shapebar.scale_set"))
            .on_hover_text(t!("shapebar.scale_set_tip"))
            .clicked()
        {
            self.open_scale_window();
        }
        let snap = ui
            .checkbox(&mut self.cfg.measure_snap, t!("shapebar.snap"))
            .on_hover_text(t!("shapebar.snap_tip"));
        if snap.changed() {
            self.cfg_dirty = true;
        }
    }

    /// The style bar of the Calibrate tool: the same measuring controls and a hint.
    pub(in crate::app) fn calibrate_bar(&mut self, ui: &mut egui::Ui) {
        let scale_text = self
            .doc()
            .map(|d| d.edit.scale_at(d.view.current, 0.0, 0.0).ratio_text())
            .unwrap_or_default();
        ui.horizontal_wrapped(|ui| {
            self.measure_controls(ui, &scale_text);
            ui.separator();
            ui.weak(t!("shapebar.calibrate_hint"));
        });
    }

    /// The kind the bar is for, when a shape tool is chosen (and a document is open): that of the
    /// picked shape, else that of the tool.
    pub(in crate::app) fn shape_bar_kind(&self) -> Option<ShapeKind> {
        let tool = ShapeKind::from_id(&self.cfg.tool)?;
        let edit = &self.doc()?.edit;
        Some(edit.picked_shape().map_or(tool, |(_, shape)| shape.kind()))
    }

    pub(in crate::app) fn shape_bar(&mut self, ui: &mut egui::Ui, kind: ShapeKind) {
        let picked = self
            .doc()
            .and_then(|d| d.edit.picked_shape())
            .map(|(key, shape)| (key, shape.style));
        let old = picked.map_or_else(|| self.cfg.shapes.of(kind), |(_, style)| style);
        let mut style: ShapeStyle = old;
        // The scale a measurement made now would have (that of the picked one when there is one).
        let scale_text = if kind.is_measure() {
            self.doc().map(|d| {
                d.edit
                    .picked_shape()
                    .and_then(|(_, s)| s.measure)
                    .unwrap_or_else(|| d.edit.scale_at(d.view.current, 0.0, 0.0))
                    .ratio_text()
            })
        } else {
            None
        }
        .unwrap_or_default();
        ui.horizontal_wrapped(|ui| {
            ui.label(t!("shapebar.color"));
            for color in LINE_COLORS {
                if swatch(ui, color, color == style.color) {
                    style.color = color;
                }
            }
            if kind.fills() {
                ui.separator();
                ui.label(t!("shapebar.fill"));
                let none = ui.selectable_label(style.fill.is_none(), t!("shapebar.fill.none"));
                if none.clicked() {
                    style.fill = None;
                }
                for color in crate::editing::COLORS {
                    if swatch(ui, color, style.fill == Some(color)) {
                        style.fill = Some(color);
                    }
                }
            }
            ui.separator();
            ui.label(t!("shapebar.width"));
            egui::ComboBox::from_id_salt("shape_width")
                .width(uizoom::px(ui.ctx(), 56.0))
                .selected_text(format!("{}", style.width))
                .show_ui(ui, |ui| {
                    for width in WIDTHS {
                        ui.selectable_value(&mut style.width, width, format!("{width}"));
                    }
                });
            if kind.is_measure() {
                ui.separator();
                self.measure_controls(ui, &scale_text);
            }
            if kind != ShapeKind::Pencil {
                ui.checkbox(&mut style.dashed, t!("shapebar.dashed"));
            }
            ui.label(t!("shapebar.opacity"));
            let percent = |v: f32| format!("{:.0} %", v * 100.0);
            egui::ComboBox::from_id_salt("shape_opacity")
                .width(uizoom::px(ui.ctx(), 64.0))
                .selected_text(percent(style.opacity))
                .show_ui(ui, |ui| {
                    for opacity in OPACITIES {
                        ui.selectable_value(&mut style.opacity, opacity, percent(opacity));
                    }
                });
            ui.separator();
            ui.weak(match kind {
                ShapeKind::Pencil => t!("shapebar.pencil_hint"),
                k if k.is_measure() => t!("shapebar.measure_hint"),
                _ => t!("shapebar.hint"),
            });
        });
        if style == old {
            return;
        }
        *self.cfg.shapes.of_mut(kind) = style;
        self.cfg_dirty = true;
        if let Some((key, _)) = picked
            && !self.printing_active()
            && let Some(doc) = self.doc_mut()
        {
            doc.edit.restyle_shape(key, style);
        }
    }
}
