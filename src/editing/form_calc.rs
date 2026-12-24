//! The calculated fields of a form (#78): what `AFSimple_Calculate` gives after values changed, in
//! the order of `/AcroForm /CO`. Pure: the widgets and the changes in, more changes out. The new
//! values join the changes that caused them, so one Undo takes back both.
//!
//! A field is left as it is when the program cannot be sure of its value, and then so is every
//! field that depends on it.

use std::collections::{HashMap, HashSet};

use super::form_fill::Group;
use crate::pdf::annot::{Access, Annot, Field, FieldKind};
use crate::pdf::edit::{Change, field_value_fits};
use crate::pdf::form_format::{number_of, rounded};
use crate::pdf::form_script::{CalcOp, Calculation};

/// The calculation of a field: of all its widgets the same one. `Err` when the program does not
/// run it, `Ok(None)` when the field has none.
fn calculation(group: &Group) -> Result<Option<(&Calculation, u32)>, ()> {
    let mut found: Option<(&Calculation, Option<u32>)> = None;
    for (_, field, _) in group {
        let Some(scripts) = &field.design.scripts else {
            continue;
        };
        if scripts.calculate.is_unknown() || scripts.unread_sources {
            return Err(());
        }
        let Some(calculation) = scripts.calculate.known() else {
            continue;
        };
        if found.is_some_and(|(other, _)| other != calculation) {
            return Err(());
        }
        found = Some((calculation, scripts.order));
    }
    let Some((calculation, order)) = found else {
        return Ok(None);
    };
    let writable = group.iter().all(|(_, field, access)| {
        let scripts_known = field
            .design
            .scripts
            .as_ref()
            .is_none_or(|s| !s.any_unknown());
        // `View` without the read-only flag is a lack of permission, a turned page or damage.
        matches!(field.kind, FieldKind::Text { .. })
            && scripts_known
            && !field.design.foreign_value
            && field.design.locked.is_none()
            && (*access == Access::Full || (*access == Access::View && field.design.read_only))
    });
    match order {
        Some(order) if writable => Ok(Some((calculation, order))),
        _ => Err(()),
    }
}

/// The fields a name means: the field, or all below a node of this name. Positions in `names`.
fn sources_of(calculation: &Calculation, names: &[&str]) -> Option<Vec<usize>> {
    let mut found = Vec::new();
    for wanted in &calculation.fields {
        let before = found.len();
        for (at, name) in names.iter().enumerate() {
            let below = name
                .strip_prefix(wanted.as_str())
                .is_some_and(|rest| rest.starts_with('.'));
            if name == wanted || below {
                found.push(at);
            }
        }
        if found.len() == before {
            return None;
        }
    }
    Some(found)
}

/// The number a field stands for, as Acrobat takes it: empty, off or no number is 0.
fn value_of(group: &Group) -> f64 {
    let Some((_, first, _)) = group.first() else {
        return 0.0;
    };
    let text = match &first.kind {
        FieldKind::Check { .. } | FieldKind::Radio { .. } => group
            .iter()
            .find(|(_, f, _)| f.checked)
            .and_then(|(_, f, _)| match (&f.export, &f.kind) {
                (Some(export), _) => Some(export.as_str()),
                (None, FieldKind::Check { on } | FieldKind::Radio { on, .. }) => Some(on.as_str()),
                _ => None,
            }),
        FieldKind::List {
            choices,
            multi: true,
        } => first
            .selected
            .first()
            .and_then(|&at| choices.get(at))
            .map(|c| c.export.as_str()),
        FieldKind::Button => None,
        _ => Some(first.value.as_str()),
    };
    text.and_then(number_of).unwrap_or(0.0)
}

/// The text of a result: 6 decimals at most, as short as it can be, `.` as the mark.
fn result_text(value: f64) -> Option<String> {
    if !value.is_finite() {
        return None;
    }
    let (whole, fraction) = rounded(value, 6);
    let fraction = fraction.trim_end_matches('0');
    let mut text = if fraction.is_empty() {
        whole
    } else {
        format!("{whole}.{fraction}")
    };
    if value < 0.0 && text != "0" {
        text.insert(0, '-');
    }
    Some(text)
}

fn compute(op: CalcOp, values: &[f64]) -> Option<String> {
    let sum = || values.iter().sum::<f64>();
    let value = match op {
        CalcOp::Sum => sum(),
        CalcOp::Product => values.iter().product(),
        CalcOp::Average => sum() / values.len() as f64,
        CalcOp::Minimum => values.iter().copied().reduce(f64::min)?,
        CalcOp::Maximum => values.iter().copied().reduce(f64::max)?,
    };
    result_text(value)
}

