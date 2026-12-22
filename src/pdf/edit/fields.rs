//! Writing the form fields of an update (#15): `/V` on the field node, `/AS` or a new `/AP` on the
//! widget. See `form.rs` for how a field is read and `form_ap.rs` for what a value looks like.

use std::collections::{BTreeMap, HashMap};

use lopdf::{Dictionary, Document, Object, ObjectId, dictionary};

use super::write::utf16;
use super::{EditError, EditSession, Entry};
use crate::pdf::annot::{Annot, Field, FieldKind};
use crate::pdf::appearance::EmbeddedFont;
use crate::pdf::edit_parse as parse;
use crate::pdf::field_design;
use crate::pdf::form::{self, OFF};
use crate::pdf::form_ap;

impl EditSession {
    /// The on-state name that is checked among the widgets of the field `group`, else Off.
    pub(super) fn group_state(&self, group: u64) -> Object {
        let on = self
            .entries
            .values()
            // (A new button on a page that is deleted now is not in the file.)
            .filter(|e| e.slot.is_some() || self.view_of(e.page).is_some())
            .filter_map(|e| match e.current.as_ref()? {
                Annot::Field(f) if f.group == group && f.checked => match &f.kind {
                    FieldKind::Check { on } | FieldKind::Radio { on, .. } => Some(on.clone()),
                    _ => None,
                },
                _ => None,
            })
            .next();
        Object::Name(on.unwrap_or_else(|| OFF.into()).into_bytes())
    }

