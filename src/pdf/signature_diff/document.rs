//! The catalog, the document information and the XMP metadata.

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::super::signature::value;
use super::roles::Role;
use super::{ChangeKind, Compare, Side, differing_keys};

/// What programs note about themselves when they save.
const SAVE_NOTES: [&str; 3] = ["ModDate", "Producer", "Creator"];

/// What the trailer says about the document information.
enum Info<'a> {
    None,
    Object(ObjectId, &'a Dictionary),
    /// Not a dictionary of its own, missing, or used by something else as well.
    Odd,
}

fn info_of(side: Side<'_>) -> Info<'_> {
    let id = match side.doc.trailer.get(b"Info") {
        Err(_) | Ok(Object::Null) => return Info::None,
        Ok(Object::Reference(id)) => *id,
        Ok(_) => return Info::Odd,
    };
    match side.doc.objects.get(&id) {
        Some(Object::Dictionary(d)) if side.usage.roles(id).only(Role::Info) => Info::Object(id, d),
        _ => Info::Odd,
    }
}

/// The XMP metadata of the catalog, when it is a stream of this kind that nothing else uses.
fn metadata_of(side: Side) -> Option<ObjectId> {
    let id = side.doc.catalog().ok()?.get(b"Metadata").ok()?;
    let id = id.as_reference().ok()?;
    let is = |d: &Dictionary, key: &[u8], name: &[u8]| matches!(d.get(key), Ok(Object::Name(n)) if n == name);
    let Some(Object::Stream(s)) = side.doc.objects.get(&id) else {
        return None;
    };
    (is(&s.dict, b"Type", b"Metadata")
        && is(&s.dict, b"Subtype", b"XML")
        && side.usage.roles(id).only(Role::Metadata))
    .then_some(id)
}

impl<'a> Compare<'a> {
    fn sides(&self) -> [Side<'a>; 2] {
        let side = |doc: &'a Document, usage| Side { doc, usage };
        [side(self.p, self.pu), side(self.f, self.fu)]
    }

    /// Whether the trailer of the file names this object as the document information.
    pub(super) fn information_object(&self, id: ObjectId) -> bool {
        let info = self.f.trailer.get(b"Info");
        info.and_then(Object::as_reference).ok() == Some(id)
    }

    /// The document information: programs write their name and the date into it, or make a new one
    /// for that. A title, an author, ... is a statement about the document and stays `Other`.
    pub(super) fn information(&mut self) {
        let entry = |doc: &'a Document| doc.trailer.get(b"Info").ok();
        let object = |doc: &'a Document| doc.objects.get(&entry(doc)?.as_reference().ok()?);
        if entry(self.p) == entry(self.f) && object(self.p) == object(self.f) {
            return;
        }
        let [p, f] = self.sides();
        let nothing = Dictionary::new();
        let (old, old_id) = match info_of(p) {
            Info::None => (&nothing, None),
            Info::Object(id, d) => (d, Some(id)),
            Info::Odd => {
                self.other(|| "the document information changed".into());
                return;
            }
        };
        let Info::Object(id, new) = info_of(f) else {
            self.other(|| "the document information was removed or replaced".into());
            return;
        };
        if old_id != Some(id) && self.p.objects.contains_key(&id) {
            self.other(|| "the document information was replaced".into());
            return;
        }
        let keys = differing_keys(old, new);
        let note = |key: &String| {
            let known = SAVE_NOTES.contains(&key.as_str())
                || (key == "CreationDate" && !old.has(b"CreationDate"));
            let text = value(self.f, new, key.as_bytes());
            known && (text.is_none() || matches!(text, Some(Object::String(..))))
        };
        if keys.iter().all(note) {
            self.out.bump(ChangeKind::Metadata, String::new);
        } else {
            self.other(|| format!("the document information changed ({})", keys.join(", ")));
        }
        self.claim_id(id);
    }

    /// Whether the object is the XMP metadata in both revisions.
    pub(super) fn is_metadata(&self, id: ObjectId) -> bool {
        self.sides().into_iter().all(|s| metadata_of(s) == Some(id))
    }

    pub(super) fn catalog_changed(&mut self, old: &'a Object, new: &'a Object) {
        let (Object::Dictionary(old), Object::Dictionary(new)) = (old, new) else {
            self.other(|| "the catalog is not a dictionary".into());
            return;
        };
        for key in differing_keys(old, new) {
            match key.as_str() {
                "AcroForm" => self.form_replaced(old, new),
                "DSS" => {
                    if let Ok(store) = new.get(b"DSS") {
                        self.claim(store);
                    }
                    self.out.bump(ChangeKind::Dss, String::new);
                }
                "Version" | "Extensions" => self.out.bump(ChangeKind::Dss, String::new),
                "Metadata" => {
                    let id = metadata_of(self.sides()[1]);
                    match id.filter(|id| !self.p.objects.contains_key(id)) {
                        Some(id) => {
                            self.claim_id(id);
                            self.out.bump(ChangeKind::Metadata, String::new);
                        }
                        None => self.other(|| "the catalog entry /Metadata changed".into()),
                    }
                }
                other => self.other(|| format!("the catalog entry /{other} changed")),
            }
        }
    }
}
