//! What filling a form does with the changes of a document (#15): a click on a check box or
//! radio button, a value typed into a field. A widget is an entry of the session like an
//! annotation, so the history, the outbox and the saved state of `DocEdit` are used as they are; what
//! is new is that widgets of one field change together.

use super::{DocEdit, Expected, FormReport, Phase, Queued};
use crate::pdf::annot::{Access, Annot, Field, FieldKind};
use crate::pdf::edit::{AnnotKey, Change, Stamp};
use crate::pdf::form_format::accepts;
use crate::pdf::form_script::Format;

/// What is done to a field.
#[derive(Clone, Debug, PartialEq)]
pub enum FieldOp {
    /// Click on a check box or radio button.
    Toggle(AnnotKey),
    /// A text or a choice is the value now; `font` draws it (see `Field::font`).
    Set {
        key: AnnotKey,
        value: String,
        font: String,
    },
    /// A click on a choice of a list box that allows several: it is selected or let go (#75).
    Pick {
        key: AnnotKey,
        index: usize,
        font: String,
    },
    /// Clear Field (#123): the field is empty, off, nothing selected.
    Clear { key: AnnotKey, font: String },
}

impl DocEdit {
    /// A widget with the value last asked for, and what may be done with it.
    pub fn field(&self, key: AnnotKey) -> Option<(&Field, Access)> {
        match self.latest(key)? {
            Annot::Field(field) => Some((field, self.notes.get(&key)?.access)),
            _ => None,
        }
    }

    /// The widgets of the field `group`.
    fn widgets_of(&self, group: u64) -> Vec<(AnnotKey, Field)> {
        self.notes
            .keys()
            .filter_map(|&key| {
                let (field, access) = self.field(key)?;
                (field.group == group && access == Access::Full).then(|| (key, field.clone()))
            })
            .collect()
    }

    /// Does `op` now, or once the session is ready. `stamp` is the file the key was listed from
    /// (`None` when it came from the session), see [`DocEdit::request`].
    pub fn request_field(&mut self, op: FieldOp, stamp: Option<Stamp>) {
        match (self.phase, stamp) {
            (Phase::Ready, None) => self.run_field(op),
            (Phase::Ready, Some(stamp)) if stamp == self.stamp => self.run_field(op),
            (_, None) => {}
            // (There already and of another file: `run_queued_ops` drops it and says so.)
            (_, Some(stamp)) => {
                // The last value typed into a field is the one that counts.
                if let FieldOp::Set { key, .. } = &op {
                    self.queued.retain(
                        |q| !matches!(q, Queued::Field(FieldOp::Set { key: k, .. }, _) if k == key),
                    );
                }
                self.wait(Queued::Field(op, stamp));
            }
        }
    }

    pub(super) fn run_field(&mut self, op: FieldOp) {
        if self.phase != Phase::Ready {
            return;
        }
        let changes = match &op {
            FieldOp::Toggle(key) => self.toggle(*key),
            FieldOp::Set { key, value, font } => self.set_value(*key, value, font),
            FieldOp::Pick { key, index, font } => self.pick_choice(*key, *index, font),
            FieldOp::Clear { key, font } => self.clear_field(*key, font),
        };
        let changes = self.calculated(changes);
        if !changes.is_empty() {
            self.change_group(changes);
        }
    }

    /// `changes` of values, with the fields that are calculated from them (#78).
    fn calculated(&self, changes: Vec<Change>) -> Vec<Change> {
        let has_calculation = self.notes.values().any(|note| {
            matches!(&note.annot, Annot::Field(f)
                if f.design.scripts.as_ref().is_some_and(|s| s.calculate.known().is_some()))
        });
        if !has_calculation || changes.is_empty() {
            return changes;
        }
        let groups = super::form_fill::groups_of(self.all_fields());
        super::form_calc::with_calculations(&groups, changes, &|field| {
            self.form_font(&field.design)
        })
    }

    /// The changes of a click on a check box or radio button: every widget of the field that
    /// ends up in another state.
    fn toggle(&self, key: AnnotKey) -> Vec<Change> {
        let Some((clicked, Access::Full)) = self.field(key) else {
            return Vec::new();
        };
        let siblings = self.widgets_of(clicked.group);
        let wanted = |widget: &Field| match (&clicked.kind, &widget.kind) {
            (FieldKind::Check { .. }, _) => !clicked.checked,
            (FieldKind::Radio { on, clear }, FieldKind::Radio { on: here, .. }) => {
                if clicked.checked {
                    // Turned off again, unless the field never lets go of its choice.
                    !*clear && here == on
                } else {
                    here == on
                }
            }
            _ => widget.checked,
        };
        if !matches!(
            clicked.kind,
            FieldKind::Check { .. } | FieldKind::Radio { .. }
        ) {
            return Vec::new();
        }
        siblings
            .into_iter()
            .filter_map(|(key, widget)| {
                let checked = wanted(&widget);
                (checked != widget.checked).then_some(Change {
                    key: Some(key),
                    after: Some(Annot::Field(Field { checked, ..widget })),
                })
            })
            .collect()
    }

