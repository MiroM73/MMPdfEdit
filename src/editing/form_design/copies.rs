//! Copy, cut, paste and duplicate of form fields (#122, step 3). The fields are kept by the
//! program (not on the system clipboard), also for another document. A copy is a new field: it has
//! a name of its own, is empty and is placed beside or at the place of the original. Everything is
//! one step of the history.

use super::*;
use crate::editing::clipboard::kept_on_page;
use crate::pdf::DocId;
use crate::pdf::field_design::ButtonAction;

/// How far (points) a duplicate, or a paste on top of an equal field, lies from the original.
pub const COPY_SHIFT: f32 = 10.0;

/// The fields that were copied: those of one page, as they were.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FieldClip {
    fields: Vec<Field>,
    /// The document they were copied from: there its fonts are.
    from: Option<DocId>,
}

impl FieldClip {
    /// Says which document the fields were copied from.
    pub fn taken_from(mut self, doc: DocId) -> Self {
        self.from = Some(doc);
        self
    }

    pub fn is_from(&self, doc: DocId) -> bool {
        self.from == Some(doc)
    }
}

/// Whether `name` is used by `other`: the same, or the name of a field inside it or of the node
/// above it (the dot separates the levels).
fn clashes(name: &str, other: &str) -> bool {
    other == name
        || other.starts_with(&format!("{name}."))
        || name.starts_with(&format!("{other}."))
}

/// The name of a copy: the last part of `name` with its number raised – `Name` gives `Name2`,
/// `Text1` gives `Text2` – to the first one not used in `used`.
pub fn copy_name(name: &str, used: &[&str]) -> String {
    let last = name.rsplit('.').next().unwrap_or(name);
    let stem = last.trim_end_matches(|c: char| c.is_ascii_digit());
    let digits = &last[stem.len()..];
    let first: u64 = digits.parse::<u64>().map_or(2, |n| n.saturating_add(1));
    (first..)
        .map(|n| format!("{stem}{n}"))
        .find(|candidate| !used.iter().any(|other| clashes(candidate, other)))
        .unwrap_or_default()
}

/// The shift that brings a block of fields as near to being moved by `wanted` as the page allows,
/// going down and right, or up and left where there is no room that way.
fn side(bounds: &TextRect, size: Point) -> (f32, f32) {
    let one = |low: f32, high: f32, room: f32| {
        if high + COPY_SHIFT <= room || low < COPY_SHIFT {
            1.0
        } else {
            -1.0
        }
    };
    (
        one(bounds.x0, bounds.x1, size.0),
        one(bounds.y0, bounds.y1, size.1),
    )
}

fn bounds_of(fields: &[Field]) -> Option<TextRect> {
    fields.iter().fold(None, |all: Option<TextRect>, f| {
        Some(all.map_or(f.rect, |a| TextRect {
            x0: a.x0.min(f.rect.x0),
            y0: a.y0.min(f.rect.y0),
            x1: a.x1.max(f.rect.x1),
            y1: a.y1.max(f.rect.y1),
        }))
    })
}

/// How far the copies are moved: not at all where nothing equal is, else by 10 points until the
/// place is free (kept on the page), or by 10 points once for a duplicate.
pub fn copy_shift(
    copies: &[Field],
    existing: &[&Field],
    size: Point,
    duplicate: bool,
) -> (f32, f32) {
    let Some(block) = bounds_of(copies) else {
        return (0.0, 0.0);
    };
    let (sx, sy) = side(&block, size);
    let near = |a: f32, b: f32| (a - b).abs() < 0.5;
    let taken = |dx: f32, dy: f32| {
        copies.iter().any(|c| {
            existing.iter().any(|f| {
                f.page == c.page
                    && std::mem::discriminant(&f.kind) == std::mem::discriminant(&c.kind)
                    && near(f.rect.x0, c.rect.x0 + dx)
                    && near(f.rect.y0, c.rect.y0 + dy)
                    && near(f.rect.x1, c.rect.x1 + dx)
                    && near(f.rect.y1, c.rect.y1 + dy)
            })
        })
    };
    let mut shift = (0.0, 0.0);
    for step in usize::from(duplicate)..200 {
        let wanted = (sx * COPY_SHIFT * step as f32, sy * COPY_SHIFT * step as f32);
        shift = kept_on_page(
            block,
            wanted,
            PageSize {
                width: size.0,
                height: size.1,
            },
        );
        if duplicate || !taken(shift.0, shift.1) {
            break;
        }
    }
    shift
}

