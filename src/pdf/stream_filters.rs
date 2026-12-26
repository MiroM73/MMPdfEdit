//! The `/Filter` and `/DecodeParms` of a stream, in whatever form a file writes them: a name or an
//! array, parameters as a dictionary or an array, any of it by reference. Used where a stream gets
//! another protection or moves to another file, and to unpack a stream within a limit.
//!
//! The `Crypt` filter says how the file a stream is in protects it. It means nothing for another
//! file or another protection, so it is taken out there; the content, as read, is already plain.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use lopdf::xref::XrefEntry;
use lopdf::{Dictionary, Document, EncryptionState, Object, ObjectId, Stream};

/// How many references in a row are followed before it counts as a cycle.
const MAX_HOPS: usize = 32;

/// Looks an object up by its number.
pub(crate) type Lookup<'a> = dyn Fn(ObjectId) -> Option<&'a Object> + 'a;

/// One filter of a stream with its parameters.
pub(crate) struct Filter {
    name: Object,
    parms: Option<Dictionary>,
    crypt: bool,
    /// A reference had to be followed to know that this is `Crypt` or what it names.
    by_reference: bool,
}

/// The object `object` stands for and whether a reference was followed.
fn resolve<'a>(object: &'a Object, lookup: &Lookup<'a>) -> (Option<&'a Object>, bool) {
    let mut current = object;
    let mut followed = false;
    for _ in 0..MAX_HOPS {
        let Object::Reference(id) = current else {
            return (Some(current), followed);
        };
        followed = true;
        match lookup(*id) {
            Some(next) => current = next,
            None => return (None, true),
        }
    }
    (None, true)
}

/// The filters of a stream dictionary, `None` when it has no `/Filter`.
fn filters<'a>(dict: &'a Dictionary, lookup: &Lookup<'a>) -> Option<Vec<Filter>> {
    let written = dict.get(b"Filter").ok()?;
    let (value, whole_by_reference) = resolve(written, lookup);
    let items: Vec<&Object> = match value {
        Some(Object::Array(items)) => items.iter().collect(),
        Some(Object::Null) => return None,
        Some(other) => vec![other],
        // What cannot be found stays as it is written.
        None => vec![written],
    };
    let (parms, parms_by_reference) = match dict.get(b"DecodeParms") {
        Ok(value) => resolve(value, lookup),
        Err(_) => (None, false),
    };
    let count = items.len();
    let mut out = Vec::with_capacity(count);
    for (index, item) in items.into_iter().enumerate() {
        let (name, item_by_reference) = resolve(item, lookup);
        // What cannot be found stays as it is written.
        let name = name.unwrap_or(item).clone();
        let crypt = name.as_name().is_ok_and(|n| n == b"Crypt");
        let (own, own_by_reference) = match parms {
            Some(Object::Array(list)) => match list.get(index) {
                Some(entry) => resolve(entry, lookup),
                None => (None, false),
            },
            // One dictionary: of the only filter, or shared by all of them.
            Some(dictionary) => (Some(dictionary), false),
            None => (None, false),
        };
        let mut own = own.and_then(|o| o.as_dict().ok()).cloned();
        let name_by_reference = own
            .as_ref()
            .is_some_and(|d| matches!(d.get(b"Name"), Ok(Object::Reference(_))));
        if !crypt && count > 1 && !matches!(parms, Some(Object::Array(_))) {
            // What belongs to `Crypt` in a shared dictionary is not of this filter.
            if let Some(shared) = &mut own {
                shared.remove(b"Name");
                shared.remove(b"Type");
            }
            own = own.filter(|d| !d.is_empty());
        }
        out.push(Filter {
            name,
            parms: own,
            crypt,
            by_reference: whole_by_reference
                || item_by_reference
                || parms_by_reference
                || own_by_reference
                || name_by_reference,
        });
    }
    Some(out)
}

