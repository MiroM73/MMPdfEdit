//! What a document still leads to (#184). Unlike the collector of `lopdf` this one does not follow a
//! name in the resources that nothing visible draws: such a dictionary is often shared by many
//! pages, and a name in it would keep the whole object in the file.

use std::collections::HashSet;

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::walk::KINDS;
use crate::pdf::edit_parse::get;

/// What an object is where it was found.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Role {
    Plain,
    /// `/Resources`; `true`: those of the form (`/DR`), whose fonts the values of its fields are
    /// written with.
    Resources(bool),
    /// The entries of one kind of resources.
    Kind(&'static str, bool),
}

pub struct Reach<'a> {
    pub doc: &'a Document,
    /// Whether a resource (its kind and the object) is still used.
    pub used: &'a dyn Fn(&'static str, ObjectId) -> bool,
    /// Never followed.
    pub skip: &'a HashSet<ObjectId>,
    /// The list of layers counts too.
    pub list: bool,
}

/// An item of the structure tree that names an object it describes: that does not keep it.
fn describes(dict: &Dictionary, key: &[u8]) -> bool {
    let typed = dict.get(b"Type").and_then(Object::as_name).ok() == Some(b"OBJR");
    match key {
        b"Obj" => typed || dict.has(b"Pg"),
        b"Stm" => dict.has(b"MCID"),
        _ => false,
    }
}

impl<'a> Reach<'a> {
    /// Everything from the trailer.
    pub fn all(&self) -> HashSet<ObjectId> {
        let trailer = self.doc.trailer.iter().map(|(_, value)| value);
        self.from(trailer)
    }

    pub fn from(&self, roots: impl IntoIterator<Item = &'a Object>) -> HashSet<ObjectId> {
        let mut seen = HashSet::new();
        let mut found = HashSet::new();
        let mut waiting: Vec<(&Object, Role)> =
            roots.into_iter().map(|o| (o, Role::Plain)).collect();
        while let Some((object, role)) = waiting.pop() {
            match object {
                Object::Reference(id) => {
                    if !self.skip.contains(id) && seen.insert((*id, role)) {
                        found.insert(*id);
                        waiting.extend(self.doc.objects.get(id).map(|o| (o, role)));
                    }
                }
                Object::Array(list) => waiting.extend(list.iter().map(|o| (o, Role::Plain))),
                Object::Dictionary(dict) => self.dictionary(dict, role, &mut waiting),
                Object::Stream(stream) => self.dictionary(&stream.dict, role, &mut waiting),
                _ => {}
            }
        }
        found
    }

    fn dictionary(&self, dict: &'a Dictionary, role: Role, waiting: &mut Vec<(&'a Object, Role)>) {
        // An action that switches layers does not use them.
        let switches = dict.get(b"S").and_then(Object::as_name).ok() == Some(b"SetOCGState");
        for (key, value) in dict {
            let next = match role {
                Role::Plain => match &key[..] {
                    b"Resources" => Role::Resources(false),
                    b"DR" => Role::Resources(true),
                    // Data of other programs may hold all of the page once more.
                    b"PieceInfo" => continue,
                    b"OCProperties" if !self.list => continue,
                    b"State" if switches => continue,
                    key if describes(dict, key) => continue,
                    _ => Role::Plain,
                },
                Role::Resources(form) => match KINDS.iter().find(|k| k.as_bytes() == &key[..]) {
                    Some(kind) => Role::Kind(kind, form),
                    None => Role::Plain,
                },
                Role::Kind(kind, form) => {
                    if let Ok(id) = value.as_reference() {
                        let font = form && kind == "Font" && !self.is_drawn(id);
                        if !font && !(self.used)(kind, id) {
                            continue;
                        }
                    }
                    Role::Plain
                }
            };
            waiting.push((value, next));
        }
    }

    /// A font whose glyphs are drawings.
    fn is_drawn(&self, font: ObjectId) -> bool {
        let dict = self.doc.get_dictionary(font);
        dict.is_ok_and(|dict| get(self.doc, dict, b"CharProcs").is_some())
    }
}
