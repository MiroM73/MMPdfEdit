//! Signing a document (#110), the pure core: the update that holds the signature, and the sealing
//! of it. No certificate is seen here; a `Signer` makes the CMS from the two ranges of the file.
//!
//! The way: `prepare` writes an incremental update with the signature dictionary, a field with its
//! widget and the form entries, where `/ByteRange` holds ten-digit sentinels and `/Contents` a gap
//! of zeros; `seal` sets the real range at the same width (the range is part of the signed bytes),
//! hashes through the signer and puts the CMS into the gap. The update ends the file: nothing is
//! written after it, so the second range reaches the last byte.
//!
//! An encrypted file (#186) is read with its password; lopdf encrypts every string and stream of the
//! update with the key of the file, all but `/Contents` of the signature. What its permissions allow
//! is asked first (`sign_rights.rs`).
//!
//! Fail closed: a damaged or certified file, an encryption that is not understood, a field with
//! `/SV`, a field an earlier signature locks (#188, `field_lock.rs`) and a CMS that does not fit are
//! errors; nothing is cut or guessed.
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::time::SystemTime;

use lopdf::{Dictionary, IncrementalDocument, Object, ObjectId, dictionary};

use super::EditError;
use super::sign_look::{self, Look};
use super::sign_rights::{self, Forbidden, SignRights};
use super::sign_source::{check_decrypted, lock_objects};
use super::write::{pdf_date, utf16};
use crate::pdf::annot::Rotation;
use crate::pdf::edit_parse::{page_geometry, rectangle};
use crate::pdf::field_lock::{self, Blocked, DocumentLocks, Restriction};
use crate::pdf::signature::{Content, scan_document};
use crate::pdf::signature_diff::Source;
use crate::pdf::text::TextRect;
use crate::timestamp::StampError;

/// The sub-filter of what is written: PAdES baseline B-B (`ETSI.CAdES.detached`).
pub const SUB_FILTER: &str = "ETSI.CAdES.detached";

/// The width of the three numbers of `/ByteRange` once they are set.
const WIDTH: usize = 10;
/// What stands in the range until it is known. Ten digits, so the real numbers fit in the same place.
const SENTINELS: [i64; 3] = [1_000_000_001, 1_000_000_002, 1_000_000_003];

/// Why a document is not signed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignError {
    /// The file is encrypted and the password is missing or wrong.
    Password,
    /// The file is encrypted in a way that is not understood for certain.
    Encryption,
    /// The permissions of the file do not allow it, and the password is not the owner's.
    Forbidden(Forbidden),
    /// The file is damaged (its cross-reference table was rebuilt).
    Damaged,
    Unreadable(String),
    /// The document is certified so that nothing may be added (`/P 1`).
    Certified,
    /// A certification is only possible as the first signature.
    CertifyNotFirst,
    /// The page does not exist.
    NoSuchPage,
    /// The object is not a signature field of this document.
    NoSuchField,
    /// The field has a value already.
    FieldSigned,
    /// The field has seed values (`/SV`), which would have to be honoured, a `/Lock` that is not
    /// understood or that a node above it has, or it is read-only.
    FieldConstraints,
    /// An earlier signature forbids it (`/Lock`, FieldMDP).
    Locked(Blocked),
    /// Programs disagree on what the pages of the file are, so a signature could land elsewhere.
    PageTree,
    /// The CMS does not fit the space that was reserved.
    TooSmall {
        needed: usize,
        reserved: usize,
    },
    /// The file is too large for the width of the range.
    TooLarge,
    /// The update cannot be written or found again.
    Write(String),
    /// The signer failed (no key, an error of the system).
    Signer(String),
    /// The time stamp that was asked for could not be had (#173).
    TimeStamp(StampError),
    /// The user cancelled the PIN prompt.
    Cancelled,
}

impl From<StampError> for SignError {
    fn from(e: StampError) -> Self {
        Self::TimeStamp(e)
    }
}

impl From<EditError> for SignError {
    fn from(e: EditError) -> Self {
        match e {
            EditError::Encrypted | EditError::WrongPassword => Self::Password,
            EditError::Undecrypted => Self::Encryption,
            EditError::Damaged => Self::Damaged,
            e => Self::Unreadable(format!("{e:?}")),
        }
    }
}