/// What a copy of a field starts with: empty (its default value), not on, without what cannot be
/// written again (the action of a script, a value we cannot show). `same_document`: the copy stays
/// where the fonts of the original are; elsewhere a font of the file becomes Helvetica.
fn emptied(field: &Field, same_document: bool) -> Field {
    let mut copy = field.clone();
    let mut design = (*copy.design).clone();
    design.foreign_value = false;
    design.locked = None;
    // `/AA` is not written for a copy (#78).
    design.scripts = None;
    if design.action == ButtonAction::Kept {
        design.action = ButtonAction::None;
    }
    // The font of another file may be missing from this one.
    if !same_document && matches!(design.font, FormFont::Other(_)) {
        design.font = FormFont::Helvetica;
        design.base_font = None;
    }
    copy.design = Arc::new(design);
    copy.group = 0;
    copy.checked = false;
    copy.export = None;
    copy.selected.clear();
    copy.value.clear();
    let first = copy.default.first().cloned().unwrap_or_default();
    match &copy.kind {
        FieldKind::Text { .. } => copy.value = first,
        FieldKind::Combo { choices, .. } => {
            if choices.iter().any(|c| c.export == first) {
                copy.value = first;
            }
        }
        FieldKind::List { choices, multi } => {
            if *multi {
                copy.selected = choices
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| copy.default.contains(&c.export))
                    .map(|(at, _)| at)
                    .collect();
                if let Some(&at) = copy.selected.first() {
                    copy.value = choices[at].export.clone();
                }
            } else if choices.iter().any(|c| c.export == first) {
                copy.value = first;
            }
        }
        _ => {}
    }
    // A default that does not fit is not the value (a limit that came later).
    if !crate::pdf::edit::field_value_fits(&copy) {
        copy.value.clear();
        copy.selected.clear();
    }
    copy
}

impl DocEdit {
    /// The selected fields on the page of the primary one with their keys, as they are now.
    fn keyed_to_copy(&self) -> Vec<(AnnotKey, Field)> {
        let Some(page) = self.form_primary_page() else {
            return Vec::new();
        };
        self.selected_fields()
            .into_iter()
            .filter(|(_, f)| f.page == page)
            .collect()
    }

    fn fields_to_copy(&mut self) -> Vec<Field> {
        self.finish_form_nudge();
        self.keyed_to_copy().into_iter().map(|(_, f)| f).collect()
    }

    /// Keeps the selected fields (those of the page of the primary one).
    pub fn copy_form_fields(&mut self) -> Option<FieldClip> {
        let fields = self.fields_to_copy();
        (!fields.is_empty()).then_some(FieldClip { fields, from: None })
    }

    /// Cut: keeps the fields that Copy would keep and deletes exactly those, as one step (a
    /// selected field of another page stays).
    pub fn cut_form_fields(&mut self) -> Option<FieldClip> {
        self.finish_form_nudge();
        if self.phase != Phase::Ready {
            return None;
        }
        let keyed = self.keyed_to_copy();
        if keyed.is_empty() {
            return None;
        }
        let changes = keyed
            .iter()
            .map(|(key, _)| Change {
                key: Some(*key),
                after: None,
            })
            .collect();
        self.apply_form_changes(changes);
        Some(FieldClip {
            fields: keyed.into_iter().map(|(_, f)| f).collect(),
            from: None,
        })
    }

    /// The next free on-state of the group `name`: `1`, `2` …
    fn next_state(&self, name: &str) -> String {
        let fields = self.form_fields();
        let used: Vec<&str> = fields
            .iter()
            .filter(|(_, f)| f.name == name)
            .filter_map(|(_, f)| match &f.kind {
                FieldKind::Radio { on, .. } => Some(on.as_str()),
                _ => None,
            })
            .collect();
        (1..)
            .map(|n| n.to_string())
            .find(|n| !used.contains(&n.as_str()))
            .unwrap_or_default()
    }

