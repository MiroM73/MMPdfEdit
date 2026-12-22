//! The properties of a form field as the properties window shows them (#122), and what they turn
//! into: the changes that redesign every widget of the field, as one step of the history. Pure: the
//! window only edits a [`Props`] and asks [`props_changes`]; every rule that refuses a value is here
//! and has a test, so the window can say why before anything is sent.
//!
//! The engine checks again (names, groups, permissions), so a rule here is a courtesy that keeps the
//! reason in the window; it is never the only guard.

use std::sync::Arc;

use crate::pdf::annot::{Annot, Choice, Field, FieldKind};
use crate::pdf::edit::{AnnotKey, Change};
use crate::pdf::field_design::{ButtonAction, FieldDesign, FormFont};
use crate::pdf::links::{UriKind, uri_kind};

/// The longest name of a field (the same limit as the engine's).
const MAX_NAME: usize = 200;
/// The size shown when a font size is switched from *auto* to a number.
pub const DEFAULT_SIZE: f32 = 12.0;

/// The font a field's value is drawn with: `Times New Roman` and `Courier New` for those families
/// (the program that sends the change falls back to the typewriter font when they are not
/// installed), the typewriter font for the rest. The one place that decides it, for a new field and
/// for filling it later.
pub fn form_font_name(font: &FormFont, typewriter: &str) -> String {
    match font {
        FormFont::Times => "Times New Roman".to_owned(),
        FormFont::Courier => "Courier New".to_owned(),
        FormFont::Helvetica | FormFont::Other(_) => typewriter.to_owned(),
    }
}

/// The mark of a check box or radio button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkStyle {
    Tick,
    Dot,
    Cross,
    Square,
    Diamond,
}

impl MarkStyle {
    pub const ALL: [MarkStyle; 5] = [
        Self::Tick,
        Self::Dot,
        Self::Cross,
        Self::Square,
        Self::Diamond,
    ];

    /// The letter of ZapfDingbats other programs name the style by.
    pub fn letter(self) -> &'static str {
        match self {
            Self::Tick => "4",
            Self::Dot => "l",
            Self::Cross => "8",
            Self::Square => "n",
            Self::Diamond => "u",
        }
    }

    /// The key of the translation of its name.
    pub fn label(self) -> &'static str {
        match self {
            Self::Tick => "field.mark_tick",
            Self::Dot => "field.mark_dot",
            Self::Cross => "field.mark_cross",
            Self::Square => "field.mark_square",
            Self::Diamond => "field.mark_diamond",
        }
    }

    /// The style a caption stands for; an empty or unknown one is the usual mark of the kind.
    pub fn of(caption: &str, radio: bool) -> Self {
        Self::ALL
            .into_iter()
            .find(|s| s.letter() == caption)
            .unwrap_or(if radio { Self::Dot } else { Self::Tick })
    }
}

/// One row of the table of choices.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChoiceRow {
    pub label: String,
    /// What the value of the field is; the label when empty.
    pub export: String,
    /// Selected by default (only for a list box that allows several).
    pub default: bool,
}

impl ChoiceRow {
    pub fn export_or_label(&self) -> &str {
        if self.export.is_empty() {
            &self.label
        } else {
            &self.export
        }
    }
}

/// What a push button does, as the window edits it.
#[derive(Clone, Debug, PartialEq)]
pub enum ActionProps {
    None,
    Web(String),
    Reset,
    /// Another action of the file: it is kept as it is.
    Kept,
}

/// What belongs to the kind of the field.
#[derive(Clone, Debug, PartialEq)]
pub enum KindProps {
    Text {
        multiline: bool,
        password: bool,
        comb: bool,
        /// As typed: empty = no limit.
        max_len: String,
        default: String,
    },
    Check {
        on: String,
        mark: MarkStyle,
    },
    Radio {
        on: String,
        clear: bool,
        mark: MarkStyle,
    },
    Combo {
        choices: Vec<ChoiceRow>,
        editable: bool,
        default: String,
    },
    List {
        choices: Vec<ChoiceRow>,
        multi: bool,
        /// A list that allows one choice only; with several the rows say.
        default: String,
    },
    Button {
        caption: String,
        action: ActionProps,
    },
}

