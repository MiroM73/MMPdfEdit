//! Digital signatures of a PDF file (#109): which signature fields there are and where the signed
//! bytes and the CMS blob are. Pure parsing, no cryptography (that is `sigverify`).
//!
//! The rules are strict because a wrong "valid" is the worst result: the CMS bytes are taken from
//! the **raw file** (the gap of `/ByteRange` must be exactly one hex string), never from the parsed
//! `/Contents`, and everything that does not look exactly right is reported as a structure
//! problem, not repaired.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lopdf::{Dictionary, Document, LoadOptions, Object, ObjectId};

use super::edit::label_text;
use super::field_lock::{DocumentLocks, Restriction};

/// How deep the field tree is followed and how many fields are visited (a damaged file can hold
/// a cycle or millions of kids).
const MAX_DEPTH: usize = 32;
const MAX_NODES: usize = 100_000;
/// The bytes of all full names of the fields of one document together: a long name is part of the
/// name of every field below it.
const MAX_NAMES: usize = 16 << 20;
/// The largest number of pages whose `/Annots` are read to find the page of a signature field.
const MAX_PAGES: usize = 100_000;

/// Where a signature was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// A signature field of the form.
    Field,
    /// Only the `/Perms /DocMDP` entry of the catalog names it (a certification without a field).
    Perms,
}

/// The two ranges of the file a signature covers: `0..gap_start` and `gap_end..end`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Covered {
    pub gap_start: usize,
    pub gap_end: usize,
    /// The end of the second range (`b + c` of the byte range).
    pub end: usize,
}

/// A byte range and the CMS blob out of its gap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Located {
    pub covered: Covered,
    /// The DER of the CMS `ContentInfo`, zero padding removed.
    pub der: Vec<u8>,
    /// The signed ranges reach the last byte of the file.
    pub covers_whole_file: bool,
    /// Bytes of the file after the signed range.
    pub bytes_after: usize,
}

/// Why the signature does not have the structure the standard says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Structure {
    NoDictionary,
    NoByteRange,
    /// Not exactly four non-negative integers `[0 a b c]` with `a <= b`.
    ByteRangeMalformed,
    /// A number that does not fit the file (`b + c` past its end, an overflow).
    ByteRangeOutsideFile,
    /// The bytes between the ranges are more (or other) than one hex string.
    GapNotOneHexString,
    NoContents,
    /// `/Contents` and the gap of the byte range hold different bytes.
    ContentsDiffer,
    /// The blob is not a DER sequence that fits the gap, or has other bytes than zeros after it.
    BadBlob,
    /// The signature dictionary is not the same object in the signed revision and in the file.
    NotInSignedRevision,
}

/// A kind of signature this program does not verify.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unsupported {
    /// BER indefinite length in the blob.
    IndefiniteLength,
    /// `adbe.x509.rsa_sha1` and every sub-filter that is not known.
    SubFilter(String),
}

/// What is known of the signed bytes of one signature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Content {
    /// The field has no value.
    Unsigned,
    Invalid(Structure),
    Unsupported(Unsupported),
    /// A well formed signature of a supported sub-filter.
    Cms(Located),
    /// A well formed document time stamp (`ETSI.RFC3161`, #173): the blob is a time stamp token.
    TimeStamp(Located),
}

/// One signature (or empty signature field) of a document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SigEntry {
    /// The fully qualified name of the field; empty for a signature only named by `/Perms`.
    pub field: String,
    /// 0-based page of the widget, when known.
    pub page: Option<usize>,
    /// The object of the field; `None` for a signature only named by `/Perms`.
    pub field_id: Option<ObjectId>,
    pub origin: Origin,
    /// The object of the signature dictionary, when it is an indirect object.
    pub dict_id: Option<ObjectId>,
    pub filter: String,
    pub sub_filter: String,
    pub name: Option<String>,
    pub reason: Option<String>,
    pub location: Option<String>,
    /// `/M` as written (`D:20250101120000+01'00'`).
    pub date: Option<String>,
    /// `P` of a DocMDP reference of this signature (1, 2, 3).
    pub docmdp: Option<u8>,
    /// The signature is the certification the catalog names in `/Perms /DocMDP`.
    pub certifying: bool,
    /// The fields the signature locks, and `/P` of its `/Lock` (#188), as the whole file says it.
    pub lock: Restriction,
    /// The gap `/ByteRange` names, whether it is one or not.
    pub gap: Option<(usize, usize)>,
    pub content: Content,
}

