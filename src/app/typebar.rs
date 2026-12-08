//! The style bar of the typewriter (#12): font, size and colour. A choice changes the box being
//! typed or the selected one, and is remembered for the new boxes.

use crate::app::typewriter::Fonts;
use crate::app::*;
use crate::editing::{Active, Restyle};

const SIZES: [f32; 15] = [
    8.0, 9.0, 10.0, 11.0, 12.0, 14.0, 16.0, 18.0, 20.0, 24.0, 28.0, 32.0, 36.0, 48.0, 72.0,
];
const COLORS: [[u8; 3]; 5] = [
    [0, 0, 0],
    [0, 51, 204],
    [204, 0, 0],
    [0, 128, 0],
    [255, 255, 255],
];

impl App {
    pub(in crate::app) fn style_bar_shown(&self) -> bool {
        self.cfg.tool == "typewriter" && self.doc().is_some()
    }

    pub(in crate::app) fn style_bar(&mut self, ui: &mut egui::Ui) {
        // What the bar shows: the box being typed or selected, else the style of new boxes.
        let edit = self.doc().map(|d| &d.edit);
        let box_style = edit.and_then(|e| match &e.active {
            Active::Typing(draft) => Some(&draft.note),
            Active::Selected(key) => e.note(*key),
            _ => None,
        });
        let (font, size, color) = match box_style {
            Some(note) => (note.font.clone(), note.size, note.color),
            None => (
                self.typing
                    .style
                    .as_ref()
                    .map_or_else(String::new, |s| s.font.name().to_owned()),
                self.cfg.type_size,
                self.cfg.type_color,
            ),
        };
        // Characters of the box that its font cannot show.
        let missing: String = match edit.map(|e| &e.active) {
            Some(Active::Typing(draft)) => draft
                .font
                .as_ref()
                .map(|f| f.missing(&draft.note.text).into_iter().collect())
                .unwrap_or_default(),
            _ => String::new(),
        };

        let mut change = None;
        ui.horizontal(|ui| {
            if matches!(self.typing.fonts, Fonts::Unknown | Fonts::Scanning(_)) {
                ui.label(t!("type.reading_fonts"));
                return;
            }
            ui.label(t!("type.font"));
            if let Some(name) = self.font_list(ui, &font) {
                match self.typing.font(&name) {
                    Some(loaded) => change = Some(Restyle::Font(loaded)),
                    None => self.info(t!("type.font_failed")),
                }
            }
            ui.label(t!("type.size"));
            egui::ComboBox::from_id_salt("type_size")
                .width(56.0)
                .selected_text(format!("{size}"))
                .show_ui(ui, |ui| {
                    for s in SIZES {
                        if ui.selectable_label(s == size, format!("{s}")).clicked() {
                            change = Some(Restyle::Size(s));
                        }
                    }
                });
            ui.label(t!("type.color"));
            for swatch in COLORS {
                let [r, g, b] = swatch;
                let button = egui::Button::new("")
                    .fill(egui::Color32::from_rgb(r, g, b))
                    .stroke(if swatch == color {
                        ui.visuals().selection.stroke
                    } else {
                        ui.visuals().widgets.noninteractive.bg_stroke
                    })
                    .min_size(egui::vec2(18.0, 18.0));
                if ui.add(button).clicked() {
                    change = Some(Restyle::Color(swatch));
                }
            }
            let mut custom = self.typing.picking.unwrap_or(color);
            if ui.color_edit_button_srgb(&mut custom).changed() {
                self.typing.picking = Some(custom);
            }
            // One change when the pointer lets go, not one per move in the picker.
            if !ui.input(|i| i.pointer.any_down())
                && let Some(picked) = self.typing.picking.take()
            {
                change = Some(Restyle::Color(picked));
            }
            ui.separator();
            if missing.is_empty() {
                ui.weak(t!("type.hint"));
            } else {
                let warning = t!("type.missing", characters = missing);
                ui.colored_label(ui.visuals().warn_fg_color, warning);
            }
        });

        if let Some(change) = change {
            match &change {
                Restyle::Font(font) => self.cfg.type_font = font.name().to_owned(),
                Restyle::Size(size) => self.cfg.type_size = *size,
                Restyle::Color(color) => self.cfg.type_color = *color,
            }
            self.cfg_dirty = true;
            self.refresh_style();
            if let Some(doc) = self.tabs.get_mut(self.active).and_then(|t| t.doc.as_mut()) {
                doc.edit.restyle(&change);
            }
        }
    }

    /// The list of the installed fonts with a search box. Returns the font chosen.
    fn font_list(&mut self, ui: &mut egui::Ui, current: &str) -> Option<String> {
        let label = self
            .typing
            .list()
            .iter()
            .find(|f| f.name == current)
            .map_or(current, |f| &f.label)
            .to_owned();
        let mut chosen = None;
        let typing = &mut self.typing;
        let mut filter = std::mem::take(&mut typing.filter);
        egui::ComboBox::from_id_salt("type_font")
            .width(200.0)
            .height(360.0)
            .selected_text(label)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show_ui(ui, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut filter)
                        .hint_text(t!("type.search_font"))
                        .desired_width(f32::INFINITY),
                );
                let wanted = filter.to_lowercase();
                for entry in typing.list() {
                    if !entry.label.to_lowercase().contains(&wanted) {
                        continue;
                    }
                    if ui
                        .selectable_label(entry.name == current, &entry.label)
                        .clicked()
                    {
                        chosen = Some(entry.name.clone());
                        ui.close();
                    }
                }
            });
        typing.filter = filter;
        chosen
    }
}