/// Every property of a field the window can change.
#[derive(Clone, Debug, PartialEq)]
pub struct Props {
    /// The part of the full name above the last dot: it belongs to other nodes and is not edited.
    pub prefix: String,
    pub name: String,
    pub tooltip: String,
    pub read_only: bool,
    pub required: bool,
    pub font: FormFont,
    pub auto_size: bool,
    pub size: f32,
    pub color: [u8; 3],
    pub background: Option<[u8; 3]>,
    pub border: Option<[u8; 3]>,
    pub border_width: f32,
    pub align: u8,
    pub kind: KindProps,
}

fn rows(choices: &[Choice], default: &[String]) -> Vec<ChoiceRow> {
    choices
        .iter()
        .map(|c| ChoiceRow {
            label: c.label.clone(),
            export: if c.export == c.label {
                String::new()
            } else {
                c.export.clone()
            },
            default: default.contains(&c.export),
        })
        .collect()
}

impl Props {
    /// What the window shows for a widget.
    pub fn of(field: &Field) -> Self {
        let (prefix, name) = match field.name.rfind('.') {
            Some(dot) => (
                field.name[..=dot].to_owned(),
                field.name[dot + 1..].to_owned(),
            ),
            None => (String::new(), field.name.clone()),
        };
        let design = &field.design;
        let first = field.default.first().cloned().unwrap_or_default();
        let kind = match &field.kind {
            FieldKind::Text {
                multiline,
                password,
                comb,
                max_len,
            } => KindProps::Text {
                multiline: *multiline,
                password: *password,
                comb: *comb,
                max_len: max_len.map(|n| n.to_string()).unwrap_or_default(),
                default: first,
            },
            FieldKind::Check { on } => KindProps::Check {
                on: on.clone(),
                mark: MarkStyle::of(&design.caption, false),
            },
            FieldKind::Radio { on, clear } => KindProps::Radio {
                on: on.clone(),
                clear: *clear,
                mark: MarkStyle::of(&design.caption, true),
            },
            FieldKind::Combo { choices, editable } => KindProps::Combo {
                choices: rows(choices, &field.default),
                editable: *editable,
                default: first,
            },
            FieldKind::List { choices, multi } => KindProps::List {
                choices: rows(choices, &field.default),
                multi: *multi,
                default: first,
            },
            FieldKind::Button => KindProps::Button {
                caption: design.caption.clone(),
                action: match &design.action {
                    ButtonAction::None => ActionProps::None,
                    ButtonAction::Uri(uri) => ActionProps::Web(uri.clone()),
                    ButtonAction::Reset => ActionProps::Reset,
                    ButtonAction::Kept => ActionProps::Kept,
                },
            },
        };
        Self {
            prefix,
            name,
            tooltip: design.tooltip.clone(),
            read_only: design.read_only,
            required: field.required,
            font: design.font.clone(),
            auto_size: design.size == 0.0,
            size: if design.size == 0.0 {
                DEFAULT_SIZE
            } else {
                design.size
            },
            color: design.color,
            background: design.background,
            border: design.border,
            border_width: design.border_width,
            align: design.align,
            kind,
        }
    }

    /// The whole name the field gets.
    pub fn full_name(&self) -> String {
        format!("{}{}", self.prefix, self.name.trim())
    }
}

/// Why the properties cannot be applied: said in the window; the texts are `field.err.*`.
#[derive(Clone, Debug, PartialEq)]
pub enum PropsError {
    EmptyName,
    DotInName,
    BadName,
    NameTaken(String),
    EmptyOnState,
    OnStateTaken(String),
    BadLimit,
    CombNeedsLimit,
    /// The value (or the default) is longer than the new limit.
    TooLong(usize),
    ChoiceNoLabel,
    ChoiceTwice(String),
    BadAddress,
    BadNumber,
    /// The default is not one of the choices.
    BadDefault,
}

fn valid_name(name: &str, taken: &[&Field], group: u64, prefix: &str) -> Result<(), PropsError> {
    let part = name.trim();
    if part.is_empty() {
        return Err(PropsError::EmptyName);
    }
    if part.contains('.') {
        return Err(PropsError::DotInName);
    }
    if part.chars().any(char::is_control) || part.chars().count() > MAX_NAME {
        return Err(PropsError::BadName);
    }
    let full = format!("{prefix}{part}");
    let inside = format!("{full}.");
    let clash = taken
        .iter()
        .find(|f| f.group != group && (f.name == full || f.name.starts_with(&inside)));
    match clash {
        Some(_) => Err(PropsError::NameTaken(full)),
        None => Ok(()),
    }
}

