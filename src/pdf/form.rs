//! Reading the form fields of a file (#15): the widgets on a page, with the field they belong to.
//! Pure: `lopdf` objects in, plain data out. What a value looks like on the page is in
//! `form_ap.rs`, writing it is in `edit.rs`.
//!
//! A field is a tree: the keys `/FT /Ff /V /DA /Q /Opt /MaxLen` are inherited from the nodes above
//! a widget, its name is the `/T`s from the root joined with dots. A widget that has no `/T` is
//! only the look of its parent (the terminal field node); one that has one is a field itself.

use lopdf::{Dictionary, Document, Object, ObjectId};

use crate::pdf::annot::{Access, Annot, Choice, Field, FieldKind, PageGeometry};
use crate::pdf::edit_parse::{HIDDEN, NO_VIEW, get, number, numbers, rectangle, text};
use crate::pdf::field_design;

/// How far the `/Parent` chain of a field is followed; a damaged file may contain a cycle.
const MAX_DEPTH: usize = 32;

// Field flags (ISO 32000-1, tables 221, 226, 228, 230).
pub(crate) const READ_ONLY: i64 = 1;
pub(crate) const REQUIRED: i64 = 1 << 1;
pub(crate) const MULTILINE: i64 = 1 << 12;
pub(crate) const PASSWORD: i64 = 1 << 13;
pub(crate) const NO_TOGGLE_TO_OFF: i64 = 1 << 14;
pub(crate) const RADIO: i64 = 1 << 15;
pub(crate) const PUSH_BUTTON: i64 = 1 << 16;
pub(crate) const COMBO: i64 = 1 << 17;
pub(crate) const EDIT: i64 = 1 << 18;
pub(crate) const MULTI_SELECT: i64 = 1 << 21;
pub(crate) const COMB: i64 = 1 << 24;

/// The name of the state of a check box or radio button that is "off".
pub const OFF: &str = "Off";

/// The widget and the nodes above it, the widget first.
pub fn chain<'a>(doc: &'a Document, dict: &'a Dictionary) -> Vec<&'a Dictionary> {
    let mut nodes = vec![dict];
    let mut node = dict;
    for _ in 0..MAX_DEPTH {
        match get(doc, node, b"Parent").and_then(|o| o.as_dict().ok()) {
            Some(parent) => {
                nodes.push(parent);
                node = parent;
            }
            None => break,
        }
    }
    nodes
}

/// The names of the nodes above a field node, each with its dot: what comes before its own `/T` in
/// the full name (empty at the top).
pub fn name_above(doc: &Document, node: &Dictionary) -> String {
    chain(doc, node)[1..]
        .iter()
        .rev()
        .filter_map(|n| text(doc, n, b"T"))
        .filter(|part| !part.is_empty())
        .map(|part| part + ".")
        .collect()
}

/// The value of `key` at the nearest node that has it.
pub fn inherited<'a>(
    doc: &'a Document,
    chain: &[&'a Dictionary],
    key: &[u8],
) -> Option<&'a Object> {
    chain.iter().find_map(|node| get(doc, node, key))
}

/// The object of the field node a widget belongs to: the widget itself when it has a name or no
/// parent (`None` then: the caller knows its own object), else the parent.
pub fn parent_node(dict: &Dictionary) -> Option<ObjectId> {
    if dict.has(b"T") {
        return None;
    }
    dict.get(b"Parent").ok()?.as_reference().ok()
}

fn flags(doc: &Document, chain: &[&Dictionary]) -> i64 {
    inherited(doc, chain, b"Ff")
        .and_then(|o| number(doc, o))
        .map_or(0, |v| v as i64)
}

/// The on-state of a button: the name in `/AP /N` that is not Off.
pub(crate) fn on_state(doc: &Document, widget: &Dictionary) -> Option<String> {
    let ap = get(doc, widget, b"AP")?.as_dict().ok()?;
    let normal = get(doc, ap, b"N")?.as_dict().ok()?;
    normal
        .iter()
        .map(|(name, _)| String::from_utf8_lossy(name).into_owned())
        .find(|name| name != OFF)
}

