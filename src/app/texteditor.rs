//! The editor on the page (#12): an egui text field over the box being typed, drawing with the
//! same font file, size and line breaks as the file will have.

use crate::pdf::callout::LINE;
use std::collections::HashMap;
use std::sync::Arc;

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{Color32, FontFamily, FontId};

use crate::app::search::PageOnScreen;
use crate::app::*;
use crate::editing::{Active, DocEdit};
use crate::fonts;
use crate::pdf::appearance::Font;
use crate::pdf::dark;

/// A line of text used to match egui's idea of the font size with the one of PDF.
const SAMPLE: &str = "Hamburgefontsiv 0123456789";

#[derive(Default)]
pub(in crate::app) struct PageEditor {
    /// Per font: what the size has to be multiplied by in egui.
    ratios: HashMap<String, f32>,
}

/// The text with a line break where the layout of the file wraps at a space, so that egui breaks
/// the lines at the same places. The number of characters stays, so the cursor stays right.
fn with_breaks(text: &str, font: &Font, size: f32, width: f32) -> String {
    let lines = font.layout(text, size, width);
    let mut shown = text.as_bytes().to_vec();
    for pair in lines.windows(2) {
        let (end, next) = (pair[0].end, pair[1].start);
        if next > end && matches!(shown.get(end), Some(b' ' | b'\t')) {
            shown[end] = b'\n';
        }
    }
    // Only ASCII bytes were replaced by ASCII bytes.
    String::from_utf8(shown).unwrap_or_else(|_| text.to_owned())
}

/// A colour as night reading shows it.
fn on_paper([r, g, b]: [u8; 3], dark: Dark) -> Color32 {
    let mut pixel = [r, g, b, 255];
    if dark.is_on() {
        dark::invert_lightness(&mut pixel, 1, &[]);
    }
    Color32::from_rgb(pixel[0], pixel[1], pixel[2])
}

impl PageEditor {
    /// The egui family of a font; `None` until egui has taken the font (the next frame).
    fn family(&self, ctx: &egui::Context, font: &Font) -> Option<FontFamily> {
        let name = format!("type {}", font.name());
        let family = FontFamily::Name(name.as_str().into());
        let known = ctx.fonts(|f| f.definitions().families.contains_key(&family));
        if known {
            return Some(family);
        }
        let (bytes, index) = font.file();
        let mut bytes = bytes.to_vec();
        fonts::drop_bitmap_strikes(&mut bytes, index);
        let mut data = egui::FontData::from_owned(bytes);
        data.index = index;
        // The file will have unhinted outlines and widths.
        data.tweak.hinting = Some(false);
        ctx.add_font(egui::epaint::text::FontInsert {
            name,
            data,
            families: vec![egui::epaint::text::InsertFontFamily {
                family,
                priority: egui::epaint::text::FontPriority::Highest,
            }],
        });
        ctx.request_repaint();
        None
    }

    fn ratio(&mut self, ui: &egui::Ui, font: &Font, family: &FontFamily) -> f32 {
        *self
            .ratios
            .entry(font.name().to_owned())
            .or_insert_with(|| {
                let id = FontId::new(100.0, family.clone());
                let drawn =
                    ui.fonts_mut(|f| f.layout_no_wrap(SAMPLE.into(), id, Color32::BLACK).size().x);
                let wanted = font.widest_line(SAMPLE, 100.0, f32::MAX);
                if drawn > 0.0 { wanted / drawn } else { 1.0 }
            })
    }