fn valid_choices(choices: &[ChoiceRow]) -> Result<(), PropsError> {
    let mut seen: Vec<&str> = Vec::new();
    for row in choices {
        if row.label.trim().is_empty() {
            return Err(PropsError::ChoiceNoLabel);
        }
        let export = row.export_or_label();
        if seen.contains(&export) {
            return Err(PropsError::ChoiceTwice(export.to_owned()));
        }
        seen.push(export);
    }
    Ok(())
}

fn to_choices(rows: &[ChoiceRow]) -> Vec<Choice> {
    rows.iter()
        .map(|r| Choice {
            export: r.export_or_label().to_owned(),
            label: r.label.trim().to_owned(),
        })
        .collect()
}

/// The limit as typed; `None` = no limit.
fn limit(text: &str) -> Result<Option<usize>, PropsError> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    match text.parse::<usize>() {
        Ok(n) if (1..=1_000_000).contains(&n) => Ok(Some(n)),
        _ => Err(PropsError::BadLimit),
    }
}

/// The address of a button as it is written: `www.` gets its scheme.
fn address(text: &str) -> Result<String, PropsError> {
    let uri = text.trim();
    if uri.is_empty() || !uri.is_ascii() || uri_kind(uri) == UriKind::Refused {
        return Err(PropsError::BadAddress);
    }
    Ok(if uri.to_ascii_lowercase().starts_with("www.") {
        format!("http://{uri}")
    } else {
        uri.to_owned()
    })
}

/// Everything that has to hold before the properties of one field are applied.
fn check(
    props: &Props,
    own: AnnotKey,
    group: u64,
    widgets: &[&(AnnotKey, Field)],
    all: &[(AnnotKey, Field)],
) -> Result<(), PropsError> {
    let others: Vec<&Field> = all.iter().map(|(_, f)| f).collect();
    valid_name(&props.name, &others, group, &props.prefix)?;
    let numbers = [
        if props.auto_size { 0.0 } else { props.size },
        props.border_width,
    ];
    if numbers.iter().any(|n| !(0.0..=1000.0).contains(n)) || !props.size.is_finite() {
        return Err(PropsError::BadNumber);
    }
    let longest = |text: &str| text.chars().count();
    // A default that was there and is no longer a choice is dropped quietly; a new one is refused.
    let was: String = widgets
        .iter()
        .find(|(key, _)| *key == own)
        .and_then(|(_, f)| f.default.first().cloned())
        .unwrap_or_default();
    match &props.kind {
        KindProps::Text {
            comb,
            max_len,
            default,
            ..
        } => {
            let max = limit(max_len)?;
            if *comb && max.is_none() {
                return Err(PropsError::CombNeedsLimit);
            }
            if let Some(max) = max {
                let value = widgets
                    .iter()
                    .map(|(_, f)| longest(&f.value))
                    .max()
                    .unwrap_or(0);
                if value > max || longest(default) > max {
                    return Err(PropsError::TooLong(max));
                }
            }
        }
        KindProps::Check { on, .. } => {
            if on.trim().is_empty() || on.trim() == "Off" || on.chars().any(char::is_control) {
                return Err(PropsError::EmptyOnState);
            }
        }
        KindProps::Radio { on, .. } => {
            let on = on.trim();
            if on.is_empty() || on == "Off" || on.chars().any(char::is_control) {
                return Err(PropsError::EmptyOnState);
            }
            let twice = widgets.iter().any(|(key, f)| {
                matches!(&f.kind, FieldKind::Radio { on: other, .. } if other == on) && *key != own
            });
            if twice {
                return Err(PropsError::OnStateTaken(on.to_owned()));
            }
        }
        KindProps::Combo {
            choices,
            editable,
            default,
        } => {
            valid_choices(choices)?;
            if !editable
                && !default.is_empty()
                && *default != was
                && !choices.iter().any(|c| c.export_or_label() == default)
            {
                return Err(PropsError::BadDefault);
            }
        }
        KindProps::List {
            choices,
            multi,
            default,
        } => {
            valid_choices(choices)?;
            if !multi
                && !default.is_empty()
                && *default != was
                && !choices.iter().any(|c| c.export_or_label() == default)
            {
                return Err(PropsError::BadDefault);
            }
        }
        KindProps::Button { action, .. } => {
            if let ActionProps::Web(uri) = action {
                address(uri)?;
            }
        }
    }
    Ok(())
}

/// The design the properties ask for, on top of what the widget has (what the window does not
/// show, such as the picture of a button, stays).
fn designed(props: &Props, old: &FieldDesign) -> FieldDesign {
    let mut design = old.clone();
    design.tooltip.clone_from(&props.tooltip);
    design.read_only = props.read_only;
    design.align = props.align;
    design.font = props.font.clone();
    design.size = if props.auto_size { 0.0 } else { props.size };
    design.color = props.color;
    design.background = props.background;
    design.border = props.border;
    design.border_width = props.border_width;
    design
}

