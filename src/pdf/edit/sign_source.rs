//! Whether what goes from an encrypted file into the update of a signature was decrypted (#186).
//! lopdf keeps a string it cannot decrypt (AES padding) as it is in the file and only logs it;
//! written again it would be encrypted twice, and other programs, which are less strict about the
//! padding, would see it change.

use lopdf::encryption::decrypt_object;
use lopdf::xref::XrefEntry;
use lopdf::{Dictionary, Document, Object, ObjectId};

use super::sign::SignError;
use crate::pdf::bounded_load;
use crate::pdf::signature_diff::is_container_encrypted;

/// Checks the objects `ids` of `doc`, which was read from `bytes`: each is read from the file once
/// more and decrypted, this time with the error.
pub(super) fn check_decrypted(
    bytes: &[u8],
    doc: &Document,
    ids: impl IntoIterator<Item = ObjectId>,
) -> Result<(), SignError> {
    let Some(state) = &doc.encryption_state else {
        return Ok(());
    };
    let has_members = !is_container_encrypted(doc);
    for id in ids {
        let Some(object) = doc.objects.get(&id) else {
            continue;
        };
        let sure = match doc.reference_table.get(id.0) {
            Some(XrefEntry::Normal { offset, .. }) => as_in_file(bytes, *offset as usize, id)
                .is_some_and(|mut raw| {
                    decrypt_object(state, id, &mut raw).is_ok() && raw == *object
                }),
            // The strings in an object stream are not encrypted by themselves. A stream that is still
            // encrypted may look like one with other objects.
            Some(XrefEntry::Compressed { .. }) => has_members,
            _ => false,
        };
        if !sure {
            return Err(SignError::Encryption);
        }
    }
    Ok(())
}

/// The object at `offset`, its strings as they are in the file.
fn as_in_file(bytes: &[u8], offset: usize, id: ObjectId) -> Option<Object> {
    const END: &[u8] = b"endobj";
    let rest = bytes.get(offset..)?;
    let end = rest.windows(END.len()).position(|w| w == END)? + END.len();
    bounded_load::load_object(&rest[..end], id)
}

/// The objects the rule of a field's `/Lock` is copied from (`field_lock::reference`).
pub(super) fn lock_objects(doc: &Document, field: &Dictionary) -> Vec<ObjectId> {
    let mut ids = Vec::new();
    let mut follow = |object: &Object| -> Option<Object> {
        let (id, object) = doc.dereference(object).ok()?;
        ids.extend(id);
        Some(object.clone())
    };
    if let Some(Object::Dictionary(lock)) = field.get(b"Lock").ok().and_then(&mut follow)
        && let Some(Object::Array(names)) = lock.get(b"Fields").ok().and_then(&mut follow)
    {
        for name in &names {
            follow(name);
        }
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row of the table may lead to an object stream the document was read without (#240).
    #[test]
    fn an_object_stream_that_holds_too_much_is_not_read() {
        let read = |numbers: u32| {
            let list: String = (0..numbers).map(|n| format!("{} 0 ", 100 + n)).collect();
            let zeros = "0 ".repeat(5000);
            let length = list.len() + zeros.len() + 2;
            let head = format!(
                "/Type/ObjStm/N {numbers}/First {}/Length {length}",
                list.len()
            );
            let object = format!("7 0 obj\n<<{head}>>stream\n{list}[{zeros}]\nendstream\nendobj\n");
            as_in_file(object.as_bytes(), 0, (7, 0)).is_some()
        };
        assert!(read(3));
        assert!(!read(3000));
    }
}
