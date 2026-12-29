//! The properties window of form fields (#122): name, tooltip, look and what belongs to the kind of
//! the field. It follows the selection of Edit Form mode. What it edits is a `Props`; **Apply** turns
//! it into changes (`editing::props_changes`, where every rule is and is tested) and sends them as
//! one step of the history, for every widget of the field. A value that cannot be used is said in
//! the window and nothing is sent.

use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::editing::{ActionProps, ChoiceRow, KindProps, MarkStyle, Props, PropsError};
use crate::pdf::edit::AnnotKey;
use crate::pdf::field_design::FormFont;

pub(in crate::app) struct FieldDialog {
    doc: DocId,
    /// The selection the window was made for, and the state of the document then.
    keys: Vec<AnnotKey>,
    revision: u64,
    /// What the window showed first, and what it shows now.
    before: Props,
    now: Props,
    several: bool,
    error: Option<String>,
}

/// What the buttons of the window asked for.
#[derive(Default)]
struct Asked {
    apply: bool,
    close: bool,
}

/// The sentence for a value that cannot be used.
fn message(error: &PropsError) -> String {
    match error {
        PropsError::EmptyName => t!("field.err.empty_name"),
        PropsError::DotInName => t!("field.err.dot"),
        PropsError::BadName => t!("field.err.bad_name"),
        PropsError::NameTaken(name) => t!("field.err.taken", name = name),
        PropsError::EmptyOnState => t!("field.err.on_state"),
        PropsError::OnStateTaken(on) => t!("field.err.on_taken", on = on),
        PropsError::BadLimit => t!("field.err.limit"),
        PropsError::CombNeedsLimit => t!("field.err.comb"),
        PropsError::TooLong(max) => t!("field.err.too_long", max = max),
        PropsError::ChoiceNoLabel => t!("field.err.choice_label"),
        PropsError::ChoiceTwice(export) => t!("field.err.choice_twice", export = export),
        PropsError::BadAddress => t!("field.err.address"),
        PropsError::BadNumber => t!("field.err.number"),
        PropsError::BadDefault => t!("field.err.default"),
    }
}

/// A colour that may be missing: a check box and the colour button.
fn colour_row(ui: &mut egui::Ui, label: String, value: &mut Option<[u8; 3]>, usual: [u8; 3]) {
    ui.label(label);
    ui.horizontal(|ui| {
        let mut on = value.is_some();
        if ui.checkbox(&mut on, "").changed() {
            *value = on.then_some(usual);
        }
        match value {
            Some(rgb) => {
                ui.color_edit_button_srgb(rgb);
            }
            None => {
                ui.weak(t!("field.none"));
            }
        }
    });
    ui.end_row();
}

fn font_name(font: &FormFont) -> String {
    match font {
        FormFont::Helvetica => "Helvetica".to_owned(),
        FormFont::Times => "Times".to_owned(),
        FormFont::Courier => "Courier".to_owned(),
        FormFont::Other(name) => t!("field.font_other", name = name),
    }
}

/// The look: font, size, colours, border, alignment.
fn look_ui(ui: &mut egui::Ui, now: &mut Props, text: bool) {
    egui::Grid::new("field_look")
        .num_columns(2)
        .spacing([10.0, 6.0])
        .show(ui, |ui| {
            if text {
                ui.label(t!("field.font"));
                egui::ComboBox::from_id_salt("field_font")
                    .selected_text(font_name(&now.font))
                    .show_ui(ui, |ui| {
                        for font in [FormFont::Helvetica, FormFont::Times, FormFont::Courier] {
                            let name = font_name(&font);
                            ui.selectable_value(&mut now.font, font, name);
                        }
                        if let FormFont::Other(_) = &now.font {
                            let name = font_name(&now.font);
                            let _ = ui.selectable_label(true, name);
                        }
                    });
                ui.end_row();
                ui.label(t!("field.size"));
                ui.horizontal(|ui| {
                    ui.checkbox(&mut now.auto_size, t!("field.auto"));
                    ui.add_enabled(
                        !now.auto_size,
                        egui::DragValue::new(&mut now.size)
                            .range(1.0..=200.0)
                            .speed(0.2),
                    );
                });
                ui.end_row();
            }
            ui.label(t!("field.text_color"));
            ui.color_edit_button_srgb(&mut now.color);
            ui.end_row();
            colour_row(ui, t!("field.background"), &mut now.background, [255; 3]);
            colour_row(ui, t!("field.border"), &mut now.border, [0; 3]);
            ui.label(t!("field.border_width"));
            ui.add(
                egui::DragValue::new(&mut now.border_width)
                    .range(0.0..=20.0)
                    .speed(0.1),
            );
            ui.end_row();
            if text {
                ui.label(t!("field.align"));
                ui.horizontal(|ui| {
                    ui.radio_value(&mut now.align, 0, t!("field.left"));
                    ui.radio_value(&mut now.align, 1, t!("field.centre"));
                    ui.radio_value(&mut now.align, 2, t!("field.right"));
                });
                ui.end_row();
            }
        });
}