/// The widget `old` with the properties `props` (only the look when `look_only`). `own`: this is the
/// widget the window was opened for, which alone takes its own export value.
fn applied(props: &Props, old: &Field, own: bool) -> Result<Field, PropsError> {
    let mut field = old.clone();
    let mut design = designed(props, &old.design);
    field.required = props.required;
    field.name = props.full_name();
    let count = |text: &str| text.chars().count();
    match (&props.kind, &old.kind) {
        (
            KindProps::Text {
                multiline,
                password,
                comb,
                max_len,
                default,
            },
            FieldKind::Text { .. },
        ) => {
            let max_len = limit(max_len)?;
            field.kind = FieldKind::Text {
                multiline: *multiline,
                password: *password,
                comb: *comb,
                max_len,
            };
            let was = old.default.first().cloned().unwrap_or_default();
            field.default = if default.is_empty() {
                Vec::new()
            } else {
                vec![default.clone()]
            };
            // A new default fills the field when it is empty.
            if *default != was && field.value.is_empty() {
                field.value.clone_from(default);
            }
            if max_len.is_some_and(|n| count(&field.value) > n) {
                return Err(PropsError::TooLong(max_len.unwrap_or(0)));
            }
        }
        (KindProps::Check { on, mark }, FieldKind::Check { on: was }) => {
            let on = if own {
                on.trim().to_owned()
            } else {
                was.clone()
            };
            field.kind = FieldKind::Check { on };
            if MarkStyle::of(&old.design.caption, false) != *mark {
                design.caption = mark.letter().to_owned();
            }
        }
        (KindProps::Radio { on, clear, mark }, FieldKind::Radio { on: was, .. }) => {
            let on = if own {
                on.trim().to_owned()
            } else {
                was.clone()
            };
            field.kind = FieldKind::Radio { on, clear: *clear };
            if MarkStyle::of(&old.design.caption, true) != *mark {
                design.caption = mark.letter().to_owned();
            }
        }
        (
            KindProps::Combo {
                choices,
                editable,
                default,
            },
            FieldKind::Combo { .. },
        ) => {
            let exports: Vec<String> = choices
                .iter()
                .map(|c| c.export_or_label().to_owned())
                .collect();
            field.kind = FieldKind::Combo {
                choices: to_choices(choices),
                editable: *editable,
            };
            let was = old.default.first().cloned().unwrap_or_default();
            field.default = if default.is_empty() {
                Vec::new()
            } else {
                vec![default.clone()]
            };
            if *default != was && field.value.is_empty() {
                field.value.clone_from(default);
            }
            // A value that is no longer a choice is gone (an editable box takes any text).
            if !editable && !exports.contains(&field.value) {
                field.value.clear();
            }
            if !editable && field.default.iter().any(|d| !exports.contains(d)) {
                field.default.clear();
            }
        }
        (
            KindProps::List {
                choices,
                multi,
                default,
            },
            FieldKind::List {
                choices: before,
                multi: was_multi,
            },
        ) => {
            let exports: Vec<String> = choices
                .iter()
                .map(|c| c.export_or_label().to_owned())
                .collect();
            // The selection goes by export value: rows may have been moved or removed.
            let chosen: Vec<String> = if *was_multi {
                old.selected
                    .iter()
                    .filter_map(|&i| before.get(i).map(|c| c.export.clone()))
                    .collect()
            } else {
                Some(old.value.clone())
                    .filter(|v| !v.is_empty())
                    .into_iter()
                    .collect()
            };
            field.kind = FieldKind::List {
                choices: to_choices(choices),
                multi: *multi,
            };
            if *multi {
                field.default = choices
                    .iter()
                    .filter(|c| c.default)
                    .map(|c| c.export_or_label().to_owned())
                    .collect();
                let mut selected: Vec<usize> = exports
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| chosen.contains(e))
                    .map(|(i, _)| i)
                    .collect();
                if old.default != field.default && selected.is_empty() {
                    selected = exports
                        .iter()
                        .enumerate()
                        .filter(|(_, e)| field.default.contains(e))
                        .map(|(i, _)| i)
                        .collect();
                }
                field.selected = selected;
            } else {
                field.selected = Vec::new();
                let was = old.default.first().cloned().unwrap_or_default();
                field.default = if default.is_empty() {
                    Vec::new()
                } else {
                    vec![default.clone()]
                };
                if *default != was && field.value.is_empty() {
                    field.value.clone_from(default);
                }
                if !exports.contains(&field.value) {
                    // From a list that allowed several: the first one that was selected stays.
                    field.value = chosen
                        .iter()
                        .find(|c| exports.contains(c))
                        .cloned()
                        .unwrap_or_default();
                }
            }
        }
        (KindProps::Button { caption, action }, FieldKind::Button) => {
            design.caption.clone_from(caption);
            design.action = match action {
                ActionProps::None => ButtonAction::None,
                ActionProps::Web(uri) => ButtonAction::Uri(address(uri)?),
                ActionProps::Reset => ButtonAction::Reset,
                ActionProps::Kept => old.design.action.clone(),
            };
        }
        // The window was opened for another kind (the selection changed): nothing to apply.
        _ => return Ok(old.clone()),
    }
    field.design = Arc::new(design);
    Ok(field)
}

