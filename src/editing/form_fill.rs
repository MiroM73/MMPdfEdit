//! Filling a whole form at once (#123): the values of a form data file, Reset Form and Clear Field.
//! Every one of them is built here as a group of changes of the widgets (never as a toggle: a check
//! box is set to the state the file says) and goes out as one step of the history. The rules the
//! worker applies to a value (`/MaxLen`, the choices of a combo or list box, read-only fields) are
//! checked first by the very same function, so a value that would be refused is skipped and counted
//! instead of making the whole group fail.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::form_font::own_fonts;
use super::{DocEdit, Phase, Queued, form_font_name, with_calculations};
use crate::pdf::annot::{Access, Annot, Choice, Field, FieldKind};
use crate::pdf::edit::{AnnotKey, Change, field_value_fits};
use crate::pdf::form::OFF;
use crate::pdf::formdata::FormData;

/// Form data to put into the document.
#[derive(Clone, Debug, PartialEq)]
pub struct FormFill {
    pub data: FormData,
    /// CSV rows after the first, which are not used (for the info line).
    pub extra_rows: usize,
    /// The font values are drawn with (the typewriter's font of Preferences).
    pub font: String,
}

/// What an import, reset or clear did, for the info line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormReport {
    Imported {
        filled: usize,
        /// Fields of the file that were not used: unknown, read-only or not fitting.
        skipped: usize,
        extra_rows: usize,
    },
    Reset {
        count: usize,
    },
    /// Something else is changing the pages: nothing was done.
    Busy,
    /// A typed value that the keystroke script of the field does not take (#78): the old value
    /// stays.
    Refused {
        field: String,
        expected: Expected,
    },
}

/// What a field with a keystroke script takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expected {
    Number,
    /// The pattern of the date.
    Date(String),
}

/// The widgets of one field.
pub type Group = Vec<(AnnotKey, Field, Access)>;

/// What a field is to hold.
#[derive(Clone, Debug, PartialEq)]
enum Wanted {
    /// A text, or the export value of a combo box or a list box that allows one choice.
    Text(String),
    /// The indexes of the choices of a list box that allows several (sorted).
    Choices(Vec<usize>),
    /// The state of a check box or radio group: the name of an on-state or `Off`.
    State(String),
}

/// The indexes of the choices with these export values, each value taking the first choice with it
/// that is not taken yet; `None` when a value is no choice.
fn indexes(choices: &[Choice], values: &[String]) -> Option<Vec<usize>> {
    let mut found: Vec<usize> = Vec::new();
    for wanted in values {
        let at = choices
            .iter()
            .enumerate()
            .position(|(i, c)| c.export == *wanted && !found.contains(&i))?;
        found.push(at);
    }
    found.sort_unstable();
    Some(found)
}

/// The state of a check box or radio group that `text` names: `Off`, or the on-state of one of the
/// widgets. A text names a widget by its export value from `/Opt` or by the name of its on-state;
/// `exports_first` says which wins when both exist (a form data file from another program carries
/// export values, `/DV` is a state name). A check box also takes what a spreadsheet makes of a yes
/// (`TRUE`, `1`, `x`).
fn state_named(group: &Group, text: &str, exports_first: bool) -> Option<String> {
    let text = text.trim();
    if text.is_empty() || text == OFF {
        return Some(OFF.to_owned());
    }
    let on_of = |field: &Field| match &field.kind {
        FieldKind::Check { on } | FieldKind::Radio { on, .. } => Some(on.clone()),
        _ => None,
    };
    let by_export = || {
        group
            .iter()
            .find(|(_, f, _)| f.export.as_deref() == Some(text))
            .and_then(|(_, f, _)| on_of(f))
    };
    let by_name = || {
        group
            .iter()
            .filter_map(|(_, f, _)| on_of(f))
            .find(|on| on == text)
    };
    let found = if exports_first {
        by_export().or_else(by_name)
    } else {
        by_name().or_else(by_export)
    };
    if found.is_some() {
        return found;
    }
    let check = group
        .iter()
        .find(|(_, f, _)| matches!(f.kind, FieldKind::Check { .. }))?;
    let lower = text.to_lowercase();
    match lower.as_str() {
        "yes" | "true" | "on" | "1" | "x" | "checked" => on_of(&check.1),
        "no" | "false" | "off" | "0" => Some(OFF.to_owned()),
        _ => None,
    }
}

