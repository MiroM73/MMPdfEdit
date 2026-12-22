//! The parsed file of an edit session without the data of its streams (#64): an update names the
//! objects of the file, it never repeats a picture, a font or the content of a page.

use lopdf::{Document, Object, ObjectId};

use super::marks;

/// The position of a stream whose data was dropped. `lopdf` sets the field when it reads a file
/// and does nothing with it afterwards; a copy of the stream keeps it.
const DROPPED: usize = usize::MAX;

/// Drops the data of every stream the session does not read. What it does read: the XMP packet
/// (`info::write`), and the content of the pages when the file has marks of ours, which can be
/// taken out of it (`marks.rs`).
pub(super) fn drop_stream_data(doc: &mut Document) {
    let packet = xmp_packet(doc);
    let marked = doc.objects.values().any(|object| match object {
        Object::Stream(_) => false,
        other => marks::has_tag(other),
    });
    for (&id, object) in &mut doc.objects {
        let Object::Stream(stream) = object else {
            continue;
        };
        let kind = |key: &[u8]| stream.dict.get(key).and_then(Object::as_name).ok();
        let never_content = kind(b"Subtype") == Some(b"Image")
            || matches!(kind(b"Type"), Some(b"ObjStm" | b"XRef"));
        if Some(id) == packet || (marked && !never_content) {
            continue;
        }
        stream.content = Vec::new();
        stream.start_position = Some(DROPPED);
    }
}

/// Whether an update has a stream that lost its data: it must not be written.
pub(super) fn has_dropped(update: &Document) -> bool {
    update.objects.values().any(
        |object| matches!(object, Object::Stream(stream) if stream.start_position == Some(DROPPED)),
    )
}

/// The object of the XMP packet of the document.
fn xmp_packet(doc: &Document) -> Option<ObjectId> {
    let mut id = doc
        .catalog()
        .ok()?
        .get(b"Metadata")
        .ok()?
        .as_reference()
        .ok()?;
    // An object may be nothing but a reference to another one.
    for _ in 0..32 {
        match doc.objects.get(&id)? {
            Object::Reference(next) => id = *next,
            _ => break,
        }
    }
    Some(id)
}