/// Everything read of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scan {
    pub file_len: usize,
    /// The file is encrypted (the strings read by the parser are decrypted ones; `/Contents` of a
    /// signature is in clear in the file already).
    pub encrypted: bool,
    /// The cross-reference table had to be rebuilt.
    pub damaged: bool,
    pub entries: Vec<SigEntry>,
    /// `P` of the certification (`/Perms /DocMDP`), which holds for the whole document.
    pub doc_mdp: Option<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScanError {
    WrongPassword,
    Unreadable(String),
}

/// A parsed document and whether its cross-reference table was rebuilt.
pub struct Loaded {
    pub doc: Document,
    pub damaged: bool,
}

/// Parses a file (or the prefix of one). Passwords as `edit::load_file` takes them.
pub fn load(bytes: &[u8], password: Option<&str>) -> Result<Loaded, ScanError> {
    if !bytes.starts_with(b"%PDF") {
        return Err(ScanError::Unreadable("no PDF header at the start".into()));
    }
    let options = match password {
        Some(p) => LoadOptions::with_password(p),
        None => LoadOptions::default(),
    };
    let doc = Document::load_mem_with_options(bytes, options).map_err(|e| match e {
        lopdf::Error::InvalidPassword => ScanError::WrongPassword,
        e => ScanError::Unreadable(e.to_string()),
    })?;
    let damaged =
        doc.xref_start == 0 || doc.xref_recovery == Some(lopdf::xref::XrefRecovery::Reconstructed);
    Ok(Loaded { doc, damaged })
}

/// Lists the signatures of a file.
#[cfg(test)]
pub fn scan(bytes: &[u8], password: Option<&str>) -> Result<Scan, ScanError> {
    let Loaded { doc, damaged } = load(bytes, password)?;
    Ok(scan_document(&doc, bytes, damaged))
}

/// The dictionary behind an object, following references.
pub(super) fn dict<'a>(doc: &'a Document, object: &'a Object) -> Option<&'a Dictionary> {
    match doc.dereference(object).ok()?.1 {
        Object::Dictionary(d) => Some(d),
        _ => None,
    }
}

/// The value of a key, references followed.
pub(super) fn value<'a>(doc: &'a Document, d: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    let object = doc.dereference(d.get(key).ok()?).ok()?.1;
    (!object.is_null()).then_some(object)
}

fn name_of(object: &Object) -> Option<String> {
    match object {
        Object::Name(n) => Some(String::from_utf8_lossy(n).into_owned()),
        _ => None,
    }
}

fn text_of(object: &Object) -> Option<String> {
    match object {
        Object::String(s, _) => Some(label_text(s)),
        _ => None,
    }
}

/// A node of the field tree.
#[derive(Clone, Debug)]
pub struct FieldNode {
    pub id: ObjectId,
    /// The node has a name of its own (a field, not just a widget of its parent).
    pub is_field: bool,
    pub parent: Option<ObjectId>,
    /// The full name, shared with the widgets of the field.
    pub name: Arc<str>,
    pub signature_field: bool,
    /// The signature value (own or inherited), a reference or a direct dictionary.
    pub value: Option<Arc<Object>>,
    /// The node that has the value (itself or one above it).
    pub value_holder: Option<ObjectId>,
    pub has_field_kids: bool,
}

/// The field tree of a document.
pub struct FieldTree {
    /// Parents before kids.
    pub nodes: Vec<FieldNode>,
    /// Everything of the tree is in `nodes`: no bound was hit, no node is written directly into an
    /// array or is something else than a dictionary.
    pub complete: bool,
    /// A bound was hit ([`MAX_NODES`], [`MAX_NAMES`], the depth): the file is made to be slow.
    pub cut: bool,
    /// A node is listed twice (or is its own parent): it is in `nodes` once, but its name and what
    /// it inherits are open.
    pub doubled: bool,
}