fn mark_combo(ui: &mut egui::Ui, mark: &mut MarkStyle) {
    egui::ComboBox::from_id_salt("field_mark")
        .selected_text(t!(mark.label()))
        .show_ui(ui, |ui| {
            for style in MarkStyle::ALL {
                ui.selectable_value(mark, style, t!(style.label()));
            }
        });
}

/// What was done to a row of the table of choices.
enum Row {
    Up(usize),
    Down(usize),
    Remove(usize),
}

fn choices_ui(ui: &mut egui::Ui, choices: &mut Vec<ChoiceRow>, with_default: bool) {
    let mut done = None;
    egui::Grid::new("field_choices")
        .num_columns(5)
        .spacing([6.0, 4.0])
        .show(ui, |ui| {
            ui.weak(t!("field.label"));
            ui.weak(t!("field.export_col"));
            if with_default {
                ui.weak(t!("field.default"));
            } else {
                ui.label("");
            }
            ui.label("");
            ui.label("");
            ui.end_row();
            let last = choices.len().saturating_sub(1);
            for (at, row) in choices.iter_mut().enumerate() {
                // (A grid gives a text field no more than its column has: the column starts
                // as wide as the least size of its cells.)
                ui.add(
                    egui::TextEdit::singleline(&mut row.label)
                        .min_size(egui::vec2(150.0, 0.0))
                        .desired_width(150.0),
                );
                ui.add(
                    egui::TextEdit::singleline(&mut row.export)
                        .hint_text(row.label.clone())
                        .min_size(egui::vec2(110.0, 0.0))
                        .desired_width(110.0),
                );
                if with_default {
                    ui.checkbox(&mut row.default, "");
                } else {
                    ui.label("");
                }
                ui.horizontal(|ui| {
                    if ui.add_enabled(at > 0, egui::Button::new("↑")).clicked() {
                        done = Some(Row::Up(at));
                    }
                    if ui.add_enabled(at < last, egui::Button::new("↓")).clicked() {
                        done = Some(Row::Down(at));
                    }
                });
                if ui.button("✕").clicked() {
                    done = Some(Row::Remove(at));
                }
                ui.end_row();
            }
        });
    match done {
        Some(Row::Up(at)) => choices.swap(at, at - 1),
        Some(Row::Down(at)) => choices.swap(at, at + 1),
        Some(Row::Remove(at)) => {
            choices.remove(at);
        }
        None => {}
    }
    if ui.button(t!("field.add_choice")).clicked() {
        choices.push(ChoiceRow::default());
    }
}

/// A default that is one of the choices (or none).
fn default_combo(ui: &mut egui::Ui, choices: &[ChoiceRow], default: &mut String) {
    let shown = choices
        .iter()
        .find(|c| c.export_or_label() == default)
        .map_or_else(|| default.clone(), |c| c.label.clone());
    egui::ComboBox::from_id_salt("field_default")
        .selected_text(if shown.is_empty() {
            t!("field.none")
        } else {
            shown
        })
        .show_ui(ui, |ui| {
            ui.selectable_value(default, String::new(), t!("field.none"));
            for choice in choices.iter().filter(|c| !c.label.trim().is_empty()) {
                ui.selectable_value(default, choice.export_or_label().to_owned(), &choice.label);
            }
        });
}

