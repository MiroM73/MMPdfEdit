//! The certificate chain of a signature or a time stamp (#109, #173): what the status bits of the system
//! mean and what an expired certificate still proves. Pure; the chain is built in `sigverify_win`.

// Used by the Windows cryptography; the other systems only test it.
#![cfg_attr(not(windows), allow(dead_code))]

use crate::sigverify::{Note, Trust};

/// The bits of `CERT_TRUST_STATUS::dwErrorStatus` (wincrypt.h).
pub mod trust_bits {
    pub const NOT_TIME_VALID: u32 = 0x1;
    pub const NOT_TIME_NESTED: u32 = 0x2;
    pub const REVOKED: u32 = 0x4;
    pub const NOT_SIGNATURE_VALID: u32 = 0x8;
    pub const NOT_VALID_FOR_USAGE: u32 = 0x10;
    pub const UNTRUSTED_ROOT: u32 = 0x20;
    pub const REVOCATION_STATUS_UNKNOWN: u32 = 0x40;
    pub const CYCLIC: u32 = 0x80;
    pub const INVALID_EXTENSION: u32 = 0x100;
    pub const INVALID_POLICY_CONSTRAINTS: u32 = 0x200;
    pub const INVALID_BASIC_CONSTRAINTS: u32 = 0x400;
    pub const INVALID_NAME_CONSTRAINTS: u32 = 0x800;
    pub const HAS_NOT_SUPPORTED_NAME_CONSTRAINT: u32 = 0x1000;
    pub const HAS_NOT_DEFINED_NAME_CONSTRAINT: u32 = 0x2000;
    pub const HAS_NOT_PERMITTED_NAME_CONSTRAINT: u32 = 0x4000;
    pub const HAS_EXCLUDED_NAME_CONSTRAINT: u32 = 0x8000;
    pub const PARTIAL_CHAIN: u32 = 0x10000;
    pub const CTL_NOT_TIME_VALID: u32 = 0x20000;
    pub const CTL_NOT_SIGNATURE_VALID: u32 = 0x40000;
    pub const CTL_NOT_VALID_FOR_USAGE: u32 = 0x80000;
    pub const HAS_WEAK_SIGNATURE: u32 = 0x100000;
    pub const OFFLINE_REVOCATION: u32 = 0x100_0000;
    pub const NO_ISSUANCE_CHAIN_POLICY: u32 = 0x200_0000;
    pub const EXPLICIT_DISTRUST: u32 = 0x400_0000;
    pub const NOT_SUPPORTED_CRITICAL_EXT: u32 = 0x800_0000;

    /// The bits that make a chain not trusted whatever else is true.
    pub const NOT_TRUSTED: u32 = NOT_TIME_NESTED
        | NOT_SIGNATURE_VALID
        | NOT_VALID_FOR_USAGE
        | CYCLIC
        | INVALID_EXTENSION
        | INVALID_POLICY_CONSTRAINTS
        | INVALID_BASIC_CONSTRAINTS
        | INVALID_NAME_CONSTRAINTS
        | HAS_NOT_SUPPORTED_NAME_CONSTRAINT
        | HAS_NOT_DEFINED_NAME_CONSTRAINT
        | HAS_NOT_PERMITTED_NAME_CONSTRAINT
        | HAS_EXCLUDED_NAME_CONSTRAINT
        | CTL_NOT_TIME_VALID
        | CTL_NOT_SIGNATURE_VALID
        | CTL_NOT_VALID_FOR_USAGE
        | HAS_WEAK_SIGNATURE
        | NO_ISSUANCE_CHAIN_POLICY
        | EXPLICIT_DISTRUST
        | NOT_SUPPORTED_CRITICAL_EXT;
    /// Remarks only.
    pub const REVOCATION_UNKNOWN: u32 = REVOCATION_STATUS_UNKNOWN | OFFLINE_REVOCATION;
    /// Every bit this program knows; any other bit is "not trusted".
    pub const KNOWN: u32 = NOT_TIME_VALID
        | REVOKED
        | UNTRUSTED_ROOT
        | PARTIAL_CHAIN
        | NOT_TRUSTED
        | REVOCATION_UNKNOWN;
}

/// What the status of a chain means.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChainVerdict {
    pub trust: Trust,
    pub notes: Vec<Note>,
}

/// The meaning of one error status. `time_invalid` is returned apart: it needs the second look at
/// the time of signing.
fn judge(status: u32) -> (ChainVerdict, bool) {
    use trust_bits::*;
    let mut notes = Vec::new();
    let mut trust = Trust::Trusted;
    let mut worsen = |to: Trust, note: Option<Note>, trust: &mut Trust| {
        let rank = |t: Trust| match t {
            Trust::Trusted => 0,
            Trust::Qualified => 1,
            Trust::UnknownSigner => 2,
            Trust::NotTrusted => 3,
            _ => 4,
        };
        if rank(to) > rank(*trust) {
            *trust = to;
        }
        notes.extend(note);
    };
    if status & REVOKED != 0 {
        worsen(Trust::Revoked, Some(Note::Revoked), &mut trust);
    }
    if status & EXPLICIT_DISTRUST != 0 {
        worsen(Trust::NotTrusted, Some(Note::ExplicitDistrust), &mut trust);
    }
    if status & NOT_VALID_FOR_USAGE != 0 {
        worsen(Trust::NotTrusted, Some(Note::KeyUsage), &mut trust);
    }
    let other = status & (NOT_TRUSTED & !EXPLICIT_DISTRUST & !NOT_VALID_FOR_USAGE);
    let unknown = status & !KNOWN;
    if other | unknown != 0 {
        worsen(
            Trust::NotTrusted,
            Some(Note::NotTrusted(format!("0x{:08X}", other | unknown))),
            &mut trust,
        );
    }
    if status & UNTRUSTED_ROOT != 0 {
        worsen(Trust::UnknownSigner, Some(Note::UntrustedRoot), &mut trust);
    }
    if status & PARTIAL_CHAIN != 0 {
        worsen(Trust::UnknownSigner, Some(Note::PartialChain), &mut trust);
    }
    if status & REVOCATION_UNKNOWN != 0 {
        notes.push(Note::RevocationNotChecked);
    }
    (ChainVerdict { trust, notes }, status & NOT_TIME_VALID != 0)
}