/// The export value of a check box or radio button widget (#198): the entry of the field's `/Opt`
/// at the position of the widget in the `/Kids` of the field node `field` (ISO 32000-1 12.7.4.2.3;
/// not the number in the name of the on-state). A field merged with its only widget, with no
/// `/Kids`, uses entry 0. `chain` is the field node and the nodes above it, nearest first.
/// `None` for a missing, too short or non-text entry, an empty one and `Off`.
pub fn export_value(
    doc: &Document,
    field: &Dictionary,
    chain: &[&Dictionary],
    widget: Option<ObjectId>,
) -> Option<String> {
    let options = inherited(doc, chain, b"Opt")?.as_array().ok()?;
    let index = match get(doc, field, b"Kids") {
        Some(Object::Array(kids)) => {
            let widget = widget?;
            kids.iter()
                .position(|kid| kid.as_reference().ok() == Some(widget))?
        }
        Some(_) => return None,
        None => 0,
    };
    let entry = crate::pdf::edit_parse::resolve(doc, options.get(index)?)?;
    let Object::String(..) = entry else {
        return None;
    };
    let export = lopdf::decode_text_string(entry).ok()?;
    (!export.is_empty() && export != OFF).then_some(export)
}

/// `/DV` of a field: a string, a name (a button's state) or an array of strings; empty without one.
pub fn default_values(doc: &Document, chain: &[&Dictionary]) -> Vec<String> {
    let one = |o: &Object| -> Option<String> {
        match crate::pdf::edit_parse::resolve(doc, o)? {
            Object::Name(name) => Some(String::from_utf8_lossy(name).into_owned()),
            string @ Object::String(..) => lopdf::decode_text_string(string).ok(),
            _ => None,
        }
    };
    match inherited(doc, chain, b"DV") {
        Some(Object::Array(items)) => items.iter().filter_map(one).collect(),
        Some(other) => one(other).into_iter().collect(),
        None => Vec::new(),
    }
}

/// The selected choices of a list box that allows several, as indexes (sorted). `/V` is a string or
/// an array of strings; `/I` tells which choice when two have the same export value. `None` when a
/// value is not one of the choices (it would be lost by a change) or is not text.
fn selection(
    doc: &Document,
    chain: &[&Dictionary],
    choices: &[Choice],
    value: Option<&Object>,
) -> Option<Vec<usize>> {
    let text = |o: &Object| {
        let object = crate::pdf::edit_parse::resolve(doc, o)?;
        lopdf::decode_text_string(object).ok()
    };
    let values: Vec<String> = match value {
        None | Some(Object::Null) => Vec::new(),
        Some(Object::Array(items)) => items.iter().map(text).collect::<Option<_>>()?,
        Some(one @ Object::String(..)) => vec![text(one)?],
        Some(_) => return None,
    };
    let listed: Vec<usize> = inherited(doc, chain, b"I")
        .and_then(|o| o.as_array().ok())
        .map(|items| {
            items
                .iter()
                .filter_map(|o| number(doc, o))
                .filter(|n| *n >= 0.0)
                .map(|n| n as usize)
                .collect()
        })
        .unwrap_or_default();
    let exports = |indexes: &[usize]| -> Option<Vec<String>> {
        indexes
            .iter()
            .map(|&i| choices.get(i).map(|c| c.export.clone()))
            .collect()
    };
    if !listed.is_empty() && exports(&listed).as_ref() == Some(&values) {
        let mut found = listed;
        found.sort_unstable();
        found.dedup();
        return Some(found);
    }
    // `/V` wins: each value takes the first choice with that export that is not taken yet.
    let mut found: Vec<usize> = Vec::new();
    for wanted in &values {
        let at = choices
            .iter()
            .enumerate()
            .position(|(i, c)| c.export == *wanted && !found.contains(&i))?;
        found.push(at);
    }
    found.sort_unstable();
    Some(found)
}

fn choices(doc: &Document, chain: &[&Dictionary]) -> Vec<Choice> {
    let Some(options) = inherited(doc, chain, b"Opt").and_then(|o| o.as_array().ok()) else {
        return Vec::new();
    };
    let string = |o: &Object| {
        let object = crate::pdf::edit_parse::resolve(doc, o)?;
        lopdf::decode_text_string(object).ok()
    };
    options
        .iter()
        .filter_map(|option| {
            let option = crate::pdf::edit_parse::resolve(doc, option)?;
            match option {
                Object::Array(pair) => Some(Choice {
                    export: string(pair.first()?)?,
                    label: string(pair.get(1)?)?,
                }),
                other => {
                    let text = lopdf::decode_text_string(other).ok()?;
                    Some(Choice {
                        export: text.clone(),
                        label: text,
                    })
                }
            }
        })
        .collect()
}

