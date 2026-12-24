//! What every object of a revision is (#173): one walk from the trailer gives each object a role for
//! each kind of place it is named from. A change is excused only for an object whose roles, in both
//! revisions together, are exactly those the change is about; an object with a second role (a comment
//! that is a script as well, a catalog that is a list of pictures) is never excused.
//!
//! The walk goes on from an object once for each of its roles, so what lies behind a container that
//! is something else too has the other role as well, and the work is bounded by the number of roles
//! times the size of the file. Places that are not known give [`Role::Content`], which excuses
//! nothing. References are followed by the number of the object, as readers do.

use std::collections::{HashMap, HashSet};

use lopdf::xref::XrefEntry;
use lopdf::{Dictionary, Document, Object, ObjectId};

use super::strict::Plain;
use super::usage::numbered;
use super::work::Work;

/// How often the work is written down.
const STEPS: usize = 1000;

/// The kind of place an object is named from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(super) enum Role {
    Catalog,
    Info,
    /// A node of the page tree above the pages.
    PageTree,
    Page,
    /// `/Annots` of a page.
    AnnotList,
    /// An annotation: listed by a page, `/Popup`, `/IRT`, or `/Parent` of a pop-up.
    Annot,
    Form,
    /// `/Fields` of the form.
    FieldList,
    /// A node of the field tree: listed by the form, `/Kids`, `/Parent`.
    Field,
    /// `/DR` of the form.
    FormResources,
    /// `/Font` and `/Encoding` in there: lists that are compared with one another.
    FormFonts,
    /// Validation data: `/DSS` of the catalog and everything below it.
    Dss,
    /// `/Metadata` of the catalog.
    Metadata,
    /// What fields and annotations are drawn with.
    Look,
    /// Values of fields, among them signatures, and rules of signatures.
    Value,
    /// Anything else an annotation, a field, the information or the metadata refer to.
    Part,
    /// Actions, destinations, outlines, name trees, article threads.
    Nav,
    /// `/Dests` of the catalog: destinations by name, so no key of it has a meaning of its own.
    Dests,
    /// `/Names` of the catalog.
    NameTrees,
    /// The structure tree.
    Struct,
    /// `/PieceInfo` of a page or the catalog: notes of the program that made the file.
    Private,
    /// A list that only names fields or pages: the order of calculation, the fields an action is
    /// about, pages with a name for scripts.
    Names,
    /// Named, but not used by what names it (see [`Walk::entry`]).
    Named,
    /// Page content, resources and everything not listed here.
    Content,
}

/// A set of roles.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(super) struct Roles(u32);

impl Roles {
    pub const fn of(roles: &[Role]) -> Self {
        let (mut bits, mut i) = (0, 0);
        while i < roles.len() {
            bits |= 1 << roles[i] as u32;
            i += 1;
        }
        Self(bits)
    }

    pub fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Whether this is the only role. Being named does not count.
    pub fn only(self, role: Role) -> bool {
        self.used() == Self::of(&[role])
    }

    pub fn has(self, role: Role) -> bool {
        self.0 & (1 << role as u32) != 0
    }

    /// Whether there is a role, and none but these.
    pub fn within(self, allowed: Self) -> bool {
        let used = self.used();
        used.0 != 0 && used.0 & !allowed.0 == 0
    }

    fn used(self) -> Self {
        Self(self.0 & !(1 << Role::Named as u32))
    }

    /// Adds a role; `false` when it is there already.
    fn add(&mut self, role: Role) -> bool {
        let before = self.0;
        self.0 |= 1 << role as u32;
        self.0 != before
    }
}

fn is_name(d: &Dictionary, key: &[u8], names: &[&[u8]]) -> bool {
    matches!(d.get(key), Ok(Object::Name(n)) if names.contains(&n.as_slice()))
}

struct Walk<'a> {
    doc: &'a Document,
    root: Option<u32>,
    pages: HashSet<u32>,
    roles: HashMap<u32, Roles>,
    open: Vec<(&'a Object, Role)>,
    work: &'a mut Work,
}

