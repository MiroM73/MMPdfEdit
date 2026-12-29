//! The style bar of the typewriter (#12): font, size and colour. A choice changes the box being
//! typed or the selected one, and is remembered for the new boxes. The markup tools (#13) have a
//! bar with their colour.

use crate::app::typewriter::Fonts;
use crate::app::*;
use crate::editing::{Active, Restyle};
use crate::pdf::annot::MarkupKind;

/// A tool with a colour of its own (the bar under the tabs).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) enum ColorTool {
    Mark(MarkupKind),
    Note,
}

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
    /// The markup or Sticky Note tool that is chosen, if one is (and a document is open).
    pub(in crate::app) fn color_tool(&self) -> Option<ColorTool> {
        self.doc()?;
        if self.cfg.tool == "sticky_note" {
            return Some(ColorTool::Note);
        }
        [
            MarkupKind::Highlight,
            MarkupKind::Underline,
            MarkupKind::StrikeOut,
        ]
        .into_iter()
        .find(|&k| crate::tools::markup_tool_id(k) == self.cfg.tool)
        .map(ColorTool::Mark)
    }

    /// The colour of new marks or notes of the chosen tool.
    pub(in crate::app) fn color_bar(&mut self, ui: &mut egui::Ui, tool: ColorTool) {
        let current = match tool {
            ColorTool::Mark(kind) => self.mark_color(kind),
            ColorTool::Note => self.cfg.note_color,
        };
        let mut chosen = None;
        ui.horizontal(|ui| {
            ui.label(t!("markbar.color"));
            for swatch in crate::editing::COLORS {
                let [r, g, b] = swatch;
                let button = egui::Button::new("")
                    .fill(egui::Color32::from_rgb(r, g, b))
                    .stroke(if swatch == current {
                        ui.visuals().selection.stroke
                    } else {
                        ui.visuals().widgets.noninteractive.bg_stroke
                    })
                    .min_size(egui::Vec2::splat(uizoom::px(ui.ctx(), 18.0)));
                if ui.add(button).clicked() {
                    chosen = Some(swatch);
                }
            }
            ui.separator();
            ui.weak(match tool {
                ColorTool::Mark(_) => t!("markbar.hint"),
                ColorTool::Note => t!("markbar.note_hint"),
            });
        });
        if let Some(color) = chosen {
            let slot = match tool {
                ColorTool::Mark(MarkupKind::Highlight) => &mut self.cfg.highlight_color,
                ColorTool::Mark(MarkupKind::Underline) => &mut self.cfg.underline_color,
                ColorTool::Mark(MarkupKind::StrikeOut) => &mut self.cfg.strikeout_color,
                ColorTool::Note => &mut self.cfg.note_color,
            };
            *slot = color;
            self.cfg_dirty = true;
        }
    }

    pub(in crate::app) fn style_bar_shown(&self) -> bool {
        crate::tools::is_text_tool(&self.cfg.tool) && self.doc().is_some()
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

        // A font still being read is shown as chosen already.
        let font = self
            .typing
            .choosing
            .as_ref()
            .map_or(font, |c| c.name.clone());

        let mut change = None;
        ui.horizontal(|ui| {
            if matches!(self.typing.fonts, Fonts::Unknown | Fonts::Scanning(_)) {
                ui.label(t!("type.reading_fonts"));
                return;
            }
            ui.label(t!("type.font"));
            if let Some(name) = self.font_list(ui, &font) {
                self.choose_font(ui.ctx(), name);
            }
            ui.label(t!("type.size"));
            egui::ComboBox::from_id_salt("type_size")
                .width(uizoom::px(ui.ctx(), 56.0))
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
                    .min_size(egui::Vec2::splat(uizoom::px(ui.ctx(), 18.0)));
                if ui.add(button).clicked() {
                    change = Some(Restyle::Color(swatch));
                }
            }
            let mut custom = self.typing.picking.unwrap_or(color);
            if ui.color_edit_button_srgb(&mut custom).changed() {
                self.typing.picking = Some(custom);
            }
            // One change when the pointer lets go, not one per move in the picker (which is in the
            // window with the focus; the others know nothing of the pointer).
            if self.win.id == self.windows.focused
                && !ui.input(|i| i.pointer.any_down())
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
            self.restyle(ui.ctx(), &change, true);
        }
    }

    /// The list of the installed fonts with a search box. Returns the font chosen.
    fn font_list(&mut self, ui: &mut egui::Ui, current: &str) -> Option<String> {
        let found = crate::fonts::find(self.typing.list(), current);
        let label = found.map_or(current, |f| &f.label).to_owned();
        let mut chosen = None;
        let typing = &mut self.typing;
        let mut filter = std::mem::take(&mut typing.filter);
        egui::ComboBox::from_id_salt("type_font")
            .width(uizoom::px(ui.ctx(), 200.0))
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