/// Writes `filters` as the `/Filter` and `/DecodeParms` of `dict`, all of them inline.
fn set_filters(dict: &mut Dictionary, filters: Vec<Filter>) {
    dict.remove(b"Filter");
    dict.remove(b"DecodeParms");
    let (mut names, mut parms): (Vec<_>, Vec<_>) =
        filters.into_iter().map(|f| (f.name, f.parms)).unzip();
    match names.len() {
        0 => {}
        1 => {
            dict.set("Filter", names.remove(0));
            if let Some(own) = parms.remove(0) {
                dict.set("DecodeParms", own);
            }
        }
        _ => {
            dict.set("Filter", names);
            if parms.iter().any(Option::is_some) {
                let list: Vec<Object> = parms
                    .into_iter()
                    .map(|p| p.map_or(Object::Null, Object::Dictionary))
                    .collect();
                dict.set("DecodeParms", list);
            }
        }
    }
}

/// The entries `dict` needs to be without `Crypt`; `None` when it has none.
fn without_crypt<'a>(dict: &'a Dictionary, lookup: &Lookup<'a>) -> Option<Vec<Filter>> {
    let all = filters(dict, lookup)?;
    all.iter()
        .any(|f| f.crypt)
        .then(|| all.into_iter().filter(|f| !f.crypt).collect())
}

/// Leaves `Crypt` with its parameters as the only filter of `dict`, or no filter at all; used for a
/// stream whose content is written again without any packing.
pub(crate) fn keep_crypt_only<'a>(
    dict: &mut Dictionary,
    source: &'a Dictionary,
    lookup: &Lookup<'a>,
) {
    let crypt = filters(source, lookup)
        .map(|all| all.into_iter().filter(|f| f.crypt).collect())
        .unwrap_or_default();
    set_filters(dict, crypt);
}

/// Whether a `Crypt` filter of this dictionary, or what it names, is written by reference: lopdf
/// does not follow it when it decrypts, so the content of such a stream may have been read wrong.
pub(crate) fn has_crypt_by_reference<'a>(dict: &'a Dictionary, lookup: &Lookup<'a>) -> bool {
    filters(dict, lookup).is_some_and(|all| all.iter().any(|f| f.crypt && f.by_reference))
}

/// The crypt filters the `Crypt` filters among `filters` name, `Identity` left out.
fn named(filters: &[Filter]) -> impl Iterator<Item = &[u8]> {
    filters
        .iter()
        .filter(|f| f.crypt)
        .filter_map(|f| f.parms.as_ref()?.get(b"Name").ok()?.as_name().ok())
        .filter(|&name| name != b"Identity")
}

/// Whether a `Crypt` filter of this dictionary names a crypt filter other than `Identity`.
pub(crate) fn names_protection<'a>(dict: &'a Dictionary, lookup: &Lookup<'a>) -> bool {
    filters(dict, lookup).is_some_and(|all| named(&all).next().is_some())
}

/// Whether what the crypt filter `name` covers is left as it is: `Identity`, by its name or by
/// the method the file declares for it.
pub(crate) fn is_open(state: &EncryptionState, name: &[u8]) -> bool {
    name.is_empty()
        || name == b"Identity"
        || state
            .crypt_filters()
            .get(name)
            .is_some_and(|filter| filter.method() == b"Identity")
}

/// Whether the crypt filter `name` is one the file declares, or needs no declaration.
fn declared(state: &EncryptionState, name: &[u8]) -> bool {
    is_open(state, name) || state.crypt_filters().contains_key(name)
}