/// The roles of all objects the trailer leads to, by number.
pub(super) fn roles_of(
    doc: &Document,
    pages: &HashSet<ObjectId>,
    work: &mut Work,
) -> Plain<HashMap<u32, Roles>> {
    let root = doc.trailer.get(b"Root").and_then(Object::as_reference).ok();
    let mut walk = Walk {
        doc,
        root: root.map(|id| id.0),
        pages: pages.iter().map(|id| id.0).collect(),
        roles: HashMap::new(),
        open: Vec::new(),
        work,
    };
    for (key, value) in doc.trailer.iter() {
        let role = match key.as_slice() {
            b"Root" => Role::Catalog,
            b"Info" => Role::Info,
            _ => Role::Content,
        };
        walk.open.push((value, role));
    }
    // The object streams in use are read with what their dictionaries refer to.
    let containers: HashSet<u32> = doc
        .reference_table
        .entries
        .values()
        .filter_map(|entry| match entry {
            XrefEntry::Compressed { container, .. } => Some(*container),
            _ => None,
        })
        .collect();
    for (_, object) in containers.iter().flat_map(|id| numbered(doc, *id)) {
        if let Object::Stream(s) = object {
            let entries = s.dict.iter().filter(|(key, _)| *key != b"Extends");
            walk.open
                .extend(entries.map(|(_, value)| (value, Role::Content)));
        }
    }
    walk.run()?;
    Ok(walk.roles)
}

impl<'a> Walk<'a> {
    fn run(&mut self) -> Plain {
        // Paid while it goes on: an object is read once for each of its roles.
        let mut steps = 0;
        while let Some((object, role)) = self.open.pop() {
            steps += 1;
            if steps % STEPS == 0 {
                self.work.spend(STEPS)?;
            }
            match object {
                Object::Reference(id) => self.reference(id.0, role),
                Object::Array(items) => {
                    for (index, item) in items.iter().enumerate() {
                        let role = self.item(role, index, item);
                        self.open.push((item, role));
                    }
                }
                Object::Dictionary(d) => self.dictionary(d, role),
                // A stream where a dictionary is expected is read as its dictionary.
                Object::Stream(s) => self.dictionary(&s.dict, role),
                _ => {}
            }
        }
        self.work.spend(steps % STEPS)
    }

    fn reference(&mut self, number: u32, role: Role) {
        let first = numbered(self.doc, number).next().map(|(_, object)| object);
        let role = match role {
            Role::PageTree if self.pages.contains(&number) && !has_kids(first) => Role::Page,
            Role::Names if !matches!(first, Some(Object::Array(_))) => Role::Named,
            role => role,
        };
        if self.roles.entry(number).or_default().add(role) && role != Role::Named {
            let objects = numbered(self.doc, number).map(|(_, object)| (object, role));
            self.open.extend(objects);
        }
    }

    fn dictionary(&mut self, d: &'a Dictionary, role: Role) {
        for (key, value) in d.iter() {
            let role = self.entry(role, d, key, value);
            self.open.push((value, role));
        }
    }

    fn is_page(&self, value: &Object) -> bool {
        matches!(value, Object::Reference(id) if self.pages.contains(&id.0))
    }

    fn is_root(&self, value: &Object) -> bool {
        matches!(value, Object::Reference(id) if self.root == Some(id.0))
    }

    /// The role of an item of an array that has the role `role` itself.
    fn item(&self, role: Role, index: usize, item: &Object) -> Role {
        match role {
            Role::AnnotList => Role::Annot,
            Role::FieldList => Role::Field,
            // (An array is no page, annotation, ...; those of the trees are their `/Kids`.)
            Role::Catalog | Role::Page | Role::Annot | Role::Form => Role::Content,
            Role::FormResources | Role::FormFonts | Role::NameTrees | Role::Dests => Role::Content,
            // A destination names its page: a click goes there, nothing of the page is read for it.
            // An array has no entries by name, so the page cannot be a list of something here.
            Role::Nav if index == 0 && self.is_page(item) => Role::Named,
            role => role,
        }
    }