/// What the field `group` is to hold when the file gives it `values`; `None` when it cannot.
fn wanted_from(group: &Group, values: &[String]) -> Option<Wanted> {
    let first = &group.first()?.1;
    match &first.kind {
        FieldKind::Text { password: true, .. } => None,
        FieldKind::Text { .. } => Some(Wanted::Text(values.join("\n"))),
        FieldKind::Combo { .. } | FieldKind::List { multi: false, .. } => {
            Some(Wanted::Text(values.first().cloned().unwrap_or_default()))
        }
        FieldKind::List {
            choices,
            multi: true,
        } => {
            // A spreadsheet cell holds several values joined by newlines.
            let split: Vec<String> = match values {
                [one] => one.split('\n').map(str::to_owned).collect(),
                many => many.to_vec(),
            };
            let split: Vec<String> = split.into_iter().filter(|v| !v.is_empty()).collect();
            indexes(choices, &split).map(Wanted::Choices)
        }
        FieldKind::Check { .. } | FieldKind::Radio { .. } => {
            let text = values.first().map_or("", String::as_str);
            state_named(group, text, true).map(Wanted::State)
        }
        FieldKind::Button => None,
    }
}

/// The widget `widget` as it is when its field holds `wanted`; `None` when that is not allowed.
fn with_wanted(widget: &Field, wanted: &Wanted, font: &str) -> Option<Field> {
    let new = match (&widget.kind, wanted) {
        (FieldKind::Check { on } | FieldKind::Radio { on, .. }, Wanted::State(state)) => Field {
            checked: state != OFF && state == on,
            ..widget.clone()
        },
        (FieldKind::List { multi: true, .. }, Wanted::Choices(selected)) => Field {
            selected: selected.clone(),
            font: font.to_owned(),
            ..widget.clone()
        },
        (
            FieldKind::Text { .. } | FieldKind::Combo { .. } | FieldKind::List { multi: false, .. },
            Wanted::Text(value),
        ) => Field {
            value: value.clone(),
            font: font.to_owned(),
            ..widget.clone()
        },
        _ => return None,
    };
    field_value_fits(&new).then_some(new)
}

/// The changes that make every widget of `group` hold `wanted`; `None` when it is not allowed.
fn changes_for(group: &Group, wanted: &Wanted, font: &str) -> Option<Vec<Change>> {
    let mut changes = Vec::new();
    for (key, widget, _) in group {
        let new = with_wanted(widget, wanted, font)?;
        let same = new.value == widget.value
            && new.selected == widget.selected
            && new.checked == widget.checked;
        if !same {
            changes.push(Change {
                key: Some(*key),
                after: Some(Annot::Field(new)),
            });
        }
    }
    Some(changes)
}

/// What Reset Form gives a field: its default, or empty.
fn reset_wanted(group: &Group) -> Option<Wanted> {
    let first = &group.first()?.1;
    let default = &first.default;
    match &first.kind {
        FieldKind::Text { .. } | FieldKind::Combo { .. } | FieldKind::List { multi: false, .. } => {
            Some(Wanted::Text(default.first().cloned().unwrap_or_default()))
        }
        FieldKind::List {
            choices,
            multi: true,
        } => Some(Wanted::Choices(
            indexes(choices, default).unwrap_or_default(),
        )),
        FieldKind::Check { .. } | FieldKind::Radio { .. } => {
            let state = default
                .first()
                .and_then(|d| state_named(group, d, false))
                .unwrap_or_else(|| OFF.to_owned());
            Some(Wanted::State(state))
        }
        FieldKind::Button => None,
    }
}

/// The value of `wanted` that is the same field emptied.
fn empty_wanted(first: &Field) -> Wanted {
    match &first.kind {
        FieldKind::Check { .. } | FieldKind::Radio { .. } => Wanted::State(OFF.into()),
        FieldKind::List { multi: true, .. } => Wanted::Choices(Vec::new()),
        _ => Wanted::Text(String::new()),
    }
}

/// The widgets by field (the widgets of one field together, in the order of the keys).
pub fn groups_of(widgets: impl IntoIterator<Item = (AnnotKey, Field, Access)>) -> Vec<Group> {
    let mut groups: BTreeMap<u64, Group> = BTreeMap::new();
    for (key, field, access) in widgets {
        groups
            .entry(field.group)
            .or_default()
            .push((key, field, access));
    }
    groups.into_values().collect()
}

/// What putting the values of a form data file into the fields comes to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FillPlan {
    /// The changes of the widgets, to be applied as one step.
    pub changes: Vec<Change>,
    /// How many fields were given a value.
    pub filled: usize,
    /// The names of what was not used: fields that are read-only or cannot hold the value, and
    /// names of the file that the form does not have.
    pub skipped: Vec<String>,
}