/// Reads the field tree of `doc`.
pub(super) fn field_tree(doc: &Document) -> FieldTree {
    let mut tree = FieldTree {
        nodes: Vec::new(),
        complete: true,
        cut: false,
        doubled: false,
    };
    let mut names = 0;
    let Ok(catalog) = doc.catalog() else {
        tree.complete = false;
        return tree;
    };
    let Some(form) = value(doc, catalog, b"AcroForm") else {
        // (A reference that leads nowhere is an unreadable form.)
        tree.complete = !catalog.get(b"AcroForm").is_ok_and(|o| !o.is_null());
        return tree;
    };
    let Object::Dictionary(form) = form else {
        tree.complete = false;
        return tree;
    };
    let top = kids_of(doc, form, b"Fields", &mut tree.complete);
    let mut seen = HashSet::new();
    for id in top {
        let above = Above {
            parent: None,
            name: Arc::from(""),
            signature: None,
            value: None,
            depth: 0,
        };
        visit(doc, id, &above, &mut names, &mut seen, &mut tree);
    }
    tree
}

/// The nodes an array of the tree names. An entry that is null or names no object is nothing;
/// anything else that is no reference is a part that is not read.
fn kids_of(doc: &Document, d: &Dictionary, key: &[u8], complete: &mut bool) -> Vec<ObjectId> {
    let items = match value(doc, d, key) {
        Some(Object::Array(items)) => items,
        None if !d.get(key).is_ok_and(|o| !o.is_null()) => return Vec::new(),
        _ => {
            *complete = false;
            return Vec::new();
        }
    };
    let mut ids = Vec::new();
    for item in items {
        match item {
            Object::Reference(id) => ids.push(*id),
            Object::Null => {}
            _ => *complete = false,
        }
    }
    ids
}

/// What a node inherits.
struct Above {
    parent: Option<ObjectId>,
    name: Arc<str>,
    signature: Option<bool>,
    value: Option<(Arc<Object>, ObjectId)>,
    depth: usize,
}

/// Reads a node and what is below it; `names` counts the bytes of the names made so far.
fn visit(
    doc: &Document,
    id: ObjectId,
    above: &Above,
    names: &mut usize,
    seen: &mut HashSet<ObjectId>,
    tree: &mut FieldTree,
) {
    if !seen.insert(id) {
        tree.doubled = true;
        return;
    }
    if above.depth > MAX_DEPTH || tree.nodes.len() >= MAX_NODES || *names > MAX_NAMES {
        tree.complete = false;
        tree.cut = true;
        return;
    }
    let Ok(d) = doc.get_dictionary(id) else {
        let nothing = doc.objects.get(&id).is_none_or(Object::is_null);
        tree.complete &= nothing;
        return;
    };
    let own_name = value(doc, d, b"T").and_then(text_of);
    let is_field = own_name.is_some() || above.parent.is_none();
    let name: Arc<str> = match (own_name, above.name.is_empty()) {
        (None, _) => {
            // One string, but everything that goes over the names goes over it again.
            *names += above.name.len();
            above.name.clone()
        }
        (Some(n), at_top) => {
            let n = if at_top {
                n
            } else {
                format!("{}.{n}", above.name)
            };
            *names += n.len();
            n.into()
        }
    };
    let signature = match value(doc, d, b"FT").and_then(name_of) {
        Some(ft) => Some(ft == "Sig"),
        None => above.signature,
    };
    let own_value = d.get(b"V").ok().filter(|o| !o.is_null());
    let value_here = own_value
        .map(|v| (Arc::new(v.clone()), id))
        .or_else(|| above.value.clone());
    let kids = kids_of(doc, d, b"Kids", &mut tree.complete);
    let has_field_kids = kids.iter().any(|k| {
        doc.get_dictionary(*k)
            .is_ok_and(|kd| value(doc, kd, b"T").is_some())
    });
    tree.nodes.push(FieldNode {
        id,
        is_field,
        parent: above.parent,
        name: name.clone(),
        signature_field: signature == Some(true),
        value: value_here.as_ref().map(|(v, _)| v.clone()),
        value_holder: value_here.as_ref().map(|(_, id)| *id),
        has_field_kids,
    });
    let here = Above {
        parent: Some(id),
        name,
        signature,
        value: value_here,
        depth: above.depth + 1,
    };
    for kid in kids {
        visit(doc, kid, &here, names, seen, tree);
    }
}