/// `changes` with the new values of the calculated fields that depend on what they change, to be
/// applied as one step. `groups` are the fields before the changes, `font_of` names the font a
/// calculated value is drawn with. Each field is calculated once, in the order of `/CO`.
pub fn with_calculations(
    groups: &[Group],
    mut changes: Vec<Change>,
    font_of: &dyn Fn(&Field) -> String,
) -> Vec<Change> {
    let calculated = |g: &Group| !matches!(calculation(g), Ok(None));
    if changes.is_empty() || !groups.iter().any(calculated) {
        return changes;
    }
    // The fields as the changes leave them.
    let mut now: Vec<Group> = groups.to_vec();
    let place: HashMap<_, _> = now
        .iter()
        .enumerate()
        .flat_map(|(g, group)| group.iter().enumerate().map(move |(w, x)| (x.0, (g, w))))
        .collect();
    let mut changed: HashSet<usize> = HashSet::new();
    for change in &changes {
        let (Some(key), Some(Annot::Field(after))) = (change.key, &change.after) else {
            continue;
        };
        if let Some(&(g, w)) = place.get(&key) {
            let before = &mut now[g][w].1;
            if (&before.value, &before.selected, before.checked)
                != (&after.value, &after.selected, after.checked)
            {
                changed.insert(g);
            }
            before.clone_from(after);
        }
    }

    let names: Vec<&str> = groups
        .iter()
        .map(|g| g.first().map_or("", |w| w.1.name.as_str()))
        .collect();
    // The targets with their sources; the fields whose value may be stale.
    let mut blocked: HashSet<usize> = HashSet::new();
    let mut targets: Vec<(u32, usize, &Calculation, Vec<usize>)> = Vec::new();
    for (at, group) in groups.iter().enumerate() {
        // A value the program cannot read is no 0.
        if group.iter().any(|w| w.1.design.foreign_value) {
            blocked.insert(at);
        }
        match calculation(group) {
            Ok(None) => {}
            Err(()) => {
                blocked.insert(at);
            }
            Ok(Some((calculation, order))) => match sources_of(calculation, &names) {
                Some(mut sources) => {
                    // A field never reads itself.
                    sources.retain(|&s| s != at);
                    targets.push((order, at, calculation, sources));
                }
                None => {
                    blocked.insert(at);
                }
            },
        }
    }
    targets.sort_by_key(|t| (t.0, t.1));
    // What depends on a field that stays, stays.
    let mut readers: HashMap<usize, Vec<usize>> = HashMap::new();
    for (_, at, _, sources) in &targets {
        for &source in sources {
            readers.entry(source).or_default().push(*at);
        }
    }
    let mut spread: Vec<usize> = blocked.iter().copied().collect();
    while let Some(at) = spread.pop() {
        for &reader in readers.get(&at).map(Vec::as_slice).unwrap_or_default() {
            if blocked.insert(reader) {
                spread.push(reader);
            }
        }
    }

    for (_, at, calculation, sources) in targets {
        if blocked.contains(&at) || sources.iter().any(|s| blocked.contains(s)) {
            blocked.insert(at);
            continue;
        }
        let values: Vec<f64> = sources.iter().map(|&s| value_of(&now[s])).collect();
        let fits = |text: &String| {
            now[at].iter().all(|(_, widget, _)| {
                field_value_fits(&Field {
                    value: text.clone(),
                    ..widget.clone()
                })
            })
        };
        // Also worked out when nothing it reads changed: one that cannot hold its result is
        // stale, and so is what reads it.
        let Some(text) = compute(calculation.op, &values).filter(fits) else {
            blocked.insert(at);
            continue;
        };
        if !sources.iter().any(|s| changed.contains(s)) {
            continue;
        }
        for (key, widget, _) in &mut now[at] {
            if widget.value == text {
                continue;
            }
            widget.value.clone_from(&text);
            widget.font = font_of(widget);
            changed.insert(at);
            let after = Some(Annot::Field(widget.clone()));
            // A widget that the changes already name (an imported total) gets one change.
            match changes.iter_mut().find(|c| c.key == Some(*key)) {
                Some(change) => change.after = after,
                None => changes.push(Change {
                    key: Some(*key),
                    after,
                }),
            }
        }
    }
    changes
}

#[cfg(test)]
#[path = "form_calc_tests.rs"]
mod tests;