/// Makes the CMS of the two ranges that `/ByteRange` names.
pub trait Signer {
    /// The most bytes of CMS it will return.
    fn reserve(&self) -> usize;
    fn sign(&self, ranges: [&[u8]; 2]) -> Result<Vec<u8>, SignError>;
}

/// Where the signature goes.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// A new field on a page (0-based); the rectangle is as the page is shown (points from the
    /// top left corner of the visible page, y down). `None` is an invisible signature.
    New { page: usize, rect: Option<TextRect> },
    /// An empty signature field of the document.
    Field(ObjectId),
}

#[derive(Clone, Debug)]
pub struct SignSpec {
    pub target: Target,
    pub name: String,
    pub reason: String,
    pub location: String,
    pub contact: String,
    /// `/M`; the look of the signature shows the same instant.
    pub time: SystemTime,
    /// Certify the document (DocMDP `/P` 1, 2 or 3); only as the first signature.
    pub certify: Option<u8>,
    /// The look of a visible signature.
    pub look: Option<Look>,
}

/// A signature field of the document that may be signed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmptyField {
    pub id: ObjectId,
    /// Qualified name (`parent.child`).
    pub name: String,
    pub page: Option<usize>,
    /// Why a signature in this field would not be seen; it can be signed all the same.
    pub unseen: Option<Unseen>,
    /// An earlier signature locks it: it cannot be signed.
    pub locked: Option<Blocked>,
    /// What its own `/Lock` locks once it is signed.
    pub lock: Restriction,
}

/// Why nothing of a signature field shows (#190).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unseen {
    /// No page lists the widget in its `/Annots`.
    NoPage,
    /// The widget's `/F` has Hidden or NoView.
    Hidden,
    /// `/Rect` is missing or has no width or height, so no look is made.
    NoSize,
}

/// What keeps the widget `dict`, listed on `page`, from being seen. The Print flag is no reason.
pub(super) fn unseen(
    doc: &lopdf::Document,
    dict: &Dictionary,
    page: Option<usize>,
) -> Option<Unseen> {
    const HIDDEN: i64 = 2;
    const NO_VIEW: i64 = 32;
    if page.is_none() {
        return Some(Unseen::NoPage);
    }
    let flags = dict
        .get(b"F")
        .and_then(|f| doc.dereference(f))
        .and_then(|(_, f)| f.as_i64())
        .unwrap_or(0);
    if flags & (HIDDEN | NO_VIEW) != 0 {
        return Some(Unseen::Hidden);
    }
    let sized = dict
        .get(b"Rect")
        .ok()
        .and_then(|r| rectangle(doc, r))
        .is_some_and(|r| (r.x1 - r.x0).abs() > 0.0 && (r.y1 - r.y0).abs() > 0.0);
    (!sized).then_some(Unseen::NoSize)
}

/// The file with the placeholders, and where they are.
#[derive(Debug)]
pub struct Prepared {
    pub bytes: Vec<u8>,
    /// The gap of `/Contents` with its `<` and `>`.
    pub gap: Range<usize>,
    /// The three numbers of `/ByteRange`.
    range: [Range<usize>; 3],
}

fn text(s: &str) -> Object {
    if s.is_ascii() {
        Object::string_literal(s)
    } else {
        utf16(s)
    }
}

fn refuse<T>(e: impl std::fmt::Display) -> Result<T, SignError> {
    Err(SignError::Unreadable(e.to_string()))
}