/// The 0-based page of every annotation object listed in a `/Annots` array.
pub(super) fn annotation_pages(doc: &Document) -> HashMap<ObjectId, usize> {
    let mut map = HashMap::new();
    let mut lists = HashSet::new();
    for (index, (_, page)) in doc.get_pages().into_iter().enumerate() {
        if index >= MAX_PAGES {
            break;
        }
        let Ok(d) = doc.get_dictionary(page) else {
            continue;
        };
        // A list many pages share says nothing new after the first of them.
        let shared = d.get(b"Annots").and_then(Object::as_reference).ok();
        if shared.is_some_and(|id| !lists.insert(id)) {
            continue;
        }
        if let Some(Object::Array(annots)) = value(doc, d, b"Annots") {
            for annot in annots {
                if let Ok(id) = annot.as_reference() {
                    map.entry(id).or_insert(index);
                }
            }
        }
    }
    map
}

/// `P` of the DocMDP reference of a signature dictionary (default 2 when the entry is missing);
/// `None` when the signature has no DocMDP reference.
pub(super) fn docmdp_of(doc: &Document, sig: &Dictionary) -> Option<u8> {
    let Some(Object::Array(references)) = value(doc, sig, b"Reference") else {
        return None;
    };
    let of = |r| docmdp_level(doc, dict(doc, r)?);
    references.iter().filter_map(of).min()
}

/// The level one signature reference sets; `None` when it is no DocMDP reference.
pub(super) fn docmdp_level(doc: &Document, reference: &Dictionary) -> Option<u8> {
    let method = value(doc, reference, b"TransformMethod").and_then(name_of);
    if method.as_deref() != Some("DocMDP") {
        return None;
    }
    let p = value(doc, reference, b"TransformParams")
        .and_then(|o| dict(doc, o))
        .and_then(|params| value(doc, params, b"P"))
        .and_then(|p| p.as_i64().ok());
    // A value that is not 1..=3 is the most restrictive reading.
    Some(match p {
        None | Some(2) => 2,
        Some(3) => 3,
        Some(_) => 1,
    })
}

/// The signature dictionary as an entry; `field`, `page` and `origin` are the caller's.
fn entry_of(
    doc: &Document,
    bytes: &[u8],
    encrypted: bool,
    sig_object: &Object,
    field: String,
    page: Option<usize>,
    origin: Origin,
) -> SigEntry {
    let dict_id = sig_object.as_reference().ok();
    let mut entry = SigEntry {
        field,
        page,
        field_id: None,
        origin,
        dict_id,
        filter: String::new(),
        sub_filter: String::new(),
        name: None,
        reason: None,
        location: None,
        date: None,
        docmdp: None,
        certifying: false,
        lock: Restriction::default(),
        gap: None,
        content: Content::Invalid(Structure::NoDictionary),
    };
    let Some(sig) = dict(doc, sig_object) else {
        return entry;
    };
    entry.filter = value(doc, sig, b"Filter")
        .and_then(name_of)
        .unwrap_or_default();
    entry.sub_filter = value(doc, sig, b"SubFilter")
        .and_then(name_of)
        .unwrap_or_default();
    entry.name = value(doc, sig, b"Name").and_then(text_of);
    entry.reason = value(doc, sig, b"Reason").and_then(text_of);
    entry.location = value(doc, sig, b"Location").and_then(text_of);
    entry.date = value(doc, sig, b"M").and_then(text_of);
    entry.docmdp = docmdp_of(doc, sig);
    entry.gap = value(doc, sig, b"ByteRange").and_then(gap_of);
    entry.content = content_of(doc, bytes, encrypted, sig, &entry.sub_filter);
    entry
}