/// Whether the object `id`, as it is stored in the protected file `doc`, was decrypted as the
/// file means it: no error, the `Crypt` filter written where the library sees it, and only crypt
/// filters the file declares.
fn stored_right(doc: &Document, state: &EncryptionState, id: ObjectId) -> bool {
    let Some(Object::Stream(stream)) = doc.objects.get(&id) else {
        return !state.undecrypted_streams().contains(&id);
    };
    // Some files leave the XMP packet unencrypted without saying so: it is right as it is stored.
    if state.undecrypted_streams().contains(&id)
        && !(stream.dict.has_type(b"Metadata") && begins_like_xmp(&stream.content))
    {
        return false;
    }
    let lookup = |id| doc.objects.get(&id);
    if has_crypt_by_reference(&stream.dict, &lookup) {
        return false;
    }
    state.version() < 4
        || filters(&stream.dict, &lookup)
            .is_none_or(|all| named(&all).all(|name| declared(state, name)))
}

/// Whether `data` begins the way an XMP packet does, in UTF-8, UTF-16 or UTF-32.
fn begins_like_xmp(data: &[u8]) -> bool {
    let data = &data[..data.len().min(512)];
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    // What is looked for is ASCII: the zero bytes and the byte order mark of a wider form go.
    let text: Vec<u8> = data
        .iter()
        .copied()
        .filter(|&b| !matches!(b, 0 | 0xfe | 0xff))
        .skip_while(u8::is_ascii_whitespace)
        .collect();
    text.starts_with(b"<?xpacket") || text.starts_with(b"<x:xmpmeta")
}

/// Whether the content of the object `id` of `doc` is what the file means; an object of an object
/// stream depends on that stream too. Always for a file that is not protected.
pub(crate) fn read_right(doc: &Document, id: ObjectId) -> bool {
    let Some(state) = &doc.encryption_state else {
        return true;
    };
    // The library takes RC4 for a default filter that is not declared.
    if state.version() >= 4
        && !(declared(state, state.default_stream_filter())
            && declared(state, state.default_string_filter()))
    {
        return false;
    }
    if let Some(XrefEntry::Compressed { container, .. }) = doc.reference_table.get(id.0) {
        let container = (*container, 0);
        // The library does not unpack an object stream with a `Crypt` filter: what was not
        // read out of it would be lost.
        let lost = !doc.objects.contains_key(&id)
            && matches!(doc.objects.get(&container), Some(Object::Stream(s))
                if filters(&s.dict, &|_| None).is_some_and(|all| all.iter().any(|f| f.crypt)));
        if lost || !stored_right(doc, state, container) {
            return false;
        }
    }
    stored_right(doc, state, id)
}

/// Whether attached files of this protected file have another crypt filter (`/EFF`) than other
/// streams; the library does not apply it, neither to read nor to write.
pub(crate) fn attachments_differ(state: &EncryptionState) -> bool {
    let norm = |name: &[u8]| {
        if is_open(state, name) {
            b"Identity".to_vec()
        } else {
            name.to_vec()
        }
    };
    state.version() >= 4
        && state
            .embedded_file_filter()
            .is_some_and(|name| norm(name) != norm(state.default_stream_filter()))
}

/// Whether the stream `id` names its crypt filter itself, so that `/EFF` says nothing about it.
fn has_own_filter(doc: &Document, id: ObjectId) -> bool {
    let lookup = |id| doc.objects.get(&id);
    matches!(doc.objects.get(&id), Some(Object::Stream(s))
        if filters(&s.dict, &lookup).is_some_and(|all| all.iter().any(|f| f.crypt)))
}

/// Whether the attached file in the stream `id` was read as the file means it, so that its
/// content can be handed out.
pub(crate) fn attachment_read_right(doc: &Document, id: ObjectId) -> bool {
    read_right(doc, id)
        && doc
            .encryption_state
            .as_ref()
            .is_none_or(|state| !attachments_differ(state) || has_own_filter(doc, id))
}

