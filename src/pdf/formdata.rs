//! Form data as a file (#123): the values of the fields of a document written as XFDF, FDF or CSV
//! and read back. This module holds the model and what is common (the file type, reading the
//! values from a document, the tree the dotted names make); the formats are `formdata_xfdf.rs`,
//! `formdata_fdf.rs` and `formdata_csv.rs`. Pure: what is read comes from other people and is
//! never trusted (size, depth and count limits, nothing panics).
//!
//! One entry is one field (not one widget), named by its fully qualified name. A text is the text,
//! a combo or list box has the export value(s), a check box or radio group has the name of its
//! on-state or `Off`. Push buttons, signature fields and password fields are not exported. Hidden
//! widgets are skipped by the form code of the program (they cannot be filled), so a field that has
//! only hidden widgets can be exported but not imported.

use std::collections::HashMap;
use std::collections::HashSet;
use std::path::Path;

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::edit_parse::{get, resolve, text};
use super::form;

/// A larger file is not read.
pub const MAX_BYTES: u64 = super::xfdf::MAX_BYTES;
/// More fields than this are not read (or written).
pub const MAX_FIELDS: usize = 50_000;
/// How deep the names of fields are nested (the dots of `a.b.c`).
pub const MAX_DEPTH: usize = 32;

/// One field and its value(s).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    /// The fully qualified name, e.g. `form.address.street`.
    pub name: String,
    /// One value (the text, the export value, the on-state); several for a list box that allows
    /// them, none when nothing is selected. Empty text is one empty value.
    pub values: Vec<String>,
    /// A check box or radio group: its value is a PDF name in FDF.
    pub button: bool,
}

/// The values of the fields of a document, in the order of the form.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FormData {
    pub entries: Vec<Entry>,
}

/// The file types.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Xfdf,
    Fdf,
    Csv,
}

impl Format {
    pub fn extension(self) -> &'static str {
        match self {
            Format::Xfdf => "xfdf",
            Format::Fdf => "fdf",
            Format::Csv => "csv",
        }
    }

    /// The format a file name says: `.xfdf` (`.xml`), `.fdf` or `.csv` in any case.
    pub fn from_path(path: &Path) -> Option<Format> {
        let extension = path.extension()?.to_string_lossy().to_ascii_lowercase();
        match extension.as_str() {
            "xfdf" | "xml" => Some(Format::Xfdf),
            "fdf" => Some(Format::Fdf),
            "csv" => Some(Format::Csv),
            _ => None,
        }
    }

    /// The format a file's content looks like: `%FDF` (FDF), a `<` (XFDF), else CSV.
    pub fn sniff(bytes: &[u8]) -> Format {
        let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
        let start = bytes
            .iter()
            .position(|b| !b.is_ascii_whitespace())
            .unwrap_or(bytes.len());
        let rest = &bytes[start..];
        if rest.starts_with(b"%FDF") {
            Format::Fdf
        } else if rest.starts_with(b"<") {
            Format::Xfdf
        } else {
            Format::Csv
        }
    }
}

/// Why a file is no form data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormDataError {
    /// Not this format (or damaged).
    NotFormData,
    TooLarge,
    /// A CSV file with a header but no row of values.
    NoValues,
}

/// What a file holds.
#[derive(Debug, Default, PartialEq)]
pub struct Read {
    pub data: FormData,
    /// CSV: rows after the first one of values, which are not used.
    pub extra_rows: usize,
}

/// `data` as a file of `format` (UTF-8 for XFDF and CSV).
pub fn write(format: Format, data: &FormData) -> Vec<u8> {
    match format {
        Format::Xfdf => super::formdata_xfdf::write(data).into_bytes(),
        Format::Fdf => super::formdata_fdf::write(data),
        Format::Csv => super::formdata_csv::write(data),
    }
}

/// Reads a file of `format`.
pub fn read(format: Format, bytes: &[u8]) -> Result<Read, FormDataError> {
    if bytes.len() as u64 > MAX_BYTES {
        return Err(FormDataError::TooLarge);
    }
    match format {
        Format::Xfdf => super::formdata_xfdf::read(bytes),
        Format::Fdf => super::formdata_fdf::read(bytes),
        Format::Csv => super::formdata_csv::read(bytes),
    }
}

/// Reads a file whose type the name tells, or the content when the name does not.
pub fn read_file(path: &Path, bytes: &[u8]) -> Result<Read, FormDataError> {
    read(
        Format::from_path(path).unwrap_or_else(|| Format::sniff(bytes)),
        bytes,
    )
}

/// The names of `data` as a tree: `a.b` and `a.c` share the node `a`. What XFDF and FDF nest.
#[derive(Debug, Default)]
pub(super) struct Node {
    pub name: String,
    /// `Some` when a field has this very name.
    pub values: Option<Vec<String>>,
    pub button: bool,
    pub kids: Vec<Node>,
    index: HashMap<String, usize>,
}

impl Node {
    /// The tree of `data` (only the children of the returned root count).
    pub fn tree(data: &FormData) -> Node {
        let mut root = Node::default();
        for entry in data.entries.iter().take(MAX_FIELDS) {
            if entry.name.is_empty() {
                continue;
            }
            let mut node = &mut root;
            for part in entry.name.split('.') {
                let at = match node.index.get(part) {
                    Some(&at) => at,
                    None => {
                        node.kids.push(Node {
                            name: part.to_owned(),
                            ..Node::default()
                        });
                        node.index.insert(part.to_owned(), node.kids.len() - 1);
                        node.kids.len() - 1
                    }
                };
                node = &mut node.kids[at];
            }
            node.values = Some(entry.values.clone());
            node.button = entry.button;
        }
        root
    }
}