    /// The changes of a click on a choice of a list box that allows several: the choice is
    /// selected, or let go when it was; every widget of the field.
    fn pick_choice(&self, key: AnnotKey, index: usize, font: &str) -> Vec<Change> {
        let Some((field, Access::Full)) = self.field(key) else {
            return Vec::new();
        };
        let FieldKind::List {
            choices,
            multi: true,
        } = &field.kind
        else {
            return Vec::new();
        };
        if index >= choices.len() {
            return Vec::new();
        }
        let mut selected = field.selected.clone();
        match selected.binary_search(&index) {
            Ok(at) => {
                selected.remove(at);
            }
            Err(at) => selected.insert(at, index),
        }
        self.widgets_of(field.group)
            .into_iter()
            .filter(|(_, widget)| widget.selected != selected)
            .map(|(key, widget)| Change {
                key: Some(key),
                after: Some(Annot::Field(Field {
                    selected: selected.clone(),
                    font: font.to_owned(),
                    ..widget
                })),
            })
            .collect()
    }

    /// The changes of a new value of a text or choice field: every widget of the field. A value
    /// that the field's keystroke script does not take (#78) changes nothing and is reported.
    fn set_value(&mut self, key: AnnotKey, value: &str, font: &str) -> Vec<Change> {
        if let Some((field, Access::Full)) = self.field(key)
            && field.value != value
            && let Some(expected) = refused(field, value)
        {
            let field = field.name.clone();
            self.form_report = Some(FormReport::Refused { field, expected });
            return Vec::new();
        }
        let Some((field, Access::Full)) = self.field(key) else {
            return Vec::new();
        };
        // A list box that allows several choices is changed by `Pick`.
        if matches!(
            field.kind,
            FieldKind::Check { .. } | FieldKind::Radio { .. } | FieldKind::List { multi: true, .. }
        ) {
            return Vec::new();
        }
        self.widgets_of(field.group)
            .into_iter()
            .filter(|(_, widget)| widget.value != value)
            .map(|(key, widget)| Change {
                key: Some(key),
                after: Some(Annot::Field(Field {
                    value: value.to_owned(),
                    font: font.to_owned(),
                    ..widget
                })),
            })
            .collect()
    }
}

/// What the field takes when `value` does not fit its keystroke script. A choice of a combo box
/// is always taken.
fn refused(field: &Field, value: &str) -> Option<Expected> {
    if let FieldKind::Combo { choices, .. } = &field.kind
        && choices.iter().any(|c| c.export == value)
    {
        return None;
    }
    let format = field.design.scripts.as_ref()?.keystroke.known()?;
    (!accepts(value, format)).then(|| match format {
        Format::Number(_) => Expected::Number,
        Format::Date(pattern) => Expected::Date(pattern.clone()),
    })
}

/// A text being typed into a field of the page. It becomes one change when the field is left;
/// Save, Print and closing send it too ([`DocEdit::finish_all`]).
#[derive(Clone, Debug, PartialEq)]
pub struct FieldDraft {
    pub key: AnnotKey,
    pub text: String,
    /// The font the value will be drawn with.
    font: String,
    /// The file the key was listed from (`None`: the session).
    stamp: Option<Stamp>,
}

impl DocEdit {
    /// Starts typing into a field, which first ends the typing into another one.
    pub fn begin_field(&mut self, key: AnnotKey, text: String, font: &str, stamp: Option<Stamp>) {
        self.finish_field();
        self.field_draft = Some(FieldDraft {
            key,
            text,
            font: font.to_owned(),
            stamp,
        });
    }

    pub fn field_draft(&mut self) -> Option<&mut FieldDraft> {
        self.field_draft.as_mut()
    }

    /// Sends the text typed into a field and ends the typing.
    pub fn finish_field(&mut self) {
        if let Some(draft) = self.field_draft.take() {
            let op = FieldOp::Set {
                key: draft.key,
                value: draft.text,
                font: draft.font,
            };
            self.request_field(op, draft.stamp);
        }
    }

    /// Ends the typing and throws the text away.
    pub fn cancel_field(&mut self) {
        self.field_draft = None;
    }

    /// A field is being typed into and says something new.
    pub(super) fn field_unsaved(&self) -> bool {
        self.field_draft.as_ref().is_some_and(|d| {
            self.field(d.key)
                .is_none_or(|(field, _)| field.value != d.text)
        })
    }