fn content_of(
    doc: &Document,
    bytes: &[u8],
    encrypted: bool,
    sig: &Dictionary,
    sub_filter: &str,
) -> Content {
    let Some(range) = value(doc, sig, b"ByteRange") else {
        return Content::Invalid(Structure::NoByteRange);
    };
    let located = match locate(bytes, range) {
        Ok(l) => l,
        Err(Locate::Structure(s)) => return Content::Invalid(s),
        Err(Locate::Indefinite) => return Content::Unsupported(Unsupported::IndefiniteLength),
    };
    // `/Contents` must say the same as the gap. It is not encrypted in an encrypted file and the
    // parser leaves it alone there (#186). Only one that is an object of its own is "decrypted" by
    // the parser, which cannot tell what it belongs to: then its presence is all that can be asked.
    let decrypted = encrypted && matches!(sig.get(b"Contents"), Ok(Object::Reference(_)));
    match value(doc, sig, b"Contents") {
        Some(Object::String(contents, _)) => {
            if !decrypted && !contents_agree(contents, &located.der) {
                return Content::Invalid(Structure::ContentsDiffer);
            }
        }
        _ => return Content::Invalid(Structure::NoContents),
    }
    match sub_filter {
        "adbe.pkcs7.detached" | "adbe.pkcs7.sha1" | "ETSI.CAdES.detached" => Content::Cms(located),
        "ETSI.RFC3161" => Content::TimeStamp(located),
        other => Content::Unsupported(Unsupported::SubFilter(other.to_owned())),
    }
}

fn contents_agree(contents: &[u8], der: &[u8]) -> bool {
    matches!(trim_der(contents), Ok(c) if c == der)
}

/// Reads one file: every signature field, and the certification of the catalog.
pub fn scan_document(doc: &Document, bytes: &[u8], damaged: bool) -> Scan {
    scan_with_tree(doc, bytes, damaged).0
}

/// [`scan_document`], with the field tree for what else is asked about the document.
pub fn scan_with_tree(doc: &Document, bytes: &[u8], damaged: bool) -> (Scan, Arc<FieldTree>) {
    let encrypted = doc.encryption_state.is_some();
    let pages = annotation_pages(doc);
    let locks = DocumentLocks::read(doc);
    let nodes = locks.nodes();
    // The first page of a widget below each node.
    let mut page_below: HashMap<ObjectId, usize> = HashMap::new();
    for node in nodes {
        if let (Some(parent), Some(page)) = (node.parent, pages.get(&node.id)) {
            page_below.entry(parent).or_insert(*page);
        }
    }
    let mut entries: Vec<SigEntry> = Vec::new();
    for node in nodes {
        if !node.is_field || !node.signature_field || node.has_field_kids {
            continue;
        }
        // The page of the widget: the field itself or one of its widget kids.
        let page = pages.get(&node.id).or_else(|| page_below.get(&node.id));
        let page = page.copied();
        let mut entry = match &node.value {
            None => SigEntry {
                field: node.name.to_string(),
                page,
                field_id: None,
                origin: Origin::Field,
                dict_id: None,
                filter: String::new(),
                sub_filter: String::new(),
                name: None,
                reason: None,
                location: None,
                date: None,
                docmdp: None,
                certifying: false,
                lock: Restriction::default(),
                gap: None,
                content: Content::Unsigned,
            },
            Some(v) => entry_of(
                doc,
                bytes,
                encrypted,
                v,
                node.name.to_string(),
                page,
                Origin::Field,
            ),
        };
        entry.field_id = Some(node.id);
        entry.lock = locks.of_node(node).unwrap_or_default();
        entries.push(entry);
    }
    // The certification named by the catalog; it may have no field at all.
    let mut doc_mdp = None;
    let perms = doc
        .catalog()
        .ok()
        .and_then(|c| value(doc, c, b"Perms"))
        .and_then(|o| dict(doc, o))
        .and_then(|p| p.get(b"DocMDP").ok())
        .filter(|o| !o.is_null());
    if let Some(object) = perms {
        let id = object.as_reference().ok();
        let known = id.and_then(|id| entries.iter().position(|e| e.dict_id == Some(id)));
        let index = match known {
            Some(i) => i,
            None => {
                entries.push(entry_of(
                    doc,
                    bytes,
                    encrypted,
                    object,
                    String::new(),
                    None,
                    Origin::Perms,
                ));
                let last = entries.len() - 1;
                entries[last].lock = match id {
                    Some(id) => locks.of_signature(id),
                    None => locks.of_catalog(),
                }
                .unwrap_or_default();
                last
            }
        };
        entries[index].certifying = true;
        // A certification without a reference of its own restricts as the default says.
        doc_mdp = Some(entries[index].docmdp.unwrap_or(2));
    }
    let scan = Scan {
        file_len: bytes.len(),
        encrypted,
        damaged,
        entries,
        doc_mdp,
    };
    (scan, locks.tree())
}