/// Reads a widget annotation: its field and what may be done with it. `None` for what the program
/// does not know: signatures, hidden widgets. A push button is only looked at (and designed, #122). `id` is the object of `dict`;
/// `fallback_group` names a field whose node has no object (a widget written directly into
/// `/Annots`).
pub fn widget(
    doc: &Document,
    dict: &Dictionary,
    id: Option<ObjectId>,
    fallback_group: u64,
    page: usize,
    geometry: PageGeometry,
) -> Option<(Annot, Access)> {
    let f = get(doc, dict, b"F")
        .and_then(|o| o.as_i64().ok())
        .unwrap_or(0);
    if f & (HIDDEN | NO_VIEW) != 0 {
        return None;
    }
    let rect = rectangle(doc, dict.get(b"Rect").ok()?)?;
    let chain = chain(doc, dict);
    let ff = flags(doc, &chain);
    let field_type = inherited(doc, &chain, b"FT")?.as_name().ok()?;
    // The value is of a kind the program cannot show; it is not filled then.
    let mut foreign = false;
    let value = inherited(doc, &chain, b"V");
    let mut value_text = String::new();
    let mut checked = false;
    let mut selected: Vec<usize> = Vec::new();
    let mut export = None;
    let kind = match field_type {
        b"Tx" => {
            match value {
                Some(Object::String(..)) => {
                    value_text = lopdf::decode_text_string(value?).unwrap_or_default();
                }
                // A value that is a stream, and anything else we cannot show.
                Some(Object::Name(_) | Object::Stream(_) | Object::Array(_)) => foreign = true,
                _ => {}
            }
            let max_len = inherited(doc, &chain, b"MaxLen")
                .and_then(|o| number(doc, o))
                .filter(|n| *n > 0.0)
                .map(|n| n as usize);
            FieldKind::Text {
                multiline: ff & MULTILINE != 0,
                password: ff & PASSWORD != 0,
                comb: ff & COMB != 0 && max_len.is_some() && ff & (MULTILINE | PASSWORD) == 0,
                max_len,
            }
        }
        b"Btn" => {
            if ff & PUSH_BUTTON != 0 {
                FieldKind::Button
            } else {
                let on = on_state(doc, dict).unwrap_or_else(|| "Yes".into());
                let node = match parent_node(dict) {
                    Some(_) => chain.get(1).copied().unwrap_or(dict),
                    None => dict,
                };
                export = export_value(doc, node, &chain, id);
                let state = get(doc, dict, b"AS").and_then(|o| o.as_name().ok());
                checked = match state {
                    Some(name) => name != OFF.as_bytes(),
                    None => value
                        .and_then(|o| o.as_name().ok())
                        .is_some_and(|name| name == on.as_bytes()),
                };
                if ff & RADIO != 0 {
                    FieldKind::Radio {
                        on,
                        clear: ff & NO_TOGGLE_TO_OFF == 0,
                    }
                } else {
                    FieldKind::Check { on }
                }
            }
        }
        b"Ch" => {
            match value {
                Some(Object::String(..)) => {
                    value_text = lopdf::decode_text_string(value?).unwrap_or_default();
                }
                Some(Object::Array(_) | Object::Stream(_)) => foreign = true,
                _ => {}
            }
            let choices = choices(doc, &chain);
            if ff & COMBO != 0 {
                FieldKind::Combo {
                    choices,
                    editable: ff & EDIT != 0,
                }
            } else {
                let multi = ff & MULTI_SELECT != 0;
                if multi {
                    // An array is foreign above; a multi-select list reads it.
                    match selection(doc, &chain, &choices, value) {
                        Some(found) => {
                            selected = found;
                            foreign = false;
                        }
                        None => foreign = true,
                    }
                }
                FieldKind::List { choices, multi }
            }
        }
        _ => return None,
    };
    let name = chain
        .iter()
        .rev()
        .filter_map(|node| text(doc, node, b"T"))
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(".");
    let group = match parent_node(dict) {
        Some(parent) => u64::from(parent.0),
        None => id.map_or(fallback_group, |id| u64::from(id.0)),
    };
    let mut design = field_design::read(doc, dict, &chain, ff);
    design.foreign_value = foreign;
    let field = Field {
        page,
        rect: geometry.rect_to_view(rect),
        name,
        group,
        kind,
        value: value_text,
        selected,
        checked,
        font: String::new(),
        default: default_values(doc, &chain),
        required: ff & REQUIRED != 0,
        export,
        design: design.into(),
        // The scan knows the order of the page.
        tab: None,
    };
    let access = field.access();
    Some((Annot::Field(field), access))
}