/// All fields with their qualified names (`parent.child`), bounded, a cycle cut.
pub(super) fn fields(doc: &lopdf::Document) -> Vec<(Option<ObjectId>, String)> {
    fn walk(
        doc: &lopdf::Document,
        object: &Object,
        prefix: &str,
        seen: &mut HashSet<ObjectId>,
        out: &mut Vec<(Option<ObjectId>, String)>,
        depth: usize,
    ) {
        if depth > 32 || out.len() > 100_000 {
            return;
        }
        if let Ok(id) = object.as_reference()
            && !seen.insert(id)
        {
            return;
        }
        let Ok((_, Object::Dictionary(d))) = doc.dereference(object) else {
            return;
        };
        let mut name = prefix.to_owned();
        if let Ok(Object::String(t, _)) = d.get(b"T").and_then(|t| doc.dereference(t).map(|r| r.1))
        {
            if !name.is_empty() {
                name.push('.');
            }
            // Decoded as `signature::field_tree` does it.
            name.push_str(&super::label_text(t));
            out.push((object.as_reference().ok(), name.clone()));
        }
        if let Ok(Object::Array(kids)) =
            d.get(b"Kids").and_then(|k| doc.dereference(k).map(|r| r.1))
        {
            for kid in kids {
                walk(doc, kid, &name, seen, out, depth + 1);
            }
        }
    }
    let mut out = Vec::new();
    let top = catalog(doc)
        .and_then(|c| c.get(b"AcroForm").ok())
        .and_then(|a| match doc.dereference(a) {
            Ok((_, Object::Dictionary(d))) => d.get(b"Fields").ok(),
            _ => None,
        })
        .and_then(|f| doc.dereference(f).ok())
        .and_then(|(_, f)| f.as_array().ok());
    let mut seen = HashSet::new();
    for field in top.into_iter().flatten() {
        walk(doc, field, "", &mut seen, &mut out, 0);
    }
    out
}

pub(super) fn catalog(doc: &lopdf::Document) -> Option<&Dictionary> {
    let root = doc.trailer.get(b"Root").ok()?.as_reference().ok()?;
    doc.get_dictionary(root).ok()
}

/// The array behind a value: its object (when indirect) and its items.
fn array_of(doc: &lopdf::Document, object: &Object) -> Option<(Option<ObjectId>, Vec<Object>)> {
    match object {
        Object::Array(a) => Some((None, a.clone())),
        Object::Reference(id) => match doc.get_object(*id).ok()? {
            Object::Array(a) => Some((Some(*id), a.clone())),
            _ => None,
        },
        _ => None,
    }
}

/// A unique `/T` for a new field, one that no signature locks.
fn free_name(doc: &lopdf::Document, locks: &DocumentLocks) -> String {
    let taken: HashSet<String> = fields(doc).into_iter().map(|f| f.1).collect();
    (1..)
        .map(|n| format!("Signature{n}"))
        .find(|n| !taken.contains(n) && locks.allows_name(n))
        .unwrap_or_default()
}

/// The type of a field (`/FT`), which may be inherited from a parent.
pub(super) fn field_type(doc: &lopdf::Document, dict: &Dictionary) -> Option<Vec<u8>> {
    let mut at = Some(dict);
    for _ in 0..16 {
        let d = at?;
        // (The name may be an object of its own.)
        if let Ok(ft) = d.get(b"FT")
            && let Ok((_, Object::Name(n))) = doc.dereference(ft)
        {
            return Some(n.clone());
        }
        at = d
            .get(b"Parent")
            .ok()
            .and_then(|p| p.as_reference().ok())
            .and_then(|p| doc.get_dictionary(p).ok());
    }
    None
}

/// Checks that an existing field may be signed: an empty signature field whose only rule is a `/Lock`
/// of its own that is understood. Removing an empty field (#187) takes none with a `/Lock`
/// (`own_lock` false).
fn check_field(source: &Source, id: ObjectId, own_lock: bool) -> Result<Dictionary, SignError> {
    let doc = source.doc;
    let dict = doc.get_dictionary(id).map_err(|_| SignError::NoSuchField)?;
    let kind = field_type(doc, dict);
    if kind.as_deref() != Some(b"Sig")
        || dict.get(b"Subtype").ok().and_then(|s| s.as_name().ok()) != Some(b"Widget".as_slice())
    {
        return Err(SignError::NoSuchField);
    }
    let mut flags = None;
    let mut at = Some(dict);
    for depth in 0..16 {
        let Some(d) = at else { break };
        if d.get(b"V").is_ok_and(|v| !v.is_null()) {
            return Err(SignError::FieldSigned);
        }
        if d.has(b"SV") || (d.has(b"Lock") && !(own_lock && depth == 0)) {
            return Err(SignError::FieldConstraints);
        }
        flags = flags.or_else(|| d.get(b"Ff").and_then(Object::as_i64).ok());
        at = d
            .get(b"Parent")
            .ok()
            .and_then(|p| p.as_reference().ok())
            .and_then(|p| doc.get_dictionary(p).ok());
    }
    if !field_lock::own_lock_is_clear(source, id, dict) {
        return Err(SignError::FieldConstraints);
    }
    if dict.has(b"Kids") || flags.unwrap_or(0) & 1 != 0 {
        return Err(SignError::FieldConstraints);
    }
    Ok(dict.clone())
}