/// The changes that give the fields in `groups` the values of `data` (`font` draws them). The last
/// entry of a name counts. A field is skipped when it is not fully accessible, when its kind cannot
/// take the value, or when the value does not fit (`/MaxLen`, no such choice).
pub fn plan_fill(groups: &[Group], data: &FormData, font: &str) -> FillPlan {
    let by_name: HashMap<&str, &[String]> = data
        .entries
        .iter()
        .filter(|e| !e.name.is_empty())
        .map(|e| (e.name.as_str(), e.values.as_slice()))
        .collect();
    let mut used: HashSet<&str> = HashSet::new();
    let mut plan = FillPlan::default();
    for group in groups {
        let Some((_, first, _)) = group.first() else {
            continue;
        };
        let Some((&name, values)) = by_name.get_key_value(first.name.as_str()) else {
            continue;
        };
        used.insert(name);
        let changed = group
            .iter()
            .all(|(_, _, access)| *access == Access::Full)
            .then(|| wanted_from(group, values))
            .flatten()
            .and_then(|wanted| changes_for(group, &wanted, font));
        match changed {
            Some(more) => {
                plan.filled += 1;
                plan.changes.extend(more);
            }
            None => plan.skipped.push(first.name.clone()),
        }
    }
    // What the file names and the form does not have, in the order of the file.
    let mut unknown = HashSet::new();
    for entry in &data.entries {
        if !entry.name.is_empty()
            && !used.contains(entry.name.as_str())
            && unknown.insert(&entry.name)
        {
            plan.skipped.push(entry.name.clone());
        }
    }
    plan
}

impl DocEdit {
    /// The widgets of the document by field, with the values last asked for.
    fn groups(&self) -> Vec<Group> {
        groups_of(self.all_fields())
    }

    /// Puts the values of a form data file into the fields, as one step of the history. Queued
    /// until the session is ready. The result is told by [`take_form_report`](Self::take_form_report).
    pub fn fill_form(&mut self, fill: FormFill) {
        if self.phase != Phase::Ready {
            self.queued.push(Queued::Fill(fill));
            return;
        }
        // The text being typed into a field is part of the document first.
        self.finish_field();
        if self.pages_pending() {
            self.form_report = Some(FormReport::Busy);
            return;
        }
        let groups = self.groups();
        let mut plan = plan_fill(&groups, &fill.data, &fill.font);
        // Each field in its own font, as when it is typed into (#211).
        own_fonts(&mut plan.changes, &fill.font);
        let changes = with_calculations(&groups, plan.changes, &|field| {
            form_font_name(&field.design, &fill.font)
        });
        if !changes.is_empty() {
            self.change_group(changes);
        }
        self.form_report = Some(FormReport::Imported {
            filled: plan.filled,
            skipped: plan.skipped.len(),
            extra_rows: fill.extra_rows,
        });
    }

    /// Reset Form: every field that can be changed goes back to its default value (`/DV`), or to
    /// empty, off, nothing selected. One step of the history.
    pub fn reset_form(&mut self, font: &str) {
        if self.phase != Phase::Ready {
            self.queued.push(Queued::Reset(font.to_owned()));
            return;
        }
        self.finish_field();
        if self.pages_pending() {
            self.form_report = Some(FormReport::Busy);
            return;
        }
        let mut changes = Vec::new();
        let mut count = 0;
        let groups = self.groups();
        for group in &groups {
            if !group.iter().all(|(_, _, access)| *access == Access::Full) {
                continue;
            }
            let more = reset_wanted(group)
                .and_then(|wanted| changes_for(group, &wanted, font))
                // A default that does not fit (`/MaxLen`) is no reason to leave the field.
                .or_else(|| {
                    let empty = empty_wanted(&group.first()?.1);
                    changes_for(group, &empty, font)
                })
                .unwrap_or_default();
            if !more.is_empty() {
                count += 1;
                changes.extend(more);
            }
        }
        own_fonts(&mut changes, font);
        let changes = with_calculations(&groups, changes, &|field| {
            form_font_name(&field.design, font)
        });
        if !changes.is_empty() {
            self.change_group(changes);
        }
        self.form_report = Some(FormReport::Reset { count });
    }

    /// Clear Field: the field of `key` is empty, off or has nothing selected (also a radio group
    /// that never lets go of its choice by clicking).
    pub(super) fn clear_field(&self, key: AnnotKey, font: &str) -> Vec<Change> {
        let Some(group) = self
            .groups()
            .into_iter()
            .find(|g| g.iter().any(|w| w.0 == key))
        else {
            return Vec::new();
        };
        if !group.iter().all(|(_, _, access)| *access == Access::Full) {
            return Vec::new();
        }
        let wanted = empty_wanted(&group[0].1);
        changes_for(&group, &wanted, font).unwrap_or_default()
    }

    /// What the last import or reset did; taken once.
    pub fn take_form_report(&mut self) -> Option<FormReport> {
        self.form_report.take()
    }
}