    /// Whether the document has any form field (the session is ready).
    pub fn has_fields(&self) -> bool {
        let mut notes = self.notes.values();
        notes.any(|note| matches!(note.annot, Annot::Field(_)))
    }

    /// Every widget of the document with the values last asked for (the session is ready).
    pub fn all_fields(&self) -> Vec<(AnnotKey, Field, Access)> {
        self.notes
            .keys()
            .filter_map(|&key| {
                let (field, access) = self.field(key)?;
                Some((key, field.clone(), access))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editing::Out;
    use crate::pdf::annot::Choice;
    use crate::pdf::edit::{EditInfo, Listed, Meta};
    use crate::pdf::text::TextRect;

    fn widget(group: u64, kind: FieldKind, checked: bool, value: &str) -> Annot {
        Annot::Field(Field {
            page: 0,
            rect: TextRect {
                x0: 0.0,
                y0: 0.0,
                x1: 20.0,
                y1: 20.0,
            },
            name: format!("f{group}"),
            group,
            kind,
            value: value.into(),
            selected: Vec::new(),
            checked,
            font: String::new(),
            default: Vec::new(),
            required: false,
            export: None,
            design: Default::default(),
            tab: None,
        })
    }

    fn radio(group: u64, on: &str, checked: bool, clear: bool) -> Annot {
        widget(
            group,
            FieldKind::Radio {
                on: on.into(),
                clear,
            },
            checked,
            "",
        )
    }

    fn ready(annots: Vec<(AnnotKey, Annot, Access)>) -> DocEdit {
        let mut edit = DocEdit::default();
        edit.ready(EditInfo {
            annots: annots
                .into_iter()
                .map(|(key, annot, access)| Listed {
                    key,
                    annot,
                    access,
                    meta: Meta::default(),
                })
                .collect(),
            ..EditInfo::default()
        });
        edit
    }

    /// The keys and states of the changes of the only request in the outbox.
    fn sent(edit: &mut DocEdit) -> Vec<(AnnotKey, bool)> {
        let mut outs = edit.take_outbox(|_| None);
        assert_eq!(outs.len(), 1, "{outs:?}");
        let Out::Apply { changes } = outs.remove(0) else {
            panic!("not a change");
        };
        changes
            .iter()
            .map(|c| match &c.after {
                Some(Annot::Field(f)) => (c.key.unwrap(), f.checked),
                other => panic!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn a_radio_button_turns_the_others_of_its_field_off_in_one_step() {
        let mut edit = ready(vec![
            (1, radio(7, "A", true, true), Access::Full),
            (2, radio(7, "B", false, true), Access::Full),
            (3, radio(8, "A", false, true), Access::Full),
        ]);
        edit.request_field(FieldOp::Toggle(2), None);
        assert_eq!(sent(&mut edit), vec![(1, false), (2, true)]);
    }

    #[test]
    fn radio_buttons_with_the_same_state_turn_on_together() {
        let mut edit = ready(vec![
            (1, radio(7, "A", false, true), Access::Full),
            (2, radio(7, "B", false, true), Access::Full),
            (3, radio(7, "A", false, true), Access::Full),
        ]);
        edit.request_field(FieldOp::Toggle(3), None);
        assert_eq!(sent(&mut edit), vec![(1, true), (3, true)]);
    }

    #[test]
    fn the_checked_radio_button_goes_off_unless_the_field_forbids_it() {
        let mut edit = ready(vec![(1, radio(7, "A", true, true), Access::Full)]);
        edit.request_field(FieldOp::Toggle(1), None);
        assert_eq!(sent(&mut edit), vec![(1, false)]);
        let mut edit = ready(vec![(1, radio(7, "A", true, false), Access::Full)]);
        edit.request_field(FieldOp::Toggle(1), None);
        assert!(edit.take_outbox(|_| None).is_empty());
    }

    #[test]
    fn a_check_box_of_several_widgets_changes_them_all() {
        let check = |checked| widget(5, FieldKind::Check { on: "Yes".into() }, checked, "");
        let mut edit = ready(vec![
            (1, check(false), Access::Full),
            (2, check(false), Access::Full),
        ]);
        edit.request_field(FieldOp::Toggle(1), None);
        assert_eq!(sent(&mut edit), vec![(1, true), (2, true)]);
    }

    #[test]
    fn a_read_only_field_is_not_changed() {
        let mut edit = ready(vec![(1, radio(7, "A", false, true), Access::View)]);
        edit.request_field(FieldOp::Toggle(1), None);
        assert!(edit.take_outbox(|_| None).is_empty());
    }

    #[test]
    fn a_value_goes_to_every_widget_of_its_field_with_the_font() {
        let text = || FieldKind::Text {
            multiline: false,
            password: false,
            comb: false,
            max_len: None,
        };
        let mut edit = ready(vec![
            (1, widget(5, text(), false, "old"), Access::Full),
            (2, widget(5, text(), false, "old"), Access::Full),
            (3, widget(6, text(), false, "other"), Access::Full),
        ]);
        let op = |value: &str| FieldOp::Set {
            key: 1,
            value: value.into(),
            font: "Arial".into(),
        };
        edit.request_field(op("old"), None);
        assert!(edit.take_outbox(|_| None).is_empty(), "nothing changes");
        edit.request_field(op("new"), None);
        let outs = edit.take_outbox(|_| None);
        let Out::Apply { changes } = &outs[0] else {
            panic!();
        };
        let values: Vec<_> = changes
            .iter()
            .map(|c| match &c.after {
                Some(Annot::Field(f)) => (c.key.unwrap(), f.value.clone(), f.font.clone()),
                _ => panic!(),
            })
            .collect();
        assert_eq!(
            values,
            vec![
                (1, "new".into(), "Arial".into()),
                (2, "new".into(), "Arial".into())
            ]
        );
    }

    /// No font was chosen in the settings and the installed ones are not listed yet: the change has
    /// to wait for the list, or it would be sent without a font and refused (#122).
    #[test]
    fn a_value_without_a_font_name_waits_for_the_usual_font() {
        let kind = FieldKind::Text {
            multiline: false,
            password: false,
            comb: false,
            max_len: None,
        };
        let mut edit = ready(vec![(1, widget(5, kind, false, ""), Access::Full)]);
        edit.request_field(
            FieldOp::Set {
                key: 1,
                value: "x".into(),
                font: String::new(),
            },
            None,
        );
        assert_eq!(edit.outbox_fonts(|_| None), [""]);
        assert_eq!(edit.outbox_fonts(|_| Some("Usual".into())), ["Usual"]);
    }

    #[test]
    fn picking_choices_of_a_multi_select_list_selects_and_lets_go() {
        let choice = |n: &str| Choice {
            export: n.into(),
            label: n.into(),
        };
        let list = |selected: Vec<usize>| {
            let Annot::Field(field) = widget(
                9,
                FieldKind::List {
                    choices: vec![choice("a"), choice("b"), choice("c")],
                    multi: true,
                },
                false,
                "",
            ) else {
                unreachable!()
            };
            Annot::Field(Field { selected, ..field })
        };
        let selected = |edit: &mut DocEdit| -> Vec<Vec<usize>> {
            let mut outs = edit.take_outbox(|_| None);
            let Out::Apply { changes } = outs.remove(0) else {
                panic!("not a change");
            };
            changes
                .iter()
                .map(|c| match &c.after {
                    Some(Annot::Field(f)) => f.selected.clone(),
                    other => panic!("{other:?}"),
                })
                .collect()
        };
        let pick = |index| FieldOp::Pick {
            key: 1,
            index,
            font: "Arial".into(),
        };
        // Two widgets of one field change together; the picks add up, in order.
        let mut edit = ready(vec![
            (1, list(vec![2]), Access::Full),
            (2, list(vec![2]), Access::Full),
        ]);
        edit.request_field(pick(0), None);
        assert_eq!(selected(&mut edit), vec![vec![0, 2], vec![0, 2]]);
        edit.request_field(pick(2), None);
        assert_eq!(selected(&mut edit), vec![vec![0], vec![0]]);
        // Nothing past the choices, and a typed value does nothing to such a list.
        edit.request_field(pick(7), None);
        edit.request_field(
            FieldOp::Set {
                key: 1,
                value: "b".into(),
                font: "Arial".into(),
            },
            None,
        );
        assert!(edit.take_outbox(|_| None).is_empty());
    }

    #[test]
    fn a_click_before_the_session_waits_for_it_and_a_draft_counts_as_unsaved() {
        let mut edit = DocEdit::default();
        let stamp = Some((10, std::time::SystemTime::UNIX_EPOCH));
        edit.request_field(FieldOp::Toggle(1), Some(stamp));
        assert!(edit.has_queued());
        let choice = || Choice {
            export: "a".into(),
            label: "A".into(),
        };
        let combo = FieldKind::Combo {
            choices: vec![choice()],
            editable: true,
        };
        let mut edit = ready(vec![(1, widget(5, combo, false, ""), Access::Full)]);
        assert!(!edit.unsaved());
        edit.begin_field(1, "typed".into(), "Arial", None);
        assert!(edit.unsaved());
        edit.finish_all();
        assert_eq!(edit.take_outbox(|_| None).len(), 1);
    }
}
