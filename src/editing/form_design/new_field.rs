//! The names and the first look of new fields (#122); part of Edit Form.

use super::*;

impl DocEdit {
    pub(super) fn names(&self) -> Vec<&str> {
        let fields = self.form_fields();
        let known = fields.into_iter().map(|(_, f)| f.name.as_str());
        known
            .chain(self.form.handed.iter().map(String::as_str))
            .collect()
    }

    /// The next name of a kind: `Text1`, `Text2` … after the highest number in use, not in use.
    pub fn next_name(&self, kind: NewField) -> String {
        let stem = kind.stem();
        let names = self.names();
        let top = names
            .iter()
            .filter_map(|n| n.strip_prefix(stem)?.parse::<u32>().ok())
            .max()
            .unwrap_or(0);
        (top + 1..)
            .map(|n| format!("{stem}{n}"))
            .find(|name| {
                let inside = format!("{name}.");
                !names.iter().any(|n| n == name || n.starts_with(&inside))
            })
            .unwrap_or_default()
    }

    /// The radio button the new one joins: a selected one.
    fn radio_to_join(&self) -> Option<&Field> {
        self.selected_fields_ref()
            .into_iter()
            .find(|f| matches!(f.kind, FieldKind::Radio { .. }))
    }

    pub(super) fn selected_fields_ref(&self) -> Vec<&Field> {
        self.form
            .selection
            .iter()
            .filter_map(|&k| self.design_field(k))
            .collect()
    }

    /// The field a tool makes at `rect`, with the usual look and the next free name; a radio button
    /// joins the group of the selected one, with the next free on-state.
    pub fn new_field(&self, kind: NewField, page: usize, rect: TextRect) -> Field {
        let mut design = usual_design(kind);
        let mut name = self.next_name(kind);
        let mut required = false;
        let mut default = Vec::new();
        let field_kind = match kind {
            NewField::Text => FieldKind::Text {
                multiline: false,
                password: false,
                comb: false,
                max_len: None,
            },
            NewField::Check => FieldKind::Check {
                on: "Yes".to_owned(),
            },
            NewField::Radio => {
                let mut clear = false;
                let mut on = "1".to_owned();
                if let Some(sibling) = self.radio_to_join() {
                    name.clone_from(&sibling.name);
                    design = (*sibling.design).clone();
                    required = sibling.required;
                    default.clone_from(&sibling.default);
                    if let FieldKind::Radio { clear: c, .. } = sibling.kind {
                        clear = c;
                    }
                    let used: Vec<&str> = self
                        .form_fields()
                        .into_iter()
                        .filter(|(_, f)| f.name == sibling.name)
                        .filter_map(|(_, f)| match &f.kind {
                            FieldKind::Radio { on, .. } => Some(on.as_str()),
                            _ => None,
                        })
                        .collect();
                    on = (1..)
                        .map(|n| n.to_string())
                        .find(|n| !used.contains(&n.as_str()))
                        .unwrap_or(on);
                }
                FieldKind::Radio { on, clear }
            }
            NewField::Combo => FieldKind::Combo {
                choices: Vec::new(),
                editable: false,
            },
            NewField::List => FieldKind::List {
                choices: Vec::new(),
                multi: false,
            },
            NewField::Button => FieldKind::Button,
        };
        let mut field = Field {
            page,
            rect,
            name,
            group: 0,
            kind: field_kind,
            value: String::new(),
            selected: Vec::new(),
            checked: false,
            font: String::new(),
            default,
            required,
            export: None,
            design: Arc::new(design),
            tab: self.next_tab(page),
        };
        if field.draws_text() {
            field.font = self.form_font(&field.design.font);
        }
        field
    }

    /// Creates a field of `kind`; it is selected when the worker has made it.
    pub(super) fn create_field(&mut self, kind: NewField, page: usize, rect: TextRect) -> bool {
        if self.phase != Phase::Ready {
            return false;
        }
        let field = self.new_field(kind, page, rect);
        self.form.handed.insert(field.name.clone());
        self.form.select_new = true;
        self.finish_typing();
        self.change(None, Some(Annot::Field(field)));
        true
    }
}