/// The DocMDP level the revision `doc` has for the signature in the object `id`: what the signature
/// itself says, and the certification the catalog names.
pub fn level_in(doc: &Document, id: ObjectId) -> Option<u8> {
    let own = doc.get_dictionary(id).ok().and_then(|d| docmdp_of(doc, d));
    let certified = doc
        .catalog()
        .ok()
        .and_then(|c| value(doc, c, b"Perms"))
        .and_then(|o| dict(doc, o))
        .and_then(|p| p.get(b"DocMDP").ok())
        .and_then(|o| dict(doc, o))
        .map(|d| docmdp_of(doc, d).unwrap_or(2));
    own.into_iter().chain(certified).min()
}

/// The second and the third number of a byte range.
fn gap_of(range: &Object) -> Option<(usize, usize)> {
    let Object::Array(items) = range else {
        return None;
    };
    let number = |at: usize| usize::try_from(items.get(at)?.as_i64().ok()?).ok();
    Some((number(1)?, number(2)?))
}

/// Why [`locate`] failed.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Locate {
    Structure(Structure),
    Indefinite,
}

/// Checks `/ByteRange` against the file and takes the blob out of the gap.
pub(super) fn locate(bytes: &[u8], range: &Object) -> Result<Located, Locate> {
    let bad = |s| Locate::Structure(s);
    let Object::Array(items) = range else {
        return Err(bad(Structure::ByteRangeMalformed));
    };
    if items.len() != 4 {
        return Err(bad(Structure::ByteRangeMalformed));
    }
    let mut n = [0u64; 4];
    for (slot, item) in n.iter_mut().zip(items) {
        let Object::Integer(i) = item else {
            return Err(bad(Structure::ByteRangeMalformed));
        };
        *slot = u64::try_from(*i).map_err(|_| bad(Structure::ByteRangeMalformed))?;
    }
    let [zero, a, b, c] = n;
    if zero != 0 || a > b {
        return Err(bad(Structure::ByteRangeMalformed));
    }
    let end = b
        .checked_add(c)
        .ok_or_else(|| bad(Structure::ByteRangeOutsideFile))?;
    let len = bytes.len() as u64;
    if end > len {
        return Err(bad(Structure::ByteRangeOutsideFile));
    }
    // `a` is the first byte of the gap: at least the header of the file comes before it.
    if a == 0 || b - a < 2 {
        return Err(bad(Structure::GapNotOneHexString));
    }
    let (a, b, end) = (a as usize, b as usize, end as usize);
    let gap = &bytes[a..b];
    let hex = gap
        .strip_prefix(b"<")
        .and_then(|g| g.strip_suffix(b">"))
        .ok_or_else(|| bad(Structure::GapNotOneHexString))?;
    let decoded = decode_hex(hex).ok_or_else(|| bad(Structure::GapNotOneHexString))?;
    let der = match trim_der(&decoded) {
        Ok(der) => der.to_vec(),
        Err(Der::Indefinite) => return Err(Locate::Indefinite),
        Err(Der::Bad) => return Err(bad(Structure::BadBlob)),
    };
    Ok(Located {
        covered: Covered {
            gap_start: a,
            gap_end: b,
            end,
        },
        der,
        covers_whole_file: end == bytes.len(),
        bytes_after: bytes.len() - end,
    })
}