    /// The role of the value of `key` in a dictionary with the role `role`. All harmless places
    /// ([`Role::Named`]) are here, in [`Self::item`] and in [`Self::reference`] (lists of names).
    fn entry(&self, role: Role, d: &Dictionary, key: &[u8], value: &Object) -> Role {
        match role {
            Role::Catalog => match key {
                b"Pages" => Role::PageTree,
                b"AcroForm" => Role::Form,
                b"DSS" => Role::Dss,
                b"Metadata" => Role::Metadata,
                b"Perms" => Role::Value,
                b"StructTreeRoot" => Role::Struct,
                b"PieceInfo" => Role::Private,
                b"Names" => Role::NameTrees,
                b"Dests" => Role::Dests,
                b"Outlines" | b"OpenAction" | b"AA" | b"Threads" => Role::Nav,
                _ => Role::Content,
            },
            Role::PageTree => match key {
                b"Kids" | b"Parent" => Role::PageTree,
                _ => Role::Content,
            },
            Role::Page => match key {
                b"Parent" => Role::PageTree,
                b"Annots" => Role::AnnotList,
                b"AA" | b"B" => Role::Nav,
                b"PieceInfo" => Role::Private,
                _ => Role::Content,
            },
            Role::Annot | Role::Field => match key {
                b"Popup" | b"IRT" => Role::Annot,
                b"Parent" if role == Role::Annot && is_name(d, b"Subtype", &[b"Popup"]) => {
                    Role::Annot
                }
                b"Parent" | b"Kids" => Role::Field,
                // The page it is on. Readers go by the list of the page and use this one only to
                // find that page.
                b"P" if self.is_page(value) => Role::Named,
                b"AP" | b"MK" => Role::Look,
                b"V" | b"DV" | b"Lock" | b"SV" => Role::Value,
                b"A" | b"AA" | b"PA" | b"Dest" => Role::Nav,
                // Whether it is shown at all.
                b"OC" => Role::Content,
                _ => Role::Part,
            },
            Role::Form => match key {
                b"Fields" => Role::FieldList,
                b"DR" => Role::FormResources,
                b"CO" => Role::Names,
                _ => Role::Content,
            },
            Role::FormResources if matches!(key, b"Font" | b"Encoding") => Role::FormFonts,
            Role::FormResources | Role::FormFonts => Role::Look,
            // What the rule of a signature is about: always the catalog, nothing is read from it.
            Role::Value if key == b"Data" && self.is_root(value) => Role::Named,
            Role::Info | Role::Metadata => Role::Part,
            Role::Nav => match key {
                // The page a part of an article is on.
                b"P" if self.is_page(value) => Role::Named,
                // The fields to send, to empty or to hide: which ones, not what is in them.
                b"Fields" if is_name(d, b"S", &[b"SubmitForm", b"ResetForm"]) => Role::Names,
                b"T" if is_name(d, b"S", &[b"Hide"]) => Role::Names,
                b"SE" | b"SD" => Role::Struct,
                _ => Role::Nav,
            },
            Role::NameTrees if key == b"Pages" => Role::Names,
            Role::NameTrees | Role::Dests => Role::Nav,
            // A node of the name tree of pages.
            Role::Names if matches!(key, b"Names" | b"Kids") => Role::Names,
            Role::Struct => match key {
                // Where in the order of reading an annotation comes, and the page of an element.
                b"Obj" if is_name(d, b"Type", &[b"OBJR"]) => Role::Named,
                b"StmOwn" => Role::Named,
                b"Pg" if self.is_page(value) => Role::Named,
                _ => Role::Struct,
            },
            // Nobody but the program that wrote them reads these notes.
            Role::Private if self.is_page(value) || self.is_root(value) => Role::Named,
            Role::AnnotList | Role::FieldList | Role::Names => Role::Content,
            Role::Dss | Role::Look | Role::Value | Role::Part | Role::Private => role,
            Role::Content | Role::Named => Role::Content,
        }
    }
}

fn has_kids(object: Option<&Object>) -> bool {
    matches!(object, Some(Object::Dictionary(d)) if d.has(b"Kids"))
}