/// The objects among `objects` that hold attached files.
pub(crate) fn attached_files(objects: &BTreeMap<ObjectId, Object>) -> BTreeSet<ObjectId> {
    let mut found = BTreeSet::new();
    for (&id, object) in objects {
        if matches!(object, Object::Stream(s) if s.dict.has_type(b"EmbeddedFile")) {
            found.insert(id);
        }
        let mut queue = vec![object];
        while let Some(object) = queue.pop() {
            let dict = match object {
                Object::Array(items) => {
                    queue.extend(items);
                    continue;
                }
                Object::Dictionary(dict) => dict,
                Object::Stream(stream) => &stream.dict,
                _ => continue,
            };
            queue.extend(dict.iter().map(|(_, value)| value));
            let lookup = |id| objects.get(&id);
            let files = dict.get(b"EF").ok().and_then(|ef| resolve(ef, &lookup).0);
            if let Some(Object::Dictionary(files)) = files {
                found.extend(
                    files
                        .iter()
                        .filter_map(|(_, file)| file.as_reference().ok()),
                );
            }
        }
    }
    found
}

/// Every object of the protected file `doc` that was not read as the file means it, those of
/// object streams included. To be asked before objects are taken out of `doc`.
pub(crate) fn wrongly_read(doc: &Document) -> BTreeSet<ObjectId> {
    let Some(state) = &doc.encryption_state else {
        return BTreeSet::new();
    };
    let compressed = doc
        .reference_table
        .entries
        .iter()
        .filter(|(_, entry)| matches!(entry, XrefEntry::Compressed { .. }))
        .map(|(&number, _)| (number, 0));
    let mut wrong: BTreeSet<ObjectId> = doc
        .objects
        .keys()
        .copied()
        .chain(compressed)
        .filter(|&id| !read_right(doc, id))
        .collect();
    if attachments_differ(state) {
        wrong.extend(
            attached_files(&doc.objects)
                .into_iter()
                .filter(|&id| !has_own_filter(doc, id)),
        );
    }
    wrong
}

/// Whether the trailer of `doc` reaches one of the objects `ids`, there or not.
pub(crate) fn uses_any(doc: &Document, ids: &BTreeSet<ObjectId>) -> bool {
    if ids.is_empty() {
        return false;
    }
    let mut seen = BTreeSet::new();
    let mut queue: Vec<&Object> = doc.trailer.iter().map(|(_, value)| value).collect();
    while let Some(object) = queue.pop() {
        match object {
            Object::Reference(id) if seen.insert(*id) => {
                if ids.contains(id) {
                    return true;
                }
                queue.extend(doc.objects.get(id));
            }
            Object::Array(items) => queue.extend(items),
            Object::Dictionary(dict) => queue.extend(dict.iter().map(|(_, value)| value)),
            Object::Stream(stream) => queue.extend(stream.dict.iter().map(|(_, value)| value)),
            _ => {}
        }
    }
    false
}

/// A protected file can leave strings as they are (`/StrF`) and protect object streams: the
/// strings in those are protected with their stream, and no longer once their object is written
/// by itself. The crypt filter to write the strings of `doc` with instead; `None` when they can
/// stay as the file has them.
pub(crate) fn strings_filter_to_keep(doc: &Document) -> Option<Vec<u8>> {
    let state = doc.encryption_state.as_ref()?;
    let default = state.default_stream_filter();
    (state.version() >= 4
        && is_open(state, state.default_string_filter())
        && !is_open(state, default))
    .then(|| default.to_vec())
}

/// Whether an update appended to `doc` could write protected strings as plain text: some of its
/// objects are in object streams, and those protect strings the file otherwise would not.
pub(crate) fn strings_lose_protection(doc: &Document) -> bool {
    doc.reference_table
        .entries
        .values()
        .any(|entry| matches!(entry, XrefEntry::Compressed { .. }))
        && strings_filter_to_keep(doc).is_some()
}

/// The types of the streams a file is made of; the library leaves such objects out when it writes.
fn is_file_part(dict: &Dictionary) -> bool {
    matches!(dict.get_type(), Ok(b"XRef" | b"ObjStm" | b"Linearized"))
}

fn without_file_part_type(dict: &mut Dictionary) {
    if is_file_part(dict) {
        dict.remove(b"Type");
        dict.remove(b"Linearized");
    }
}

