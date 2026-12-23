//! The encryption of the two revisions (#186). lopdf takes the `/Encrypt` dictionary out of the
//! objects it compares, so a later one (other passwords, opened permissions) is looked for here.

use lopdf::Document;

use super::{ChangeKind, Changes, Compare};

const CHANGED: &str = "the encryption (passwords or permissions) was changed";

/// Whether both revisions are encrypted the same way: by the same object with the same content, or
/// not at all.
pub fn same_encryption(a: &Document, b: &Document) -> bool {
    if a.trailer.get(b"Encrypt").ok() != b.trailer.get(b"Encrypt").ok() {
        return false;
    }
    match (&a.encryption_state, &b.encryption_state) {
        (None, None) => true,
        (Some(x), Some(y)) => {
            x.encrypt_object_id() == y.encrypt_object_id()
                && x.file_encryption_key() == y.file_encryption_key()
                && matches!((x.encode(), y.encode()), (Ok(x), Ok(y)) if x == y)
        }
        _ => false,
    }
}

impl Compare<'_> {
    pub(super) fn encryption(&mut self) {
        if !same_encryption(self.p, self.f) {
            self.out.bump(ChangeKind::Other, || CHANGED.into());
        }
    }
}

/// The one change that is certain when the revisions cannot be compared because the password or the
/// key of the file is not that of the signed revision.
pub fn other_encryption() -> Changes {
    let mut changes = Changes::default();
    changes.bump(ChangeKind::Other, || CHANGED.into());
    changes
}
