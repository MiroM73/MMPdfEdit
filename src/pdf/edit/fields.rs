//! Writing the form fields of an update (#15): `/V` on the field node, `/AS` or a new `/AP` on the
//! widget. See `form.rs` for how a field is read and `form_ap.rs` for what a value looks like.

use std::collections::{BTreeMap, HashMap};

use lopdf::{Dictionary, Document, Object, ObjectId, dictionary};

use super::write::utf16;
use super::{EditError, EditSession, Entry};
use crate::pdf::annot::{Annot, Field, FieldKind};
use crate::pdf::appearance::EmbeddedFont;
use crate::pdf::edit_parse as parse;
use crate::pdf::form::{self, OFF};
use crate::pdf::form_ap;

impl EditSession {
    /// The on-state name that is checked among the widgets of the field `group`, else Off.
    fn group_state(&self, group: u64) -> Object {
        let on = self
            .entries
            .values()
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

    /// The dictionary of a widget with its new state. The field node's `/V` goes into `nodes`
    /// (or into the returned dictionary when the widget is the node itself).
    pub(super) fn field_dictionary(
        &self,
        update: &mut Document,
        entry: &Entry,
        field: &Field,
        fonts: &HashMap<String, EmbeddedFont>,
        nodes: &mut BTreeMap<ObjectId, Dictionary>,
    ) -> Result<Dictionary, EditError> {
        let prev = self.inc.get_prev_documents();
        let slot = entry.slot.as_ref().ok_or(EditError::NoSuchTarget)?;
        let mut dict = slot.dict.clone();
        let rect = dict
            .get(b"Rect")
            .ok()
            .and_then(|o| parse::rectangle(prev, o))
            .ok_or(EditError::NoSuchTarget)?;
        // A widget turned against its page (`/MK /R`) is drawn upright in a box with the sides
        // swapped (90 / 270) and turned by the `/Matrix` of the appearance (#77).
        let turn = form::widget_turn(prev, &dict);
        let rect_size = (rect.width(), rect.height());
        let size = if turn % 180 == 90 {
            (rect_size.1, rect_size.0)
        } else {
            rect_size
        };
        // `/I` of a list box that allows several choices.
        let mut indexes: Option<Object> = None;
        let value = match &field.kind {
            FieldKind::Check { on } | FieldKind::Radio { on, .. } => {
                let state = if field.checked { on.as_str() } else { OFF };
                dict.set("AS", Object::Name(state.as_bytes().to_vec()));
                // A file may name an on-state without drawing it.
                let drawn = dict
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
                self.group_state(field.group)
            }
            _ => {
                let acro = form::acro_form(prev);
                let look = form::look(prev, &dict, acro);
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
                dict.remove(b"RV");
                match &field.kind {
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
                        match <[Object; 1]>::try_from(exports) {
                            Ok([one]) => one,
                            Err(many) => Object::Array(many),
                        }
                    }
                    _ => utf16(&field.value),
                }
            }
        };
        match form::parent_node(&slot.dict) {
            Some(parent) => {
                let node = match nodes.entry(parent) {
                    std::collections::btree_map::Entry::Occupied(found) => found.into_mut(),
                    std::collections::btree_map::Entry::Vacant(empty) => {
                        let old = prev
                            .get_dictionary(parent)
                            .map_err(|e| EditError::Write(e.to_string()))?;
                        empty.insert(old.clone())
                    }
                };
                node.set("V", value);
                node.remove(b"RV");
                // The selected indexes of a list box would show the old choice.
                node.remove(b"I");
                if let Some(indexes) = indexes {
                    node.set("I", indexes);
                }
            }
            None => {
                dict.set("V", value);
                dict.remove(b"I");
                if let Some(indexes) = indexes {
                    dict.set("I", indexes);
                }
            }
        }
        Ok(dict)
    }
}
