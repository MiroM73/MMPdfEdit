//! What the security of a document lets a signature do (#186): the file is read with its password,
//! its encryption has to be one that is understood for certain, and its permissions decide what may
//! be signed. The core asks here before it builds anything; the window shows the same answer.

use lopdf::{Document, EncryptionState, Permissions};

use super::security::password_guard;
use super::sign::SignError;
use super::types::read_document;

/// What the permissions of a document do not allow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Forbidden {
    /// Adding a signature field (a visible or an invisible one).
    NewField,
    /// Signing a field the document has.
    Field,
    /// Certifying the document.
    Certify,
}

/// What may be signed. The default is nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SignRights {
    pub new_field: bool,
    pub field: bool,
    pub certify: bool,
}

impl SignRights {
    /// A document without security, or its owner.
    pub const ALL: Self = Self {
        new_field: true,
        field: true,
        certify: true,
    };

    /// ISO 32000-1, table 22. "Fill in forms" (bit 9) has a meaning from revision 3 on; before it
    /// the bit is reserved (and set), and the annotation bit decides about the fields too.
    fn of(permissions: Permissions, revision: i64) -> Self {
        let annotate = permissions.contains(Permissions::ANNOTABLE);
        let modify = permissions.contains(Permissions::MODIFIABLE);
        let fill = revision >= 3 && permissions.contains(Permissions::FILLABLE);
        Self {
            new_field: annotate && modify,
            field: annotate || fill,
            certify: modify,
        }
    }

    /// Why this signature may not be made: in a field of the document (`existing`) or a new one,
    /// and certifying it or not.
    pub fn refuse(self, existing: bool, certify: bool) -> Option<Forbidden> {
        if existing && !self.field {
            Some(Forbidden::Field)
        } else if !existing && !self.new_field {
            Some(Forbidden::NewField)
        } else if certify && !self.certify {
            Some(Forbidden::Certify)
        } else {
            None
        }
    }
}

/// Whether the update will be written the way every program reads it. lopdf takes RC4 for a crypt
/// filter it does not know and no encryption for a missing one, so the names have to lead to a
/// method that belongs to the version. (`Identity` is refused too: it leaves the texts in clear.)
/// PDFium does not open a file with different filters for strings and streams.
fn understood(state: &EncryptionState) -> bool {
    let method: &[u8] = match (state.version(), state.revision()) {
        // RC4 without crypt filters.
        (1, 2 | 3) | (2, 3) => return true,
        (4, 4) => b"AESV2",
        (5, 5 | 6) => b"AESV3",
        _ => return false,
    };
    let name = state.default_stream_filter();
    name == state.default_string_filter()
        && name != b"Identity"
        && state.crypt_filters().get(name).is_some_and(|filter| {
            filter.method() == method || (state.version() == 4 && filter.method() == b"V2")
        })
}

/// Reads a document to be signed: the document, whether it is damaged, and what may be signed.
pub(super) fn open(
    bytes: &[u8],
    password: Option<&str>,
) -> Result<(Document, bool, SignRights), SignError> {
    let (doc, damaged) = read_document(bytes, password)?;
    let Some(state) = &doc.encryption_state else {
        // An `/Encrypt` that is no object of its own is left alone by lopdf.
        if doc.trailer.has(b"Encrypt") {
            return Err(SignError::Encryption);
        }
        return Ok((doc, damaged, SignRights::ALL));
    };
    if !understood(state) {
        return Err(SignError::Encryption);
    }
    let mut rights = SignRights::of(state.permissions(), state.revision());
    // lopdf tries the empty password first and then ignores the one given, so whether it is the
    // owner's is asked here. An empty one never is (as PDFium has it).
    if let Some(password) = password.filter(|p| !p.is_empty())
        && let Some(guard) = password_guard(&doc)?
    {
        if guard.authenticate_owner_password(password).is_ok() {
            rights = SignRights::ALL;
        } else if guard.authenticate_password("").is_ok() {
            // The file needs no password and this one is not the owner's: it is wrong.
            return Err(SignError::Password);
        }
    }
    Ok((doc, damaged, rights))
}