/// The page (0-based) of every annotation: the first page whose `/Annots` lists it. Built once,
/// an array shared by pages is read once.
fn annotation_pages(doc: &lopdf::Document) -> HashMap<ObjectId, usize> {
    let mut map = HashMap::new();
    let mut read = HashSet::new();
    for (number, page) in doc.get_pages() {
        let Ok(annots) = doc.get_dictionary(page).and_then(|p| p.get(b"Annots")) else {
            continue;
        };
        if let Ok(id) = annots.as_reference()
            && !read.insert(id)
        {
            continue;
        }
        let Ok((_, Object::Array(list))) = doc.dereference(annots) else {
            continue;
        };
        for id in list.iter().filter_map(|a| a.as_reference().ok()) {
            map.entry(id).or_insert(number as usize - 1);
        }
    }
    map
}

/// The pages as PDFium walks the tree: a node with `/Kids` is a branch whatever its `/Type`.
fn pages_by_kids(doc: &lopdf::Document) -> Option<Vec<ObjectId>> {
    let root = catalog(doc)?.get(b"Pages").ok()?.as_reference().ok()?;
    let (mut out, mut seen) = (Vec::new(), HashSet::new());
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            return None;
        }
        let node = doc.get_dictionary(id).ok()?;
        match node.get(b"Kids") {
            Ok(kids) => {
                let (_, Object::Array(kids)) = doc.dereference(kids).ok()? else {
                    return None;
                };
                for kid in kids.iter().rev() {
                    stack.push(kid.as_reference().ok()?);
                }
            }
            Err(_) => out.push(id),
        }
    }
    Some(out)
}

/// The empty signature fields of a document that may be signed (see [`prepare`]).
#[cfg(test)]
pub fn empty_fields(bytes: &[u8]) -> Result<Vec<EmptyField>, SignError> {
    Ok(places(bytes, None)?.fields)
}

/// Where a document can be signed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Places {
    /// The empty fields, also those an earlier signature locks (they say so).
    pub fields: Vec<EmptyField>,
    /// Why no new field can be added.
    pub new_locked: Option<Blocked>,
    /// What the permissions of the document allow.
    pub rights: SignRights,
}

pub fn places(bytes: &[u8], password: Option<&str>) -> Result<Places, SignError> {
    let (doc, _, rights) = sign_rights::open(bytes, password)?;
    let source = Source::new(&doc, bytes);
    let locks = DocumentLocks::read_from(&source);
    let mut fields = empty_fields_in(&source, true);
    for field in &mut fields {
        let dict = doc.get_dictionary(field.id).or_else(refuse)?;
        field.locked = locks.field(Some(field.id), dict);
        field.lock = field_lock::own_lock(&doc, dict);
    }
    Ok(Places {
        fields,
        new_locked: locks.new_field(),
        rights,
    })
}

/// The empty signature fields of a document that was read already; `own_lock`: also those with a
/// `/Lock` (see [`check_field`]).
pub(super) fn empty_fields_in(source: &Source, own_lock: bool) -> Vec<EmptyField> {
    let doc = source.doc;
    let pages = annotation_pages(doc);
    fields(doc)
        .into_iter()
        .filter_map(|(id, name)| {
            let id = id?;
            let dict = check_field(source, id, own_lock).ok()?;
            let page = pages.get(&id).copied();
            Some(EmptyField {
                id,
                name,
                page,
                unseen: unseen(doc, &dict, page),
                locked: None,
                lock: Restriction::default(),
            })
        })
        .collect()
}