/// Keeps streams that call themselves a part of a file (cross-reference and object streams,
/// linearization) from being left out when `objects` are written. Only for objects in use: the
/// real ones of a file are not.
pub(crate) fn keep_file_part_streams(objects: &mut BTreeMap<ObjectId, Object>) {
    for object in objects.values_mut() {
        if let Object::Stream(stream) = object {
            without_file_part_type(&mut stream.dict);
        }
    }
}

/// Takes out of `dict` what ties a stream to its file and protection: the `Crypt` filter, and the
/// types of the streams a file is made of.
fn detached<'a>(dict: &'a Dictionary, lookup: &Lookup<'a>) -> Option<Dictionary> {
    let kept = without_crypt(dict, lookup);
    if kept.is_none() && !is_file_part(dict) {
        return None;
    }
    let mut out = dict.clone();
    if let Some(kept) = kept {
        set_filters(&mut out, kept);
    }
    without_file_part_type(&mut out);
    Some(out)
}

/// [`detach`] for a copy `out` of the dictionary `source`.
pub(crate) fn detach_from<'a>(out: &mut Dictionary, source: &'a Dictionary, lookup: &Lookup<'a>) {
    if let Some(changed) = detached(source, lookup) {
        *out = changed;
    }
}

/// [`detach`] for one stream dictionary that names nothing by reference.
pub(crate) fn detach_dict(dict: &mut Dictionary) {
    let changed = detached(dict, &|_| None);
    if let Some(changed) = changed {
        *dict = changed;
    }
}

/// Makes the streams among `objects` independent of the file and protection they were read with.
/// Only for objects that will be written as new ones: cross-reference streams of a file that are
/// still in use as such must not be among them.
pub(crate) fn detach(objects: &mut BTreeMap<ObjectId, Object>) {
    let lookup = |id| objects.get(&id);
    let changed: Vec<(ObjectId, Dictionary)> = objects
        .iter()
        .filter_map(|(&id, object)| match object {
            Object::Stream(stream) => Some((id, detached(&stream.dict, &lookup)?)),
            _ => None,
        })
        .collect();
    for (id, dict) in changed {
        if let Some(Object::Stream(stream)) = objects.get_mut(&id) {
            stream.dict = dict;
        }
    }
}

/// What a stream holds once its filters are taken off.
#[derive(Debug, PartialEq)]
pub(crate) enum Plain<'a> {
    Read(Cow<'a, [u8]>),
    /// More than the limit, at some step of the unpacking.
    TooLarge,
    Unreadable,
}

/// The content of `stream` unpacked, at most `limit` bytes. The content is as read from the file
/// (decrypted), so `Crypt` has nothing left to do.
pub(crate) fn plain<'a>(stream: &'a Stream, lookup: &Lookup<'a>, limit: usize) -> Plain<'a> {
    let rest: Vec<Filter> = match filters(&stream.dict, lookup) {
        Some(all) => all.into_iter().filter(|f| !f.crypt).collect(),
        None => Vec::new(),
    };
    if rest.is_empty() {
        return if stream.content.len() > limit {
            Plain::TooLarge
        } else {
            Plain::Read(Cow::Borrowed(&stream.content))
        };
    }
    // lopdf would hand out the packed bytes for a filter that is no name.
    if rest.iter().any(|f| f.name.as_name().is_err()) {
        return Plain::Unreadable;
    }
    let mut dict = stream.dict.clone();
    set_filters(&mut dict, rest);
    match Stream::new(dict, stream.content.clone()).get_plain_content_with_limit(limit) {
        Ok(bytes) => Plain::Read(Cow::Owned(bytes)),
        Err(lopdf::Error::Decompress(lopdf::DecompressError::MemoryLimitExceeded { .. })) => {
            Plain::TooLarge
        }
        Err(_) => Plain::Unreadable,
    }
}

#[cfg(test)]
#[path = "stream_filters_tests.rs"]
mod tests;