/// What belongs to the kind of the field.
fn options_ui(ui: &mut egui::Ui, kind: &mut KindProps) {
    match kind {
        KindProps::Text {
            multiline,
            password,
            comb,
            max_len,
            default,
        } => {
            ui.checkbox(multiline, t!("field.multiline"));
            ui.checkbox(password, t!("field.password"));
            ui.horizontal(|ui| {
                ui.label(t!("field.max_len"));
                ui.add(
                    egui::TextEdit::singleline(max_len)
                        .hint_text(t!("field.none"))
                        .desired_width(70.0),
                );
                ui.checkbox(comb, t!("field.comb"));
            });
            ui.horizontal(|ui| {
                ui.label(t!("field.default"));
                ui.add(egui::TextEdit::singleline(default).desired_width(f32::INFINITY));
            });
        }
        KindProps::Check { on, mark } => {
            ui.horizontal(|ui| {
                ui.label(t!("field.export"));
                ui.add(egui::TextEdit::singleline(on).desired_width(100.0));
            });
            ui.horizontal(|ui| {
                ui.label(t!("field.mark"));
                mark_combo(ui, mark);
            });
        }
        KindProps::Radio { on, clear, mark } => {
            ui.horizontal(|ui| {
                ui.label(t!("field.export"));
                ui.add(egui::TextEdit::singleline(on).desired_width(100.0));
            });
            ui.checkbox(clear, t!("field.clear"));
            ui.horizontal(|ui| {
                ui.label(t!("field.mark"));
                mark_combo(ui, mark);
            });
        }
        KindProps::Combo {
            choices,
            editable,
            default,
        } => {
            ui.checkbox(editable, t!("field.editable"));
            choices_ui(ui, choices, false);
            ui.horizontal(|ui| {
                ui.label(t!("field.default"));
                if *editable {
                    ui.add(egui::TextEdit::singleline(default).desired_width(120.0));
                }
                default_combo(ui, choices, default);
            });
        }
        KindProps::List {
            choices,
            multi,
            default,
        } => {
            ui.checkbox(multi, t!("field.multi"));
            choices_ui(ui, choices, *multi);
            if !*multi {
                ui.horizontal(|ui| {
                    ui.label(t!("field.default"));
                    default_combo(ui, choices, default);
                });
            }
        }
        KindProps::Button { caption, action } => {
            ui.horizontal(|ui| {
                ui.label(t!("field.caption"));
                ui.add(egui::TextEdit::singleline(caption).desired_width(f32::INFINITY));
            });
            ui.label(t!("field.action"));
            let kept = matches!(action, ActionProps::Kept);
            ui.radio_value(action, ActionProps::None, t!("field.action_none"));
            if kept {
                ui.radio_value(action, ActionProps::Kept, t!("field.action_kept"));
            }
            let web = matches!(action, ActionProps::Web(_));
            if ui.radio(web, t!("field.action_web")).clicked() && !web {
                *action = ActionProps::Web(String::new());
            }
            if let ActionProps::Web(uri) = action {
                ui.add(
                    egui::TextEdit::singleline(uri)
                        .hint_text("https://")
                        .desired_width(f32::INFINITY),
                );
            }
            ui.radio_value(action, ActionProps::Reset, t!("field.action_reset"));
        }
    }
}

/// The contents of the window. Enter in the name field applies.
fn contents(ui: &mut egui::Ui, state: &mut FieldDialog) -> Asked {
    let mut asked = Asked::default();
    let height = (ui.available_height() - 44.0).max(120.0);
    egui::ScrollArea::vertical()
        .max_height(height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if state.several {
                ui.weak(t!("field.several", count = state.keys.len()));
            }
            let now = &mut state.now;
            ui.strong(t!("field.sec_general"));
            egui::Grid::new("field_general")
                .num_columns(2)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    if !state.several {
                        let radio = matches!(now.kind, KindProps::Radio { .. });
                        ui.label(if radio {
                            t!("field.group")
                        } else {
                            t!("field.name")
                        });
                        ui.horizontal(|ui| {
                            if !now.prefix.is_empty() {
                                ui.weak(&now.prefix);
                            }
                            let name = ui.add(
                                egui::TextEdit::singleline(&mut now.name).desired_width(220.0),
                            );
                            if name.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                asked.apply = true;
                            }
                        });
                        ui.end_row();
                        ui.label(t!("field.tooltip"));
                        ui.add(
                            egui::TextEdit::singleline(&mut now.tooltip)
                                .desired_width(f32::INFINITY),
                        );
                        ui.end_row();
                    }
                    ui.label("");
                    ui.checkbox(&mut now.read_only, t!("field.read_only"));
                    ui.end_row();
                    ui.label("");
                    ui.checkbox(&mut now.required, t!("field.required"));
                    ui.end_row();
                });
            ui.add_space(6.0);
            ui.strong(t!("field.sec_look"));
            let text = state.several
                || !matches!(
                    state.now.kind,
                    KindProps::Check { .. } | KindProps::Radio { .. }
                );
            look_ui(ui, &mut state.now, text);
            if !state.several {
                ui.add_space(6.0);
                ui.strong(t!("field.sec_options"));
                options_ui(ui, &mut state.now.kind);
            }
        });
    if let Some(error) = &state.error {
        ui.colored_label(egui::Color32::from_rgb(230, 150, 40), error);
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        if ui.button(t!("field.apply")).clicked() {
            asked.apply = true;
        }
        if ui.button(t!("field.ok")).clicked() {
            asked.apply = true;
            asked.close = true;
        }
        if ui.button(t!("field.close")).clicked() {
            asked.close = true;
        }
    });
    asked
}