/// The values of every field of a document, read from the `/AcroForm` tree. Fields that cannot be
/// exported (push buttons, signatures, passwords) and nameless ones are left out.
pub fn collect(doc: &Document) -> FormData {
    let mut out = FormData::default();
    let Some(fields) = form::acro_form(doc)
        .and_then(|acro| get(doc, acro, b"Fields"))
        .and_then(|o| o.as_array().ok())
    else {
        return out;
    };
    let mut seen = HashSet::new();
    for item in fields {
        walk(doc, item, &mut Vec::new(), &mut seen, &mut out, 0);
    }
    out
}

fn walk<'a>(
    doc: &'a Document,
    item: &'a Object,
    path: &mut Vec<&'a Dictionary>,
    seen: &mut HashSet<ObjectId>,
    out: &mut FormData,
    depth: usize,
) {
    if depth > MAX_DEPTH || out.entries.len() >= MAX_FIELDS {
        return;
    }
    if let Ok(id) = item.as_reference()
        && !seen.insert(id)
    {
        return;
    }
    let Some(dict) = resolve(doc, item).and_then(|o| o.as_dict().ok()) else {
        return;
    };
    path.push(dict);
    let kids: Vec<&Object> = get(doc, dict, b"Kids")
        .and_then(|o| o.as_array().ok())
        .map(|list| list.iter().collect())
        .unwrap_or_default();
    let field_kids: Vec<&Object> = kids
        .iter()
        .copied()
        .filter(|k| {
            resolve(doc, k)
                .and_then(|o| o.as_dict().ok())
                .is_some_and(|d| d.has(b"T"))
        })
        .collect();
    if field_kids.is_empty() {
        terminal(doc, path, &kids, out);
    } else {
        for kid in field_kids {
            walk(doc, kid, path, seen, out, depth + 1);
        }
    }
    path.pop();
}

/// The entry of the field at the end of `path`; `kids` are its widgets (when it has some).
fn terminal(doc: &Document, path: &[&Dictionary], kids: &[&Object], out: &mut FormData) {
    // The nodes nearest first, as `form::inherited` wants them.
    let chain: Vec<&Dictionary> = path.iter().rev().copied().collect();
    let name = path
        .iter()
        .filter_map(|node| text(doc, node, b"T"))
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(".");
    let Some(field) = path.last() else {
        return;
    };
    if name.is_empty() {
        return;
    }
    let ff = form::inherited(doc, &chain, b"Ff")
        .and_then(|o| super::edit_parse::number(doc, o))
        .map_or(0, |v| v as i64);
    let Some(field_type) = form::inherited(doc, &chain, b"FT").and_then(|o| o.as_name().ok())
    else {
        return;
    };
    let value = form::inherited(doc, &chain, b"V");
    let string = |o: &Object| -> Option<String> {
        match resolve(doc, o)? {
            Object::Name(name) => Some(String::from_utf8_lossy(name).into_owned()),
            s @ Object::String(..) => lopdf::decode_text_string(s).ok(),
            _ => None,
        }
    };
    let (values, button) = match field_type {
        b"Tx" => {
            if ff & form::PASSWORD != 0 {
                return;
            }
            let text = match value {
                Some(s @ Object::String(..)) => string(s).unwrap_or_default(),
                _ => String::new(),
            };
            (vec![text], false)
        }
        b"Ch" => {
            let values = match value {
                Some(Object::Array(items)) => items.iter().filter_map(string).collect(),
                Some(s @ Object::String(..)) => vec![string(s).unwrap_or_default()],
                _ if ff & form::MULTI_SELECT != 0 && ff & form::COMBO == 0 => Vec::new(),
                _ => vec![String::new()],
            };
            (values, false)
        }
        b"Btn" => {
            if ff & form::PUSH_BUTTON != 0 {
                return;
            }
            // What the widgets show wins over `/V`, like where the program reads a field.
            // The widgets with their objects (the position in `/Kids` finds the export value).
            let widgets: Vec<(Option<ObjectId>, &Dictionary)> = if kids.is_empty() {
                vec![(None, field)]
            } else {
                kids.iter()
                    .filter_map(|k| {
                        let dict = resolve(doc, k)?.as_dict().ok()?;
                        Some((k.as_reference().ok(), dict))
                    })
                    .collect()
            };
            let states: Vec<Option<&[u8]>> = widgets
                .iter()
                .map(|(_, w)| get(doc, w, b"AS").and_then(|o| o.as_name().ok()))
                .collect();
            let shown = if states.iter().any(Option::is_some) {
                widgets.iter().zip(&states).find_map(|(w, s)| {
                    let s = (*s).filter(|s| *s != form::OFF.as_bytes())?;
                    Some((*w, String::from_utf8_lossy(s).into_owned()))
                })
            } else {
                match value {
                    Some(Object::Name(name)) => {
                        let name = String::from_utf8_lossy(name).into_owned();
                        let widget = widgets.iter().find(|(_, w)| {
                            form::on_state(doc, w).as_deref() == Some(name.as_str())
                        });
                        widget.map(|w| (*w, name))
                    }
                    _ => None,
                }
            };
            // The export value of the shown widget names the state when the field has one (#198).
            let state = match shown {
                Some(((id, _), name)) => form::export_value(doc, field, &chain, id).unwrap_or(name),
                None => form::OFF.to_owned(),
            };
            (vec![state], true)
        }
        _ => return,
    };
    out.entries.push(Entry {
        name,
        values,
        button,
    });
}

#[cfg(test)]
#[path = "formdata_tests.rs"]
mod tests;
