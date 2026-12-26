//! The `/Filter` and `/DecodeParms` of a stream, in whatever form a file writes them: a name or an
//! array, parameters as a dictionary or an array, any of it by reference. Used where a stream gets
//! another protection or moves to another file, and to unpack a stream within a limit.
//!
//! The `Crypt` filter says how the file a stream is in protects it. It means nothing for another
//! file or another protection, so it is taken out there; the content, as read, is already plain.

use std::borrow::Cow;
use std::collections::BTreeMap;

use lopdf::{Dictionary, Object, ObjectId, Stream};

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

/// Whether a `Crypt` filter of this dictionary names a crypt filter other than `Identity`, in a
/// dictionary that writes it directly.
pub(crate) fn names_protection(dict: &Dictionary) -> bool {
    filters(dict, &|_| None).is_some_and(|all| {
        all.iter().any(|f| {
            let name = f.parms.as_ref().and_then(|p| p.get(b"Name").ok());
            f.crypt
                && name
                    .and_then(|n| n.as_name().ok())
                    .is_some_and(|n| n != b"Identity")
        })
    })
}

/// [`has_crypt_by_reference`] for every stream among `objects`.
pub(crate) fn any_crypt_by_reference(objects: &BTreeMap<ObjectId, Object>) -> bool {
    let lookup = |id| objects.get(&id);
    objects.values().any(
        |object| matches!(object, Object::Stream(s) if has_crypt_by_reference(&s.dict, &lookup)),
    )
}

/// Takes out of `dict` what ties a stream to its file and protection: the `Crypt` filter, and the
/// type of a cross-reference stream, which is never protected.
fn detached<'a>(dict: &'a Dictionary, lookup: &Lookup<'a>) -> Option<Dictionary> {
    let kept = without_crypt(dict, lookup);
    let table = dict.has_type(b"XRef");
    if kept.is_none() && !table {
        return None;
    }
    let mut out = dict.clone();
    if let Some(kept) = kept {
        set_filters(&mut out, kept);
    }
    if table {
        out.remove(b"Type");
    }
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