/// Builds the update that holds the signature; the CMS is not there yet.
/// `password` opens an encrypted file; `reserve` is the most bytes of CMS that will be put in.
pub fn prepare(
    bytes: &[u8],
    password: Option<&str>,
    spec: &SignSpec,
    reserve: usize,
) -> Result<Prepared, SignError> {
    if !(1..=3).contains(&spec.certify.unwrap_or(1)) || reserve == 0 {
        return Err(SignError::Write("a bad request".into()));
    }
    let (doc, damaged, rights) = sign_rights::open(bytes, password)?;
    if damaged {
        return Err(SignError::Damaged);
    }
    let existing = matches!(spec.target, Target::Field(_));
    if let Some(forbidden) = rights.refuse(existing, spec.certify.is_some()) {
        return Err(SignError::Forbidden(forbidden));
    }
    let scan = scan_document(&doc, bytes, false);
    if scan.doc_mdp == Some(1) {
        return Err(SignError::Certified);
    }
    // What the earlier signatures forbid (#188).
    let source = Source::new(&doc, bytes);
    let locks = DocumentLocks::read_from(&source);
    let existing = match &spec.target {
        Target::New { .. } => match locks.new_field() {
            Some(blocked) => return Err(SignError::Locked(blocked)),
            None => None,
        },
        Target::Field(id) => {
            let field = check_field(&source, *id, true)?;
            match locks.field(Some(*id), &field) {
                Some(blocked) => return Err(SignError::Locked(blocked)),
                None => Some(field),
            }
        }
    };
    if spec.certify.is_some()
        && (scan.doc_mdp.is_some() || scan.entries.iter().any(|e| e.content != Content::Unsigned))
    {
        return Err(SignError::CertifyNotFirst);
    }
    let root_id = doc
        .trailer
        .get(b"Root")
        .ok()
        .and_then(|r| r.as_reference().ok())
        .ok_or_else(|| SignError::Unreadable("no catalog".into()))?;
    let mut catalog = doc.get_dictionary(root_id).or_else(refuse)?.clone();

    let mut update = lopdf::Document::new_from_prev(&doc);
    update.trailer.remove(b"XRefStm");
    let sig_id = update.new_object_id();

    // The signature dictionary.
    let mut sig = dictionary! {
        "Type" => "Sig",
        "Filter" => "Adobe.PPKLite",
        "SubFilter" => SUB_FILTER,
        "ByteRange" => vec![
            Object::Integer(0),
            Object::Integer(SENTINELS[0]),
            Object::Integer(SENTINELS[1]),
            Object::Integer(SENTINELS[2]),
        ],
        "Contents" => Object::String(vec![0; reserve], lopdf::StringFormat::Hexadecimal),
        "M" => Object::string_literal(pdf_date(spec.time)),
    };
    for (key, value) in [
        ("Name", &spec.name),
        ("Reason", &spec.reason),
        ("Location", &spec.location),
        ("ContactInfo", &spec.contact),
    ] {
        if !value.is_empty() {
            sig.set(key, text(value));
        }
    }
    let mut references = Vec::new();
    if let Some(p) = spec.certify {
        let params = dictionary! { "Type" => "TransformParams", "P" => i64::from(p), "V" => "1.2" };
        references.push(Object::Dictionary(dictionary! {
            "Type" => "SigRef",
            "TransformMethod" => "DocMDP",
            "TransformParams" => params,
            "DigestMethod" => "SHA256",
        }));
    }
    // What the field locks is said by the signature too. (`/P` of the lock stays in the field only.)
    if let Some(field) = &existing {
        let reference = field_lock::reference(&doc, field, root_id)
            .map_err(|()| SignError::FieldConstraints)?;
        references.extend(reference.map(Object::Dictionary));
    }
    if !references.is_empty() {
        sig.set("Reference", references);
    }
    update.set_object(sig_id, sig);

    // The field and where the form lists it.
    let mut new_field = None;
    // The objects of the file whose content is copied into others.
    let mut copied = Vec::new();
    if let Some(field) = &existing {
        copied.extend(lock_objects(&doc, field));
    }
    match &spec.target {
        Target::New { page, rect } => {
            let listed: Vec<ObjectId> = doc.get_pages().into_values().collect();
            if pages_by_kids(&doc).as_ref() != Some(&listed) {
                return Err(SignError::PageTree);
            }
            let page_id = *listed.get(*page).ok_or(SignError::NoSuchPage)?;
            let mut page_dict = doc.get_dictionary(page_id).or_else(refuse)?.clone();
            let geometry = page_geometry(&doc, &page_dict);
            let user = rect.map_or([0.0; 4], |r| {
                let u = geometry.rect_to_user(r);
                [u.x0, u.y0, u.x1, u.y1]
            });
            let mut widget = dictionary! {
                "Type" => "Annot",
                "Subtype" => "Widget",
                "FT" => "Sig",
                "T" => text(&free_name(&doc, &locks)),
                "Rect" => user.iter().map(|&v| Object::from(v)).collect::<Vec<_>>(),
                "F" => 132,
                "P" => page_id,
                "V" => sig_id,
            };
            if let (Some(r), Some(look)) = (rect, &spec.look) {
                let size = ((r.x1 - r.x0).abs(), (r.y1 - r.y0).abs());
                let form = sign_look::form(&mut update, look, size, geometry.rotate)?;
                widget.set("AP", dictionary! { "N" => form });
            }
            let field_id = update.add_object(widget);
            new_field = Some(field_id);
            // The page lists the widget.
            match page_dict.get(b"Annots").ok() {
                None => page_dict.set("Annots", vec![Object::Reference(field_id)]),
                Some(annots) => {
                    let (id, mut list) = array_of(&doc, annots)
                        .ok_or_else(|| SignError::Unreadable("/Annots is not an array".into()))?;
                    copied.extend(id);
                    list.push(Object::Reference(field_id));
                    page_dict.set("Annots", list);
                }
            }
            update.set_object(page_id, page_dict);
        }
        Target::Field(id) => {
            let mut field = existing.ok_or(SignError::NoSuchField)?;
            field.set("V", sig_id);
            let rect = field.get(b"Rect").ok().and_then(|r| rectangle(&doc, r));
            if let (Some(r), Some(look)) = (rect, &spec.look) {
                let (mut w, mut h) = ((r.x1 - r.x0).abs(), (r.y1 - r.y0).abs());
                let rotate = annotation_pages(&doc)
                    .get(id)
                    .and_then(|&n| doc.get_pages().get(&(n as u32 + 1)).copied())
                    .and_then(|p| doc.get_dictionary(p).ok())
                    .map_or(Rotation::None, |p| page_geometry(&doc, p).rotate);
                if matches!(rotate, Rotation::Quarter | Rotation::ThreeQuarters) {
                    std::mem::swap(&mut w, &mut h);
                }
                // A field of no size stays invisible.
                if w > 0.0 && h > 0.0 {
                    let form = sign_look::form(&mut update, look, (w, h), rotate)?;
                    field.set("AP", dictionary! { "N" => form });
                }
            }
            update.set_object(*id, field);
        }
    }

    // The form: `/Fields` and `/SigFlags` (signatures exist, only appending is safe).
    let mut form = match catalog.get(b"AcroForm").ok() {
        None => (None, dictionary! { "Fields" => Vec::<Object>::new() }),
        Some(Object::Reference(id)) => {
            (Some(*id), doc.get_dictionary(*id).or_else(refuse)?.clone())
        }
        Some(Object::Dictionary(d)) => (None, d.clone()),
        Some(_) => return refuse("/AcroForm is not a dictionary"),
    };
    let flags = form
        .1
        .get(b"SigFlags")
        .and_then(|f| f.as_i64())
        .unwrap_or(0);
    form.1.set("SigFlags", flags | 3);
    // `/NeedAppearances` is left as the file has it (#190): without it other fields that have no
    // appearance of their own could turn blank, and it would be one more change after the
    // earlier signatures.
    if let Some(field) = new_field {
        match form.1.get(b"Fields").ok() {
            None => form.1.set("Fields", vec![Object::Reference(field)]),
            Some(fields) => {
                let (id, mut list) = array_of(&doc, fields)
                    .ok_or_else(|| SignError::Unreadable("/Fields is not an array".into()))?;
                list.push(Object::Reference(field));
                match id {
                    Some(id) => update.set_object(id, Object::Array(list)),
                    None => form.1.set("Fields", list),
                }
            }
        }
    }
    match form.0 {
        Some(id) => update.set_object(id, form.1),
        None => catalog.set("AcroForm", form.1),
    }
    if spec.certify.is_some() {
        let mut perms = match catalog.get(b"Perms").ok() {
            None => Dictionary::new(),
            Some(Object::Dictionary(d)) => d.clone(),
            Some(Object::Reference(id)) => {
                copied.push(*id);
                doc.get_dictionary(*id).or_else(refuse)?.clone()
            }
            Some(_) => return refuse("/Perms is not a dictionary"),
        };
        perms.set("DocMDP", sig_id);
        catalog.set("Perms", perms);
    }
    update.set_object(root_id, catalog);

    // Nothing that is still encrypted is encrypted again.
    copied.extend(update.objects.keys());
    check_decrypted(bytes, &doc, copied)?;
    // The dictionary that says how the file is encrypted stays the one of the file.
    let encrypt = doc.encryption_state.as_ref();
    if let Some(id) = encrypt.and_then(|s| s.encrypt_object_id())
        && update.objects.keys().any(|k| k.0 == id.0)
    {
        return Err(SignError::Write("/Encrypt would be replaced".into()));
    }

    // Written on the file; the update starts where the file ends.
    let update_at = bytes.len();
    let mut inc = IncrementalDocument::create_from(bytes.to_vec(), doc);
    inc.new_document = update;
    let mut out = Vec::with_capacity(bytes.len() + reserve * 2 + 4096);
    inc.save_to(&mut out)
        .map_err(|e| SignError::Write(e.to_string()))?;
    if !out.starts_with(bytes) {
        return Err(SignError::Write("the file was not kept as it was".into()));
    }
    locate(out, update_at, reserve)
}