    /// The dictionary of a widget with its new state and design (#122). The field node's `/V` and
    /// the keys of the field go into `nodes` (or into the returned dictionary when the widget is
    /// the node itself).
    pub(super) fn field_dictionary(
        &self,
        update: &mut Document,
        entry: &Entry,
        field: &Field,
        fonts: &HashMap<String, EmbeddedFont>,
        nodes: &mut BTreeMap<ObjectId, Dictionary>,
        place: Place,
    ) -> Result<Dictionary, EditError> {
        let prev = self.inc.get_prev_documents();
        let was = match &entry.original {
            Some(Annot::Field(was)) => Some(was),
            _ => None,
        };
        let page = self.pages[entry.page].framed(entry.turn, entry.crop);
        let mut dict = match &entry.slot {
            Some(slot) => slot.dict.clone(),
            None => {
                let mut dict = dictionary! {
                    "Type" => "Annot", "Subtype" => "Widget", "P" => page.id,
                    // Printed.
                    "F" => 4,
                    "NM" => Object::string_literal(entry.name.as_str()),
                };
                if let Some(group) = place.group {
                    dict.set("Parent", group);
                }
                // Upright on a page that is turned.
                let turn = page.geometry.rotate.degrees();
                if turn != 0 {
                    dict.set("MK", dictionary! { "R" => turn });
                }
                dict
            }
        };
        // Only filled: nothing but the value and the picture is written.
        // (Another place in the tab order is written in `/Annots`, not in the widget.)
        let designed = was.is_none_or(|w| !field.same_but_tab(w));
        if designed {
            field_design::write_widget(prev, &mut dict, field, was);
        }
        let rect = match was {
            Some(w) if w.rect == field.rect => dict
                .get(b"Rect")
                .ok()
                .and_then(|o| parse::rectangle(prev, o))
                .ok_or(EditError::NoSuchTarget)?,
            _ => {
                let rect = page.geometry.rect_to_user(field.rect);
                dict.set("Rect", field_design::rect_object(rect));
                rect
            }
        };
        // A widget turned against its page (`/MK /R`) is drawn upright in a box with the sides
        // swapped (90 / 270) and turned by the `/Matrix` of the appearance (#77).
        let turn = form::widget_turn(prev, &dict);
        let rect_size = (rect.width(), rect.height());
        let size = if turn % 180 == 90 {
            (rect_size.1, rect_size.0)
        } else {
            rect_size
        };
        let redrawn = was.is_none_or(|w| !field.same_picture(w));
        let on_name = |f: &Field| match &f.kind {
            FieldKind::Check { on } | FieldKind::Radio { on, .. } => Some(on.clone()),
            _ => None,
        };
        let new_state = was.is_some_and(|w| on_name(w) != on_name(field));
        // The value is written only when it is another one: what the file has may be more than the
        // program shows (a stream, rich text, a hidden button that is on).
        let valued = match was {
            None => {
                !matches!(field.kind, FieldKind::Radio { .. })
                    || field.checked
                    || super::design::is_new_group(field.group)
            }
            Some(w) => {
                w.value != field.value
                    || w.selected != field.selected
                    || w.checked != field.checked
                    || (field.checked && new_state)
                    || (matches!(field.kind, FieldKind::List { multi: true, .. })
                        && w.kind != field.kind)
            }
        };
        if let Some(on) = on_name(field)
            && (valued || redrawn)
        {
            let state = if field.checked { on.as_str() } else { OFF };
            dict.set("AS", Object::Name(state.as_bytes().to_vec()));
        }
        if redrawn {
            match &field.kind {
                FieldKind::Check { on } | FieldKind::Radio { on, .. } => {
                    let look = form::look(prev, &dict, form::acro_form(prev));
                    let sign = parse::get(prev, &dict, b"MK")
                        .and_then(|o| o.as_dict().ok())
                        .and_then(|mk| parse::text(prev, mk, b"CA"))
                        .unwrap_or_default();
                    let round = matches!(field.kind, FieldKind::Radio { .. });
                    let mut normal = dictionary! {};
                    for (name, state) in [(on.as_str(), true), (OFF, false)] {
                        let id = form_ap::button_state(update, &look, size, round, &sign, state);
                        form_ap::turn_appearance(update, id, turn, rect_size);
                        normal.set(name.as_bytes().to_vec(), id);
                    }
                    dict.set("AP", dictionary! { "N" => normal });
                }
                _ => {
                    let look = form::look(prev, &dict, form::acro_form(prev));
                    let font = self
                        .fonts
                        .get(&field.font)
                        .ok_or_else(|| EditError::UnknownFont(field.font.clone()))?;
                    let embedded = fonts
                        .get(&field.font)
                        .ok_or_else(|| EditError::UnknownFont(field.font.clone()))?;
                    let ap = form_ap::appearance(update, field, &look, size, font, embedded);
                    form_ap::turn_appearance(update, ap, turn, rect_size);
                    dict.set("AP", dictionary! { "N" => ap });
                    // Rich text of another program would be shown instead of the value.
                    if valued {
                        dict.remove(b"RV");
                    }
                }
            }
        }
        // `/I` of a list box that allows several choices.
        let mut indexes: Option<Object> = None;
        let value = match &field.kind {
            FieldKind::Button => None,
            _ if !valued => None,
            FieldKind::Check { on } | FieldKind::Radio { on, .. } => {
                // A file may name an on-state without drawing it.
                let drawn = redrawn
                    || dict
                        .get(b"AP")
                        .ok()
                        .and_then(|o| parse::resolve(prev, o))
                        .and_then(|o| o.as_dict().ok())
                        .and_then(|ap| ap.get(b"N").ok())
                        .and_then(|o| parse::resolve(prev, o))
                        .and_then(|o| o.as_dict().ok())
                        .is_some_and(|n| n.has(on.as_bytes()));
                if field.checked && !drawn {
                    let mark = form_ap::check_mark(update, size);
                    form_ap::turn_appearance(update, mark, turn, rect_size);
                    let mut normal = dictionary! {};
                    normal.set(on.as_bytes().to_vec(), mark);
                    let mut ap = dictionary! { "N" => normal };
                    if let Some(old) = dict
                        .get(b"AP")
                        .ok()
                        .and_then(|o| parse::resolve(prev, o))
                        .and_then(|o| o.as_dict().ok())
                    {
                        for (key, value) in old {
                            if key != b"N" {
                                ap.set(key.clone(), value.clone());
                            }
                        }
                    }
                    dict.set("AP", ap);
                }
                Some(self.group_state(field.group))
            }
            // A value the program cannot show stays (the field was only designed).
            _ if field.design.foreign_value => None,
            FieldKind::List {
                choices,
                multi: true,
            } => {
                // One choice is a string, several an array, in the order of the choices.
                let exports: Vec<Object> = field
                    .selected
                    .iter()
                    .filter_map(|&i| choices.get(i))
                    .map(|c| utf16(&c.export))
                    .collect();
                indexes = Some(Object::Array(
                    field
                        .selected
                        .iter()
                        .map(|&i| Object::Integer(i as i64))
                        .collect(),
                ));
                Some(match <[Object; 1]>::try_from(exports) {
                    Ok([one]) => one,
                    Err(many) => Object::Array(many),
                })
            }
            _ => Some(utf16(&field.value)),
        };
        let parent = form::parent_node(&dict);
        let node = match parent {
            Some(parent) => match nodes.entry(parent) {
                std::collections::btree_map::Entry::Occupied(found) => found.into_mut(),
                std::collections::btree_map::Entry::Vacant(empty) => {
                    // The node of a group of radio buttons made here is not in the file.
                    let of_file = prev.get_dictionary(parent).ok().cloned();
                    let node = match (of_file, place.group) {
                        (Some(node), _) => node,
                        (None, Some(_)) => {
                            let mut node = dictionary! {};
                            field_design::write_node(prev, &mut node, field, None);
                            node
                        }
                        (None, None) => {
                            return Err(EditError::Write("the field has no node".into()));
                        }
                    };
                    empty.insert(node)
                }
            },
            None => &mut dict,
        };
        // A new button in a group of the file: what changed for the group since then (its other
        // buttons may all be deleted, so nobody else writes it).
        let of_group = self.entries.values().find_map(|e| match &e.original {
            Some(Annot::Field(f)) if f.group == field.group => Some(f),
            _ => None,
        });
        let base = was.or(of_group.filter(|_| place.group.is_some()));
        let mut hidden = Vec::new();
        if designed && (base.is_some() || place.group.is_none()) {
            hidden = field_design::write_node(prev, node, field, base);
        }
        let list = |node: &Dictionary, key: &[u8]| -> Option<Vec<Object>> {
            let list = parse::resolve(prev, node.get(key).ok()?)?;
            list.as_array().ok().cloned()
        };
        // The export values go by the place of a button in `/Kids`.
        if place.group.is_some() {
            // The new button goes to the end of its group, its export value too.
            let mut kids = list(node, b"Kids").unwrap_or_default();
            if let Some(mut options) = list(node, b"Opt") {
                for kid in kids.iter().skip(options.len()) {
                    let state = parse::resolve(prev, kid)
                        .and_then(|k| k.as_dict().ok())
                        .and_then(|k| form::on_state(prev, k));
                    options.push(utf16(&state.unwrap_or_default()));
                }
                options.truncate(kids.len());
                options.push(field_on(field));
                node.set("Opt", options);
            }
            kids.push(Object::Reference(place.id));
            node.set("Kids", kids);
        } else if new_state && let Some(mut options) = list(node, b"Opt") {
            let at = match list(node, b"Kids") {
                Some(kids) => kids
                    .iter()
                    .position(|k| k.as_reference().ok() == Some(place.id)),
                None => Some(0),
            };
            if let Some(option) = at.and_then(|at| options.get_mut(at)) {
                *option = field_on(field);
                node.set("Opt", options);
            }
        }
        if let Some(value) = value {
            node.set("V", value);
            node.remove(b"RV");
            // The selected indexes of a list box would show the old choice.
            node.remove(b"I");
            if let Some(indexes) = indexes {
                node.set("I", indexes);
            }
        }
        if parent.is_some() {
            for key in hidden {
                dict.remove(key.as_bytes());
            }
        }
        Ok(dict)
    }
}

/// Where a widget is written.
#[derive(Clone, Copy)]
pub(super) struct Place {
    /// Its object.
    pub id: ObjectId,
    /// A new radio button: the node of its group.
    pub group: Option<ObjectId>,
}

/// The export value of a new radio button is the name of its on-state.
fn field_on(field: &Field) -> Object {
    match &field.kind {
        FieldKind::Check { on } | FieldKind::Radio { on, .. } => utf16(on),
        _ => Object::Null,
    }
}

/// Whether the update draws the picture of a field with a font.
pub(super) fn is_redrawn(entry: &Entry, field: &Field) -> bool {
    form_ap::is_drawn(field)
        && !matches!(&entry.original, Some(Annot::Field(was)) if field.same_picture(was))
}
