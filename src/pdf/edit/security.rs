//! Change or remove the security of a file (#19): the passwords and the permissions. A new file is
//! written from the document (`clean::clean_with`), never an appended update: an update would
//! leave the old revisions readable with the old password.
//!
//! What is written is always AES-256 (`/V 5 /R 6`): the older handlers derive their key from the
//! trailer `/ID`, which a file may not have, and RC4 / AES-128 are deprecated.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use lopdf::encryption::crypt_filters::{Aes256CryptFilter, CryptFilter};
use lopdf::{Document, EncryptionState, EncryptionVersion, Permissions};

use super::EditError;
use crate::pdf::bounded_load;

/// What a rewrite does with the security of the file.
#[derive(Clone, Default, PartialEq)]
pub enum Security {
    /// The file stays as it is (a cleaned copy, extracted pages).
    #[default]
    Keep,
    /// The passwords and permissions are replaced or removed.
    Change(SecurityChange),
}

/// A change of security. Only the owner of a protected file may make it.
#[derive(Clone, PartialEq)]
pub struct SecurityChange {
    /// The permissions (owner) password of the file now; ignored when the file is not protected.
    pub current_owner: String,
    /// What the file gets; `None` removes the security.
    pub new: Option<NewSecurity>,
}

/// The security a file gets.
#[derive(Clone, PartialEq)]
pub struct NewSecurity {
    /// The password that opens the file; empty: the file opens without one.
    pub open: String,
    /// The password that allows changing the permissions again.
    pub owner: String,
    /// What a reader may do. The bits that are not set are forbidden.
    pub permissions: Permissions,
}

// The passwords never reach a log or a panic message.
impl fmt::Debug for Security {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Security::Keep => f.write_str("Keep"),
            Security::Change(c) => write!(f, "Change(new: {})", c.new.is_some()),
        }
    }
}

impl NewSecurity {
    /// The permissions of a file that forbids nothing.
    pub fn everything() -> Permissions {
        Permissions::all()
    }

    /// Checks the combination and fills what a file needs: the owner password. A file that
    /// forbids something needs an owner password of its own (an empty one would be accepted by
    /// every reader as the owner's); a file that only asks for a password to open takes it as the
    /// owner password too.
    pub fn check(&self) -> Result<NewSecurity, EditError> {
        let forbids = self.permissions != Self::everything();
        let mut new = self.clone();
        new.permissions |= Permissions::COPYABLE_FOR_ACCESSIBILITY;
        if new.owner.is_empty() {
            if new.open.is_empty() || forbids {
                return Err(EditError::OwnerRequired);
            }
            new.owner = new.open.clone();
        } else if forbids && new.owner == new.open {
            // Whoever opens the file would be its owner: the restrictions would mean nothing.
            return Err(EditError::OwnerRequired);
        }
        Ok(new)
    }

    /// The AES-256 state: the file key is random.
    fn state(&self) -> Result<EncryptionState, EditError> {
        let new = self.check()?;
        let mut key = [0u8; 32];
        getrandom::fill(&mut key).map_err(|e| EditError::Write(e.to_string()))?;
        let filters: BTreeMap<Vec<u8>, Arc<dyn CryptFilter>> =
            BTreeMap::from([(b"StdCF".to_vec(), Arc::new(Aes256CryptFilter) as _)]);
        EncryptionState::try_from(EncryptionVersion::V5 {
            encrypt_metadata: true,
            crypt_filters: filters,
            file_encryption_key: &key,
            stream_filter: b"StdCF".to_vec(),
            string_filter: b"StdCF".to_vec(),
            owner_password: &new.owner,
            user_password: &new.open,
            permissions: new.permissions,
        })
        .map_err(|e| EditError::Write(e.to_string()))
    }
}

/// The state the rewritten file is encrypted with: `None` writes it plain. `current` is the state
/// of the file as read.
pub(super) fn target_state(
    security: &Security,
    current: Option<&EncryptionState>,
) -> Result<Option<EncryptionState>, EditError> {
    match security {
        Security::Keep => Ok(current.cloned()),
        Security::Change(change) => change.new.as_ref().map(NewSecurity::state).transpose(),
    }
}

/// Whether the owner password of a protected file is `change.current_owner` (a file that is not
/// protected has no owner to ask). Called before anything is written.
pub(super) fn authorise(bytes: &[u8], security: &Security) -> Result<(), EditError> {
    let Security::Change(change) = security else {
        return Ok(());
    };
    // A new security that cannot be made is refused before the file is read.
    if let Some(new) = &change.new {
        new.check()?;
    }
    let doc = bounded_load::load(bytes, None).map_err(|e| EditError::Unreadable(e.to_string()))?;
    // A file that needs a user password is still encrypted here and checks itself.
    if doc.is_encrypted() {
        return doc
            .authenticate_owner_password(&change.current_owner)
            .map_err(|_| EditError::OwnerPassword);
    }
    let Some(guard) = password_guard(&doc)? else {
        return Ok(());
    };
    guard
        .authenticate_owner_password(&change.current_owner)
        .map_err(|_| EditError::OwnerPassword)
}

/// A small document that can check passwords of a file lopdf already decrypted. lopdf tries the
/// empty password while it loads: a file that opens without a password (only restrictions) comes
/// back decrypted, without its /Encrypt. The guard holds the trailer /ID and the /Encrypt
/// dictionary encoded from the state that was read, nothing else, so the pages of `doc` are never
/// touched and `doc` itself does not get its /Encrypt back. `None`: the file is not protected.
pub(super) fn password_guard(doc: &Document) -> Result<Option<Document>, EditError> {
    let Some(state) = &doc.encryption_state else {
        return Ok(None);
    };
    let dictionary = state
        .encode()
        .map_err(|e| EditError::Unreadable(e.to_string()))?;
    let mut guard = Document::new();
    if let Ok(id) = doc.trailer.get(b"ID") {
        guard.trailer.set("ID", id.clone());
    }
    let id = guard.add_object(dictionary);
    guard.trailer.set("Encrypt", id);
    Ok(Some(guard))
}

/// What a file allows its readers and whether it asks for a password.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Protection {
    pub protected: bool,
    pub permissions: Permissions,
}

/// The security of a file as read with `password`.
#[cfg(test)]
pub fn protection(bytes: &[u8], password: Option<&str>) -> Result<Protection, EditError> {
    let (doc, _) = super::read_document(bytes, password)?;
    Ok(match &doc.encryption_state {
        Some(state) => Protection {
            protected: true,
            permissions: state.permissions(),
        },
        None => Protection {
            protected: false,
            permissions: Permissions::all(),
        },
    })
}
