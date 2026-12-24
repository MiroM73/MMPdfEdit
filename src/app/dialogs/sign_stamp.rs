//! What the Sign Document window says of the time stamp of a signature (#173).

use super::*;
use crate::app::dialogs::signatures::{note_text, stamp_line};
use crate::http::time_stamp_url;
use crate::timestamp::{StampError, TimeStamp};

/// A time stamp is wanted, but there is no address of a server.
pub(super) fn address_missing(settings: &SignSettings) -> bool {
    settings.time_stamp && time_stamp_url(settings.time_stamp_url.trim()).is_none()
}

/// Why there is no time stamp, and that signing works without one.
pub(super) fn stamp_failure(e: &StampError) -> String {
    let why = match e {
        StampError::Address => t!("sign.stamp.no_address"),
        StampError::Server(e) => t!("sign.stamp.err.server", error = e),
        StampError::Unreadable => t!("sign.stamp.err.unreadable"),
        StampError::Refused(e) => t!("sign.stamp.err.refused", error = e),
        StampError::Another => t!("sign.stamp.err.another"),
        StampError::Bad(notes) => {
            let notes: Vec<String> = notes.iter().map(note_text).collect();
            t!("sign.stamp.err.bad", why = notes.join(" "))
        }
        StampError::TooLarge => t!("sign.stamp.err.too_large"),
        StampError::Write(e) => t!("sign.stamp.err.write", error = e),
    };
    format!("{why} {}", t!("sign.stamp.without"))
}

/// The time stamp of the file that was written.
pub(super) fn stamp_done(stamp: &TimeStamp) -> String {
    let text = stamp_line(stamp);
    if stamp.proven {
        t!("sign.stamp.done", stamp = text)
    } else {
        t!("sign.stamp.done.untrusted", stamp = text)
    }
}
