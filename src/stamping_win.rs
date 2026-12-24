//! Adding a time stamp to a signature that was just made (PAdES B-T, #173): the server the user entered is
//! asked for a time stamp over the signature value, its answer is checked like any other time stamp, and
//! the token goes into the message as an attribute that is not signed.
//!
//! It works inside [`Signer::sign`], between the signature and the file: the key is used once (one PIN)
//! and nothing of the signed part changes. Any failure is an error and no file is written; a signature
//! without the time stamp is never made in its place.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::cms_win::open_message;
use crate::crypt32::*;
use crate::http::{self, HttpError};
use crate::pdf::edit::sign::{SignError, Signer};
use crate::sigverify::{Integrity, Trust};
use crate::timestamp::{self, StampError, message_parts, token_attribute};
use crate::timestamp_win;

/// The room for a token beside the signature: it brings the certificates of the server.
const ROOM: usize = 16 * 1024;

/// How long the server is given, all attempts together.
const PATIENCE: Duration = Duration::from_secs(60);
/// How often Cancel is looked at between two attempts.
const STEP: Duration = Duration::from_millis(100);

/// A signer whose signatures get a time stamp.
pub struct Stamping<'a> {
    pub signer: &'a dyn Signer,
    /// The address of the server.
    pub url: &'a str,
    pub cancel: &'a AtomicBool,
    /// Set while the server is waited for.
    pub waiting: &'a AtomicBool,
}

impl Signer for Stamping<'_> {
    fn reserve(&self) -> usize {
        self.signer.reserve() + ROOM
    }

    fn sign(&self, ranges: [&[u8]; 2]) -> Result<Vec<u8>, SignError> {
        if http::time_stamp_url(self.url).is_none() {
            // (Before the PIN is asked for.)
            return Err(StampError::Address.into());
        }
        let message = self.signer.sign(ranges)?;
        self.not_cancelled()?;
        self.waiting.store(true, Ordering::Relaxed);
        let token = self.token(&message);
        self.waiting.store(false, Ordering::Relaxed);
        // (Cancelling ends the request with an error of its own.)
        self.not_cancelled()?;
        let stamped = added(&message, &token?)?;
        if stamped.len() > self.reserve() {
            return Err(StampError::TooLarge.into());
        }
        Ok(stamped)
    }
}

impl Stamping<'_> {
    fn not_cancelled(&self) -> Result<(), SignError> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(SignError::Cancelled);
        }
        Ok(())
    }

    /// Asks the server for a time stamp over the signature of `message`.
    fn token(&self, message: &[u8]) -> Result<Vec<u8>, StampError> {
        let parts = message_parts(message).ok_or_else(unreadable)?;
        let digest = Sha256::digest(parts.signature).into();
        let mut random = [0; 8];
        getrandom::fill(&mut random).map_err(|e| StampError::Write(e.to_string()))?;
        let nonce = timestamp::nonce(random);
        let request = timestamp::request(&digest, &nonce);
        let answer = self.ask(&request);
        let answer = answer.map_err(|e| StampError::Server(e.to_string()))?;
        let token = timestamp::response(&answer)?;
        accept(token, parts.signature, &nonce)?;
        Ok(token.to_vec())
    }

    /// Sends the request, again after a passing failure. After Cancel, and [`PATIENCE`] after the
    /// first attempt, this returns at once, whatever the server does, and the connection is closed.
    fn ask(&self, request: &[u8]) -> Result<Vec<u8>, HttpError> {
        let end = Instant::now() + PATIENCE;
        // (Neither error is one that is tried again.)
        let going = || {
            if self.cancel.load(Ordering::Relaxed) {
                Err(HttpError::Other("cancelled".into()))
            } else if Instant::now() >= end {
                let limit = PATIENCE.as_secs();
                Err(HttpError::Other(format!("no answer within {limit} s")))
            } else {
                Ok(())
            }
        };
        http::retry(
            || {
                going()?;
                http::post_time_stamp(self.url, request, going)
            },
            |delay| {
                let until = Instant::now() + delay;
                while Instant::now() < until && going().is_ok() {
                    std::thread::sleep(STEP);
                }
            },
        )
    }
}

fn unreadable() -> StampError {
    StampError::Write("the signature cannot be read".into())
}

/// Whether the token is the answer to the request with this nonce about this signature. A server
/// Windows does not trust is accepted (the window says so); any other fault is not.
fn accept(token: &[u8], signature: &[u8], nonce: &[u8]) -> Result<(), StampError> {
    let checked = timestamp_win::check(token, &[signature]);
    let crypto = checked.crypto;
    match checked.info {
        Some(info)
            if crypto.integrity == Integrity::DigestMismatch
                || info.algorithm != timestamp::SHA256
                || info.nonce.as_deref() != Some(nonce) =>
        {
            Err(StampError::Another)
        }
        Some(_)
            if crypto.integrity == Integrity::Intact
                && matches!(
                    crypto.trust,
                    Trust::Trusted | Trust::Qualified | Trust::UnknownSigner
                ) =>
        {
            Ok(())
        }
        _ => Err(StampError::Bad(crypto.notes)),
    }
}

/// The message with the token as an attribute that is not signed; everything else stays as it is.
fn added(message: &[u8], token: &[u8]) -> Result<Vec<u8>, StampError> {
    let failed = |function: &str| {
        let code = last_error();
        StampError::Write(format!("{function}: 0x{code:08X}"))
    };
    let msg = open_message(CMSG_DETACHED_FLAG).map_err(|_| failed("CryptMsgOpenToDecode"))?;
    update(&msg, message, true).map_err(|_| failed("CryptMsgUpdate"))?;
    let mut attribute = token_attribute(token);
    let para = AddAttributePara {
        size: size_of::<AddAttributePara>() as u32,
        signer_index: 0,
        attribute: Blob {
            cb: attribute.len() as u32,
            pb: attribute.as_mut_ptr(),
        },
    };
    // SAFETY: `para` and the attribute it points to are valid for the call, which copies them.
    let ok = unsafe {
        CryptMsgControl(
            msg.0,
            0,
            CMSG_CTRL_ADD_SIGNER_UNAUTH_ATTR,
            (&para as *const AddAttributePara).cast(),
        )
    };
    if ok == 0 {
        return Err(failed("CryptMsgControl"));
    }
    let out = get_param(&msg, CMSG_ENCODED_MESSAGE, 0).map_err(|_| failed("CryptMsgGetParam"))?;
    let out = out.bytes().to_vec();
    // The signed part is byte for byte the one that was signed, and the token is the only addition.
    let (before, after) = (
        message_parts(message).ok_or_else(unreadable)?,
        message_parts(&out).ok_or_else(unreadable)?,
    );
    let kept = before.head == after.head && before.signer == after.signer;
    if !kept || !before.unsigned.is_empty() || after.unsigned != [&attribute[..]] {
        return Err(StampError::Write("the signature was changed".into()));
    }
    Ok(out)
}

#[cfg(test)]
#[path = "stamping_win_tests.rs"]
pub(crate) mod tests;