fn is_pdf_space(b: u8) -> bool {
    matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}

/// The bytes of a hex string body: hex digits and PDF white space only, an even number of digits.
fn decode_hex(body: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(body.len() / 2);
    let mut high: Option<u8> = None;
    for &byte in body {
        if is_pdf_space(byte) {
            continue;
        }
        let digit = (byte as char).to_digit(16)? as u8;
        match high.take() {
            None => high = Some(digit),
            Some(h) => out.push(h << 4 | digit),
        }
    }
    high.is_none().then_some(out)
}

#[derive(Debug, PartialEq, Eq)]
enum Der {
    Bad,
    Indefinite,
}

/// The outer DER sequence of a blob that is padded with zeros: the sequence itself.
fn trim_der(blob: &[u8]) -> Result<&[u8], Der> {
    if blob.len() < 2 || blob[0] != 0x30 {
        return Err(Der::Bad);
    }
    let first = blob[1];
    let (header, length) = if first == 0x80 {
        return Err(Der::Indefinite);
    } else if first < 0x80 {
        (2usize, first as usize)
    } else {
        let count = (first & 0x7F) as usize;
        if count == 0 || count > 4 || blob.len() < 2 + count {
            return Err(Der::Bad);
        }
        let length = blob[2..2 + count]
            .iter()
            .fold(0usize, |acc, &b| acc << 8 | b as usize);
        (2 + count, length)
    };
    let total = header.checked_add(length).ok_or(Der::Bad)?;
    if length == 0 || total > blob.len() {
        return Err(Der::Bad);
    }
    if blob[total..].iter().any(|&b| b != 0) {
        return Err(Der::Bad);
    }
    Ok(&blob[..total])
}

/// A date of a PDF (`D:YYYYMMDDHHmmSSOHH'mm'`) in seconds since 1970 (UTC).
pub fn pdf_date_to_unix(text: &str) -> Option<i64> {
    let s = text.trim().strip_prefix("D:").unwrap_or(text.trim());
    let digits = |from: usize, len: usize| -> Option<i64> {
        let part = s.get(from..from + len)?;
        part.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    let year = digits(0, 4)?;
    let month = digits(4, 2).unwrap_or(1);
    let day = digits(6, 2).unwrap_or(1);
    let (hour, minute, second) = (
        digits(8, 2).unwrap_or(0),
        digits(10, 2).unwrap_or(0),
        digits(12, 2).unwrap_or(0),
    );
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
        return None;
    }
    let second = second.min(60);
    // Days since 1970-01-01 of a civil date (Howard Hinnant's algorithm).
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let mut unix = days * 86_400 + hour * 3600 + minute * 60 + second;
    // The zone: `Z`, `+HH'mm'` or `-HH'mm'`.
    if let Some(zone) = s.get(14..) {
        let sign = match zone.as_bytes().first() {
            Some(b'+') => 1,
            Some(b'-') => -1,
            _ => 0,
        };
        if sign != 0 {
            let numbers: Vec<i64> = zone[1..]
                .split(|c: char| !c.is_ascii_digit())
                .filter(|p| !p.is_empty())
                .filter_map(|p| p.parse().ok())
                .collect();
            let (h, m) = match numbers.as_slice() {
                [hm] if *hm >= 100 => (hm / 100, hm % 100),
                [h] => (*h, 0),
                [h, m, ..] => (*h, *m),
                [] => (0, 0),
            };
            unix -= sign * (h * 3600 + m * 60);
        }
    }
    Some(unix)
}

#[cfg(test)]
#[path = "signature_tests.rs"]
pub(crate) mod tests;