/// The verdict for a chain built at the time of the check (`now`). When a certificate of it is out of
/// its time, the chain is looked at again at another time, which can excuse nothing but the time:
/// every other error of the chain of now counts too (a revocation would disappear at a time before it).
///
/// `at_stamp` gives the time a trusted time stamp proves and the status of the chain then (`None`:
/// there is no such time stamp); `at_signing` the status at the time the signer claims (`None`: there is
/// no such time). A chain that has no fault but the time at the first is taken with the proven time,
/// else the claim is asked, as if there were no time stamp. The caller asks for no time after now, so
/// a certificate that is not valid yet is never excused.
///
/// The result is at best [`Trust::Qualified`] either way: a certification authority may drop a revoked
/// certificate from its list once it has expired, so nothing of today says that it was good when
/// it signed. (Only validation data kept since then would, which this program does not use.)
pub fn judge_chain(
    now: u32,
    at_stamp: impl FnOnce() -> Option<(i64, u32)>,
    at_signing: impl FnOnce() -> Option<u32>,
) -> ChainVerdict {
    let (verdict, time_invalid) = judge(now);
    if !time_invalid {
        return verdict;
    }
    let rest = now & !trust_bits::NOT_TIME_VALID;
    let expired = |mut v: ChainVerdict, note: Note| {
        v.notes.push(note);
        if v.trust == Trust::Trusted {
            v.trust = Trust::Qualified;
            v.notes.push(Note::RevocationLost);
        }
        v
    };
    if let Some((time, status)) = at_stamp() {
        let (stamped, still_invalid) = judge(status | rest);
        if !still_invalid && stamped.trust == Trust::Trusted {
            return expired(stamped, Note::ExpiredSinceStamped(time));
        }
    }
    let not_valid = |mut v: ChainVerdict| {
        v.trust = if v.trust == Trust::Revoked {
            Trust::Revoked
        } else {
            Trust::NotTrusted
        };
        v.notes.push(Note::NotValidAtSigning);
        v
    };
    match at_signing() {
        None => not_valid(verdict),
        Some(status) => {
            let (earlier, still_invalid) = judge(status | rest);
            if still_invalid {
                return not_valid(earlier);
            }
            expired(earlier, Note::ExpiredSince)
        }
    }
}

// (What the bits mean and what the claimed time excuses is tested in `sigverify_tests`.)
#[cfg(test)]
mod tests {
    use super::trust_bits::*;
    use super::*;

    const TIME: i64 = 1_700_000_000;

    /// No fault, each bit alone (also those nobody knows), and some of them together.
    fn statuses() -> Vec<u32> {
        let mut all: Vec<u32> = (0..32).map(|bit| 1 << bit).collect();
        all.extend([
            0,
            UNTRUSTED_ROOT | REVOCATION_UNKNOWN,
            UNTRUSTED_ROOT | PARTIAL_CHAIN,
            REVOKED | UNTRUSTED_ROOT,
            REVOKED | REVOCATION_UNKNOWN,
            HAS_WEAK_SIGNATURE | REVOCATION_UNKNOWN,
            u32::MAX,
        ]);
        let expired: Vec<u32> = all.iter().map(|s| s | NOT_TIME_VALID).collect();
        all.extend(expired);
        all
    }

    /// Every combination of the three chains: a time stamp gives exactly one thing, the proven time
    /// for a chain whose only fault now is the time and that had no fault then. Never full trust.
    #[test]
    fn a_time_stamp_excuses_the_time_and_nothing_else() {
        let harmless = REVOCATION_UNKNOWN;
        let signing: Vec<Option<u32>> = [None]
            .into_iter()
            .chain(statuses().into_iter().map(Some))
            .collect();
        for now in statuses() {
            for claimed in &signing {
                let without = judge_chain(now, || None, || *claimed);
                if now & NOT_TIME_VALID != 0 {
                    assert_ne!(without.trust, Trust::Trusted);
                }
                for then in statuses() {
                    let with = judge_chain(now, || Some((TIME, then)), || *claimed);
                    let expired = now & NOT_TIME_VALID != 0;
                    let clean = now & !NOT_TIME_VALID & !harmless == 0 && then & !harmless == 0;
                    if expired {
                        assert_ne!(with.trust, Trust::Trusted);
                    }
                    if expired && clean {
                        assert_eq!(with.trust, Trust::Qualified);
                        assert!(with.notes.contains(&Note::RevocationLost));
                        assert!(with.notes.contains(&Note::ExpiredSinceStamped(TIME)));
                        assert!(!with.notes.contains(&Note::ExpiredSince));
                        let unknown = (now | then) & harmless != 0;
                        assert_eq!(with.notes.contains(&Note::RevocationNotChecked), unknown);
                    } else {
                        assert_eq!(with, without, "{now:#X} {then:#X} {claimed:?}");
                    }
                }
            }
        }
    }

    /// A chain that is in its time is not built again.
    #[test]
    fn nothing_is_asked_when_the_time_is_right() {
        for now in statuses() {
            if now & NOT_TIME_VALID == 0 {
                judge_chain(now, || unreachable!(), || unreachable!());
            }
        }
    }
}