impl App {
    /// Form → Field Properties…, a double click on a field, Enter on the selection.
    pub(in crate::app) fn open_field_window(&mut self) {
        let Some(id) = self.doc().map(|d| d.id) else {
            return;
        };
        self.prepare_session(id);
        self.field_dialog = None;
        self.field_win.open_from(self.win.id, false);
    }

    /// The window follows the selection: it is made again when the selection or the fields changed.
    fn field_dialog_for(&self, old: Option<FieldDialog>) -> Option<FieldDialog> {
        let doc = self.doc()?;
        let keys: Vec<AnnotKey> = doc.edit.form_selection().iter().copied().collect();
        let revision = doc.edit.revision;
        if let Some(old) = old
            && old.doc == doc.id
            && old.keys == keys
            && old.revision == revision
        {
            return Some(old);
        }
        let selected = doc.edit.selected_fields();
        let first = Props::of(&selected.first()?.1);
        Some(FieldDialog {
            doc: doc.id,
            several: selected.len() > 1,
            keys,
            revision,
            before: first.clone(),
            now: first,
            error: None,
        })
    }

    pub(in crate::app) fn field_window(&mut self, ctx: &egui::Context) {
        if !self.field_win.is_open() {
            return;
        }
        let old = self.field_dialog.take();
        let mut state = self.field_dialog_for(old);
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("field.props_title"),
            default_size: [480.0, 600.0],
            min_size: [400.0, 320.0],
            on_top: true,
        };
        let mut window = std::mem::replace(&mut self.field_win, ToolWindow::new("field_props"));
        let mut geometry = std::mem::take(&mut self.cfg.field_window);
        let before = geometry.clone();
        let mut asked = Asked::default();
        window.show(ctx, native, &spec, &mut geometry, |ui| {
            match state.as_mut() {
                Some(state) => asked = contents(ui, state),
                None => {
                    ui.weak(t!("field.hint"));
                    if ui.button(t!("field.close")).clicked() {
                        asked.close = true;
                    }
                }
            }
        });
        if asked.apply
            && let Some(state) = state.as_mut()
        {
            self.apply_field_props(state);
            // A refused value keeps the window open, whatever button was pressed.
            if state.error.is_some() {
                asked.close = false;
            }
        }
        if asked.close {
            window.close();
        }
        if geometry != before {
            self.cfg_dirty = true;
        }
        self.cfg.field_window = geometry;
        self.field_dialog = state;
        self.field_win = window;
    }

    /// Turns what the window shows into changes and sends them, or says why not.
    fn apply_field_props(&mut self, state: &mut FieldDialog) {
        if self.printing_active() {
            self.info(t!("edit.error.printing"));
            return;
        }
        let font = self.cfg.type_font.clone();
        let Some(doc) = self.doc_mut() else {
            return;
        };
        let (targets, all) = (doc.edit.selected_fields(), doc.edit.form_all());
        match crate::editing::props_changes(&state.before, &state.now, &targets, &all, &font) {
            Ok(changes) => {
                state.error = None;
                doc.edit.apply_form_changes(changes);
            }
            Err(error) => state.error = Some(message(&error)),
        }
    }
}