    /// Shows the editor of the box being typed, if its page is in view. Esc finishes it.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        edit: &mut DocEdit,
        pages: &[PageOnScreen],
        dark: Dark,
    ) {
        let Active::Typing(draft) = &mut edit.active else {
            return;
        };
        let Some(font) = draft.font.clone() else {
            return;
        };
        let Some(page) = pages.iter().find(|p| p.page == draft.note.page) else {
            return;
        };
        // egui cannot type turned text: the viewer ends the typing and says so (#113).
        if page.turned() {
            return;
        }
        let scale = page.scale;
        let Some(family) = self.family(ui.ctx(), &font) else {
            return;
        };
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            edit.finish_typing();
            ui.ctx().request_repaint();
            return;
        }
        let size = draft.note.size;
        // The box grows with its text, as the file will.
        let lines = font.layout(&draft.note.text, size, draft.note.text_width());
        draft.note.rect = draft.note.grown_to(lines.len(), font.line_height(size));
        let visible = draft.visible_rect();
        let to_screen = |x: f32, y: f32| page.point_to_screen(x, y);
        let outline = page.to_screen(&visible);
        if let Some(callout) = draft.note.callout {
            let color = draft.note.border.map_or(draft.note.color, |b| b.color);
            let stroke = egui::Stroke::new(LINE * scale, on_paper(color, dark));
            let at = |(x, y): (f32, f32)| to_screen(x, y);
            let line = [callout.start(draft.note.rect), callout.knee, callout.end].map(at);
            ui.painter().add(egui::Shape::line(line.to_vec(), stroke));
            for side in callout.head() {
                ui.painter()
                    .line_segment([at(callout.end), at(side)], stroke);
            }
        }
        if let Some(fill) = draft.note.fill {
            ui.painter().rect_filled(outline, 0.0, on_paper(fill, dark));
        }
        ui.painter().rect_stroke(
            outline,
            0.0,
            egui::Stroke::new(1.0, Color32::from_rgb(0, 120, 215)),
            egui::StrokeKind::Outside,
        );

        let format = TextFormat {
            font_id: FontId::new(size * scale * self.ratio(ui, &font, &family), family),
            color: on_paper(draft.note.color, dark),
            line_height: Some(font.line_height(size) * scale),
            ..Default::default()
        };
        let width = draft.note.text_width();
        let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, _wrap: f32| {
            let shown = with_breaks(text.as_str(), &font, size, width);
            let mut job = LayoutJob::single_section(shown, format.clone());
            // Our breaks are in; egui only cuts words that are wider than the box.
            job.wrap.max_width = width * scale * 1.02 + 2.0;
            let galley: Arc<egui::Galley> = ui.fonts_mut(|f| f.layout_job(job));
            galley
        };
        let inner = outline.shrink(draft.note.inset() * scale);
        let cursor = on_paper(draft.note.color, dark);
        let editor = window_state::window_id(ui.ctx(), "typewriter_editor");
        let response = ui
            .scope(|ui| {
                ui.visuals_mut().text_cursor.stroke.color = cursor;
                ui.put(
                    inner,
                    egui::TextEdit::multiline(&mut draft.note.text)
                        .id(editor)
                        .frame(egui::Frame::NONE)
                        .margin(egui::Margin::ZERO)
                        .desired_width(inner.width())
                        .desired_rows(1)
                        .layouter(&mut layouter),
                )
            })
            .inner;
        // The keyboard belongs to the box unless something else (the style bar) took it.
        if ui.memory(|m| m.focused().is_none()) && !egui::Popup::is_any_open(ui.ctx()) {
            response.request_focus();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::FontDefinitions;

    #[test]
    fn breaks_replace_spaces_and_keep_the_length() {
        let fonts = FontDefinitions::default();
        let bytes = fonts.font_data["Ubuntu-Light"]
            .font
            .as_ref()
            .as_ref()
            .to_vec();
        let font = Font::new(Arc::new(bytes), 0).unwrap();
        let text = "žaba skáče cez potok\nnový";
        let shown = with_breaks(text, &font, 12.0, 40.0);
        assert_eq!(shown.chars().count(), text.chars().count());
        // The lines of the editor are the lines of the file.
        let lines = font.layout(text, 12.0, 40.0);
        assert!(lines.len() > 2, "{lines:?}");
        let wanted: Vec<&str> = lines
            .iter()
            .map(|l| text[l.start..l.end].trim_end())
            .collect();
        let got: Vec<&str> = shown.split('\n').map(str::trim_end).collect();
        assert_eq!(got, wanted);
        assert_eq!(with_breaks(text, &font, 12.0, 1000.0), text);
    }
}