    /// Adds copies of `fields` to `page`, moved by `shift`, with names of their own, as one step.
    /// `alone`: a single radio button joins its own group (with the next free on-state), else the
    /// copies of one group are a new group with a new name. `same_document`: see [`emptied`].
    /// `true`: asked for.
    fn add_copies(
        &mut self,
        fields: &[Field],
        page: usize,
        shift: (f32, f32),
        alone: bool,
        same_document: bool,
    ) -> bool {
        if self.phase != Phase::Ready || fields.is_empty() {
            return false;
        }
        let known = self.names();
        let mut used: Vec<String> = known.into_iter().map(str::to_owned).collect();
        let radios = fields
            .iter()
            .filter(|f| matches!(f.kind, FieldKind::Radio { .. }))
            .count();
        // The new name of the radio buttons of one source group.
        let mut groups: Vec<(String, String)> = Vec::new();
        let mut tab = self.next_tab(page);
        let mut copies: Vec<Field> = Vec::new();
        for source in fields {
            let mut copy = emptied(source, same_document);
            copy.page = page;
            copy.rect.x0 += shift.0;
            copy.rect.x1 += shift.0;
            copy.rect.y0 += shift.1;
            copy.rect.y1 += shift.1;
            let radio = matches!(copy.kind, FieldKind::Radio { .. });
            if radio && alone && radios == 1 {
                // Its own group: the name stays, the state is the next free one.
                if let FieldKind::Radio { on, .. } = &mut copy.kind {
                    *on = self.next_state(&source.name);
                }
            } else {
                let found = groups.iter().find(|(old, _)| radio && *old == source.name);
                let name = match found {
                    Some((_, name)) => name.clone(),
                    None => {
                        let taken: Vec<&str> = used.iter().map(String::as_str).collect();
                        let name = copy_name(&source.name, &taken);
                        used.push(name.clone());
                        if radio {
                            groups.push((source.name.clone(), name.clone()));
                        }
                        name
                    }
                };
                copy.name = name;
            }
            if copy.draws_text() {
                copy.font = self.form_font(&copy.design);
            }
            copy.tab = tab;
            tab = tab.map(|n| n + 1);
            copies.push(copy);
        }
        for copy in &copies {
            self.form.handed.insert(copy.name.clone());
        }
        self.form.select_new = true;
        self.add(copies.into_iter().map(Annot::Field).collect());
        true
    }

    /// Pastes `clip` on `page` (of `size`). With `at` the middle of the block of fields is there, as
    /// far as the page allows; without, at the place it was copied from, and where an equal field
    /// is, 10 points further. Also in another document (`same_document`: `false`).
    pub fn paste_form_fields(
        &mut self,
        clip: &FieldClip,
        page: usize,
        size: PageSize,
        at: Option<Point>,
        same_document: bool,
    ) -> bool {
        self.finish_form_nudge();
        let shift = if let Some(at) = at {
            let Some(block) = bounds_of(&clip.fields) else {
                return false;
            };
            let wanted = (
                at.0 - (block.x0 + block.x1) / 2.0,
                at.1 - (block.y0 + block.y1) / 2.0,
            );
            kept_on_page(block, wanted, size)
        } else {
            let existing = self.form_all();
            let existing: Vec<&Field> = existing
                .iter()
                .filter(|(_, f)| f.page == page)
                .map(|(_, f)| f)
                .collect();
            // The fields count on the page they come from.
            let mut here: Vec<Field> = clip.fields.clone();
            for f in &mut here {
                f.page = page;
            }
            copy_shift(&here, &existing, (size.width, size.height), false)
        };
        self.add_copies(&clip.fields, page, shift, false, same_document)
    }

    /// Duplicates the selected fields: copies 10 points away, on the same page.
    pub fn duplicate_form_fields(&mut self, size: PageSize) -> bool {
        let fields = self.fields_to_copy();
        let Some(page) = fields.first().map(|f| f.page) else {
            return false;
        };
        let shift = copy_shift(&fields, &[], (size.width, size.height), true);
        self.add_copies(&fields, page, shift, true, true)
    }
}