/// How far a widget is turned against its page, `/MK /R`: 0, 90, 180 or 270 degrees
/// counterclockwise (anything else is no turn). Its appearance then needs a `/Matrix`.
pub fn widget_turn(doc: &Document, dict: &Dictionary) -> u16 {
    let turn = get(doc, dict, b"MK")
        .and_then(|o| o.as_dict().ok())
        .and_then(|mk| get(doc, mk, b"R"))
        .and_then(|o| number(doc, o))
        .map_or(0, |r| (r as i64).rem_euclid(360));
    match turn {
        90 | 180 | 270 => turn as u16,
        _ => 0,
    }
}

/// What the appearance of a text or choice field is drawn with, read from the file when it is
/// written.
#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    /// 0 = fit to the height of the field.
    pub size: f32,
    pub color: [u8; 3],
    /// `/Q`: 0 left, 1 centred, 2 right.
    pub align: u8,
    pub background: Option<[u8; 3]>,
    pub border: Option<[u8; 3]>,
    pub border_width: f32,
}

/// The look of the widget `dict`; `acro` is the `/AcroForm` dictionary (its `/DA` is the default).
pub fn look(doc: &Document, dict: &Dictionary, acro: Option<&Dictionary>) -> Look {
    let chain = chain(doc, dict);
    let da = inherited(doc, &chain, b"DA")
        .or_else(|| acro.and_then(|a| get(doc, a, b"DA")))
        .and_then(|o| lopdf::decode_text_string(o).ok())
        .unwrap_or_default();
    let style = crate::pdf::edit_parse::default_appearance(&da);
    let align = inherited(doc, &chain, b"Q")
        .or_else(|| acro.and_then(|a| get(doc, a, b"Q")))
        .and_then(|o| number(doc, o))
        .map_or(0, |q| q as u8);
    let mk = get(doc, dict, b"MK").and_then(|o| o.as_dict().ok());
    let colour = |key: &[u8]| {
        let values = numbers(doc, get(doc, mk?, key)?)?;
        crate::pdf::edit_parse::colour(&values)
    };
    // Without `/BS` a border is one point wide (a shown border needs `/MK /BC`).
    let border_width = get(doc, dict, b"BS")
        .and_then(|o| o.as_dict().ok())
        .and_then(|bs| get(doc, bs, b"W"))
        .and_then(|o| number(doc, o))
        .unwrap_or(1.0);
    let border = colour(b"BC");
    Look {
        size: style.size.unwrap_or(0.0),
        color: style.color.unwrap_or([0, 0, 0]),
        align: align.min(2),
        background: colour(b"BG"),
        border_width: if border.is_some() { border_width } else { 0.0 },
        border,
    }
}

/// The `/AcroForm` dictionary of the catalog.
pub fn acro_form(doc: &Document) -> Option<&Dictionary> {
    let catalog = doc.catalog().ok()?;
    get(doc, catalog, b"AcroForm")?.as_dict().ok()
}

/// Whether the form of a file has scripts: document-level JavaScript, a JavaScript action
/// anywhere (a widget's `/A`, an open action, …), an additional-actions `/AA` on a widget or the
/// catalog, or a calculation order `/AcroForm /CO` (#76). None of it is run by the program.
pub fn has_scripts(doc: &Document) -> bool {
    // Scripts of a document without a form (a link that runs one) are not this note's business.
    let (Ok(catalog), Some(_)) = (doc.catalog(), acro_form(doc)) else {
        return false;
    };
    let names_js = get(doc, catalog, b"Names")
        .and_then(|o| o.as_dict().ok())
        .is_some_and(|names| names.has(b"JavaScript"));
    let calculated = acro_form(doc)
        .and_then(|acro| get(doc, acro, b"CO"))
        .and_then(|o| o.as_array().ok())
        .is_some_and(|order| !order.is_empty());
    names_js
        || calculated
        || catalog.has(b"AA")
        || doc.objects.values().any(|object| {
            let dict = match object {
                Object::Dictionary(dict) => dict,
                Object::Stream(stream) => &stream.dict,
                _ => return false,
            };
            let widget = dict
                .get(b"Subtype")
                .ok()
                .and_then(|o| o.as_name().ok())
                .is_some_and(|n| n == b"Widget");
            let javascript = dict
                .get(b"S")
                .ok()
                .and_then(|o| o.as_name().ok())
                .is_some_and(|n| n == b"JavaScript");
            javascript || (widget && dict.has(b"AA"))
        })
}