/// Finds the placeholders in the update (and only there), each exactly once.
fn locate(bytes: Vec<u8>, update_at: usize, reserve: usize) -> Result<Prepared, SignError> {
    let tail = &bytes[update_at..];
    let once = |needle: &[u8]| -> Result<usize, SignError> {
        let mut found = tail
            .windows(needle.len())
            .enumerate()
            .filter(|(_, w)| *w == needle)
            .map(|(i, _)| i);
        match (found.next(), found.next()) {
            (Some(at), None) => Ok(update_at + at),
            _ => Err(SignError::Write("a placeholder is not there once".into())),
        }
    };
    let mut gap = Vec::with_capacity(reserve * 2 + 2);
    gap.push(b'<');
    gap.resize(reserve * 2 + 1, b'0');
    gap.push(b'>');
    let gap_at = once(&gap)?;
    let mut range = [0..0, 0..0, 0..0];
    for (slot, n) in range.iter_mut().zip(SENTINELS) {
        let at = once(n.to_string().as_bytes())?;
        *slot = at..at + WIDTH;
    }
    Ok(Prepared {
        gap: gap_at..gap_at + gap.len(),
        range,
        bytes,
    })
}

/// Sets the range, signs and puts the CMS into the gap.
pub fn seal(prepared: Prepared, signer: &dyn Signer) -> Result<Vec<u8>, SignError> {
    let Prepared {
        mut bytes,
        gap,
        range,
    } = prepared;
    let len = bytes.len();
    if len >= 10usize.pow(WIDTH as u32) {
        return Err(SignError::TooLarge);
    }
    // The range covers everything but the gap.
    for (slot, value) in range.iter().zip([gap.start, gap.end, len - gap.end]) {
        let digits = format!("{value:<WIDTH$}");
        bytes[slot.clone()].copy_from_slice(digits.as_bytes());
    }
    let cms = signer.sign([&bytes[..gap.start], &bytes[gap.end..]])?;
    let room = (gap.len() - 2) / 2;
    if cms.is_empty() || cms.len() > room {
        return Err(SignError::TooSmall {
            needed: cms.len(),
            reserved: room,
        });
    }
    for (i, byte) in cms.iter().enumerate() {
        let at = gap.start + 1 + 2 * i;
        bytes[at..at + 2].copy_from_slice(format!("{byte:02X}").as_bytes());
    }
    Ok(bytes)
}