/// Which look properties differ between two states of the window.
fn look_differs(before: &Props, now: &Props) -> [bool; 9] {
    [
        before.font != now.font,
        before.auto_size != now.auto_size || before.size != now.size,
        before.color != now.color,
        before.background != now.background,
        before.border != now.border,
        before.border_width != now.border_width,
        before.align != now.align,
        before.required != now.required,
        before.read_only != now.read_only,
    ]
}

/// The properties several fields share, applied to every widget of each: only what the window
/// changed since it was opened.
fn shared(before: &Props, now: &Props, old: &Field) -> Field {
    let [
        font,
        size,
        color,
        background,
        border,
        width,
        align,
        required,
        read_only,
    ] = look_differs(before, now);
    let mut field = old.clone();
    let mut design = (*old.design).clone();
    if font {
        design.font = now.font.clone();
    }
    if size {
        design.size = if now.auto_size { 0.0 } else { now.size };
    }
    if color {
        design.color = now.color;
    }
    if background {
        design.background = now.background;
    }
    if border {
        design.border = now.border;
    }
    if width {
        design.border_width = now.border_width;
    }
    if align {
        design.align = now.align;
    }
    if read_only {
        design.read_only = now.read_only;
    }
    if required {
        field.required = now.required;
    }
    field.design = Arc::new(design);
    field
}

/// The changes that apply `now` to the selected widgets `targets`, as one step. `all` is every
/// field of the document (the widgets of a field are found by their group, the names that are taken
/// by the others). `before` is what the window showed first. With one widget selected every property
/// is applied to its whole field; with several only the look and the flags both fields can have, and
/// only what was changed. `typewriter` is the font of Preferences. Nothing to do gives no changes.
pub fn props_changes(
    before: &Props,
    now: &Props,
    targets: &[(AnnotKey, Field)],
    all: &[(AnnotKey, Field)],
    typewriter: &str,
) -> Result<Vec<Change>, PropsError> {
    let mut changes: Vec<Change> = Vec::new();
    let mut groups: Vec<u64> = targets.iter().map(|(_, f)| f.group).collect();
    groups.sort_unstable();
    groups.dedup();
    let single = targets.len() == 1;
    if single {
        let (own, field) = &targets[0];
        let widgets: Vec<&(AnnotKey, Field)> =
            all.iter().filter(|(_, f)| f.group == field.group).collect();
        check(now, *own, field.group, &widgets, all)?;
        for (key, widget) in widgets.iter().map(|w| (&w.0, &w.1)) {
            let new = applied(now, widget, key == own)?;
            changes.extend(change(*key, widget, new, typewriter));
        }
        return Ok(changes);
    }
    for group in groups {
        for (key, widget) in all.iter().filter(|(_, f)| f.group == group) {
            let new = shared(before, now, widget);
            changes.extend(change(*key, widget, new, typewriter));
        }
    }
    Ok(changes)
}

/// The change from `old` to `new`, if they differ. The picture of a field that is redrawn needs a
/// font that is installed, also for empty text: it is named whenever the design changed.
fn change(key: AnnotKey, old: &Field, mut new: Field, typewriter: &str) -> Option<Change> {
    if new == *old {
        return None;
    }
    if new.draws_text() {
        new.font = form_font_name(&new.design.font, typewriter);
    }
    Some(Change {
        key: Some(key),
        after: Some(Annot::Field(new)),
    })
}

#[cfg(test)]
#[path = "field_props_tests.rs"]
mod tests;
