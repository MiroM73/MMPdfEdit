//! Verification of digital signatures (#109): the result types, the rules that turn the facts
//! about a signature into one state, and the walk over a file. The parsing of the file is
//! `pdf::signature` / `pdf::signature_diff`; the cryptography is `sigverify_win` (CryptoAPI) on
//! Windows, and on other systems an honest "cannot be verified here".
//!
//! One rule decides everything: **a wrong "valid" is the worst result**. Every doubt is reported
//! as the worse state, and the state is derived by one pure function ([`derive`]) with a table
//! test over all inputs.

// Most of the facts and notes are produced by the Windows cryptography only; the other systems
// answer "cannot be verified here" and the rest is tested but not constructed.
#![cfg_attr(not(windows), allow(dead_code))]

use std::cell::OnceCell;
use std::path::Path;
use std::sync::Arc;

use crate::pdf::edit::{Stamp, file_stamp};
use crate::pdf::field_lock::{DocumentLocks, Restriction};
use crate::pdf::signature::{
    self, Content, FieldTree, Located, ScanError, SigEntry, Structure, Unsupported,
    pdf_date_to_unix,
};
use crate::pdf::signature_diff::{self, Between, Changes, Plain, Rules, Side, Table, Usage};

/// The state of one signature, from the best to the worst case of what is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Intact, the signer is trusted and the signature covers the file to its last byte. The only
    /// state that is shown as good.
    Valid,
    /// Intact and trusted, but with a reservation: the certificate has expired since (the signing
    /// time is only a claim) or the digest is SHA-1.
    Qualified,
    /// Intact and trusted, but the file goes on after the signed part. What was added is not
    /// covered by the signature and can change what the pages show, so this is never "valid":
    /// the list of changes is a help, not a proof (another program may read the file differently).
    Extended,
    /// Intact, but the certificate chain does not lead to a trusted root.
    UnknownSigner,
    /// The signed bytes differ from what was signed.
    Modified,
    /// The signature is damaged, malformed or its certificate is revoked.
    Invalid,
    /// A kind of signature this program does not verify (listed only).
    Unsupported,
    /// A signature field that was not signed.
    NotSigned,
    /// The program cannot decide on this system.
    CannotVerify,
}

/// What the cryptography says of the signature itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Integrity {
    /// The signature over the signed bytes is correct.
    Intact,
    /// The digest of the signed bytes is not the one that was signed.
    DigestMismatch,
    /// Anything else wrong with the signature.
    Broken,
    /// Could not be checked (no crypto, an error of the system).
    Cannot,
}

/// What the certificate chain says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trust {
    Trusted,
    /// Trusted with a reservation (see [`State::Qualified`]).
    Qualified,
    UnknownSigner,
    NotTrusted,
    Revoked,
    Cannot,
}

/// What came after the signed range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Later {
    /// The signed range reaches the end of the file.
    Nothing,
    /// Bytes follow, no change of an object was found.
    NoChangeFound,
    /// Only changes of kinds the rules of the signature allow were found.
    Allowed,
    /// Among the changes found are some the rules do not allow, or that are not understood.
    NotAllowed,
    /// The revision could not be compared with the file.
    NotExamined,
}

/// How the signed bytes are laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Fine,
    Malformed,
    Unsupported,
}

/// Everything [`derive`] looks at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Facts {
    pub signed: bool,
    pub shape: Shape,
    pub integrity: Integrity,
    pub trust: Trust,
    pub later: Later,
}

/// The state from the facts. The order is the severity: the worst thing found wins, and `Valid`
/// needs every single fact to be the best one.
pub fn derive(f: Facts) -> State {
    if !f.signed {
        return State::NotSigned;
    }
    match f.shape {
        Shape::Malformed => return State::Invalid,
        Shape::Unsupported => return State::Unsupported,
        Shape::Fine => {}
    }
    if f.integrity == Integrity::Broken || f.trust == Trust::Revoked {
        return State::Invalid;
    }
    if f.integrity == Integrity::DigestMismatch {
        return State::Modified;
    }
    if f.integrity == Integrity::Cannot || f.trust == Trust::Cannot {
        return State::CannotVerify;
    }
    if matches!(f.trust, Trust::UnknownSigner | Trust::NotTrusted) {
        return State::UnknownSigner;
    }
    if f.later != Later::Nothing {
        return State::Extended;
    }
    if f.trust == Trust::Qualified {
        return State::Qualified;
    }
    State::Valid
}

/// A reason or a remark of a signature; the dialog turns each into a translated sentence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    Structure(Structure),
    Unsupported(Unsupported),
    #[cfg_attr(windows, allow(dead_code))]
    NotWindows,
    /// The CMS blob is not a signed-data message the system reads.
    CmsUnreadable,
    NoSignerCertificate,
    MoreThanOneSigner,
    /// A detached message with content of its own.
    ContentInside,
    /// The content type is not id-data, or the signed attribute that names it is missing,
    /// doubled or different.
    ContentType,
    /// The signed attribute with the digest is missing or doubled.
    DigestAttribute,
    /// The signing certificate attribute names another certificate or cannot be read.
    AnotherCertificate,
    /// The certificate is named by a hash this program does not know (its algorithm).
    SigningCertificateNotChecked(String),
    /// More attributes or algorithms than any real signature has.
    TooLarge,
    AlgorithmNotSupported,
    /// The digest differs from the signed one.
    DigestMismatch,
    /// `adbe.pkcs7.sha1`: the digest in the message is not the SHA-1 of the signed bytes.
    ContentDigestMismatch,
    /// A system error (name of the function and its code).
    System(String),
    UntrustedRoot,
    PartialChain,
    Revoked,
    /// The chain has an error that makes it not trusted (a hex bit mask).
    NotTrusted(String),
    ExplicitDistrust,
    KeyUsage,
    /// The certificate was not valid at the (claimed) time of signing, or there is no such time.
    NotValidAtSigning,
    // Remarks (do not change the state).
    WeakDigest(String),
    /// The signature does not say which certificate it was made with, which its format demands.
    NoSigningCertificate,
    /// The certificate is the named one by its hash, but the issuer or the serial number beside it
    /// is wrong or oddly written.
    IssuerSerial,
    /// What follows the certificate of the signer in the signing certificate attribute cannot be read.
    SigningCertificateRest,
    RevocationNotChecked,
    /// The certificate has expired since; checked at the time the signer claims.
    ExpiredSince,
    /// The file's structure was rebuilt; what is shown may differ from what other programs show.
    Damaged,
    /// The later revision could not be compared (reason).
    NotExamined(String),
}

/// What is shown of a certificate.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CertInfo {
    pub subject: String,
    pub issuer: String,
    pub serial: String,
    /// Seconds since 1970 (UTC).
    pub not_before: Option<i64>,
    pub not_after: Option<i64>,
}

/// The answer of the cryptography for one signature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crypto {
    pub integrity: Integrity,
    pub trust: Trust,
    pub signer: Option<CertInfo>,
    /// The signing time of the message (a claim of the signer).
    pub signing_time: Option<i64>,
    pub notes: Vec<Note>,
}

impl Crypto {
    pub fn cannot(note: Note) -> Self {
        Self {
            integrity: Integrity::Cannot,
            trust: Trust::Cannot,
            signer: None,
            signing_time: None,
            notes: vec![note],
        }
    }
}

/// What the cryptography gets.
pub struct CryptoInput<'a> {
    pub bytes: &'a [u8],
    pub located: &'a Located,
    /// `adbe.pkcs7.sha1`: the message is attached and holds the SHA-1 of the ranges.
    pub sha1_message: bool,
    /// `/SubFilter`: it decides which signed attributes have to be there.
    pub sub_filter: &'a str,
    /// The time of `/M`, the claim used when the message has none.
    pub claimed_time: Option<i64>,
}

#[cfg(windows)]
fn crypto(input: &CryptoInput) -> Crypto {
    crate::sigverify_win::verify(input)
}

#[cfg(not(windows))]
fn crypto(_: &CryptoInput) -> Crypto {
    Crypto::cannot(Note::NotWindows)
}

/// One signature in the report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SigReport {
    pub field: String,
    /// The object of the field, when there is one.
    pub field_id: Option<lopdf::ObjectId>,
    pub page: Option<usize>,
    pub sub_filter: String,
    pub name: Option<String>,
    pub reason: Option<String>,
    pub location: Option<String>,
    /// `/M` as written.
    pub date: Option<String>,
    pub docmdp: Option<u8>,
    pub certifying: bool,
    /// What the signature locks (#188), as the signed revision says it when it can be read.
    pub lock: Restriction,
    pub state: State,
    /// What the cryptography says of the signature itself.
    pub integrity: Integrity,
    /// Where the signed bytes end; `None` when the signature was not located in the file.
    pub signed_end: Option<usize>,
    /// Reasons of a bad state first, then remarks.
    pub notes: Vec<Note>,
    pub signer: Option<CertInfo>,
    /// The signing time the signer claims (message first, then `/M`), seconds since 1970.
    pub signing_time: Option<i64>,
    pub covers_whole_file: bool,
    pub bytes_after: usize,
    pub changes: Changes,
    /// What came after the signed range, as the state function saw it.
    pub later: Later,
}

/// The result for a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub file_len: usize,
    pub stamp: Stamp,
    pub signatures: Vec<SigReport>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VerifyError {
    Read(String),
    WrongPassword,
    Unreadable(String),
    /// The file was replaced while it was read.
    Changed,
}

/// Verifies every signature of a file on disk. Slow for a large file: not for the UI thread.
/// No network access: certificates are judged with what the system has in its caches.
pub fn verify_file(path: &Path, password: Option<&str>) -> Result<Report, VerifyError> {
    let before = file_stamp(path);
    let bytes = std::fs::read(path).map_err(|e| VerifyError::Read(e.to_string()))?;
    if file_stamp(path) != before {
        return Err(VerifyError::Changed);
    }
    let mut report = verify_bytes(&bytes, password)?;
    report.stamp = before;
    Ok(report)
}

/// [`verify_file`] for a file already read.
pub fn verify_bytes(bytes: &[u8], password: Option<&str>) -> Result<Report, VerifyError> {
    let loaded = signature::load(bytes, password).map_err(|e| match e {
        ScanError::WrongPassword => VerifyError::WrongPassword,
        ScanError::Unreadable(e) => VerifyError::Unreadable(e),
    })?;
    let (scan, tree) = signature::scan_with_tree(&loaded.doc, bytes, loaded.damaged);
    let mut whole = Whole {
        doc: &loaded.doc,
        tree,
        usage: OnceCell::new(),
        table: OnceCell::new(),
        between: Between::default(),
        revision: None,
        read: 0,
        examined: 0,
    };
    let signatures = scan
        .entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let mut ctx = Context {
                too_many: index >= MAX_VERIFIED,
                bytes,
                password,
                damaged: scan.damaged,
                doc_mdp: scan.doc_mdp,
                whole: &mut whole,
            };
            report_of(entry, &mut ctx)
        })
        .collect();
    Ok(Report {
        file_len: bytes.len(),
        stamp: None,
        signatures,
    })
}

/// More signatures than this are listed but not verified: each one hashes the whole file.
const MAX_VERIFIED: usize = 100;

/// Every signature has its own revision, and each is parsed and compared anew. After the first few
/// that ends when they held this much together (objects, and 64 bytes count as one).
const FREE_REVISIONS: usize = 8;
const MAX_EXAMINED: usize = 1_000_000;

/// A signed revision and what its signatures lock.
struct Revision {
    doc: lopdf::Document,
    damaged: bool,
    locks: DocumentLocks,
    usage: Usage,
}

/// Why a signed revision is not there.
enum Unread {
    Damaged,
    /// The password of the file does not open it.
    Password,
}

struct Context<'a, 'w> {
    too_many: bool,
    bytes: &'a [u8],
    password: Option<&'a str>,
    damaged: bool,
    doc_mdp: Option<u8>,
    whole: &'a mut Whole<'w>,
}

/// The whole file, and what is worked out for the first signature that needs it.
struct Whole<'a> {
    doc: &'a lopdf::Document,
    tree: Arc<FieldTree>,
    /// Who uses what.
    usage: OnceCell<Usage>,
    /// Whether all programs read its table alike.
    table: OnceCell<Plain<Table>>,
    /// The revisions without a signature, as far as they were needed.
    between: Between,
    /// The signed revision parsed last, with its end.
    revision: Option<(usize, Result<Revision, Unread>)>,
    /// How many revisions were parsed, and how much there was in them ([`MAX_EXAMINED`]).
    read: usize,
    examined: usize,
}

/// The tighter of two DocMDP levels.
fn tighter(a: Option<u8>, b: Option<u8>) -> Option<u8> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

fn report_of(entry: &SigEntry, ctx: &mut Context) -> SigReport {
    // `/P` of the lock holds after this signature only, not for the others.
    let docmdp = tighter(tighter(entry.docmdp, ctx.doc_mdp), entry.lock.p);
    let mut report = SigReport {
        field: entry.field.clone(),
        field_id: entry.field_id,
        page: entry.page,
        sub_filter: entry.sub_filter.clone(),
        name: entry.name.clone(),
        reason: entry.reason.clone(),
        location: entry.location.clone(),
        date: entry.date.clone(),
        docmdp,
        certifying: entry.certifying,
        lock: entry.lock.clone(),
        state: State::NotSigned,
        integrity: Integrity::Cannot,
        signed_end: None,
        notes: Vec::new(),
        signer: None,
        signing_time: entry.date.as_deref().and_then(pdf_date_to_unix),
        covers_whole_file: false,
        bytes_after: 0,
        changes: Changes::default(),
        later: Later::Nothing,
    };
    let mut facts = Facts {
        signed: true,
        shape: Shape::Fine,
        integrity: Integrity::Cannot,
        trust: Trust::Cannot,
        later: Later::Nothing,
    };
    match &entry.content {
        Content::Unsigned => facts.signed = false,
        Content::Invalid(s) => {
            facts.shape = Shape::Malformed;
            report.notes.push(Note::Structure(*s));
        }
        Content::Unsupported(u) => {
            facts.shape = Shape::Unsupported;
            report.notes.push(Note::Unsupported(u.clone()));
        }
        Content::Cms(located) if ctx.too_many => {
            report.signed_end = Some(located.covered.end);
            report.covers_whole_file = located.covers_whole_file;
            report.bytes_after = located.bytes_after;
            facts.later = Later::NotExamined;
            report
                .notes
                .push(Note::System("too many signatures".into()));
        }
        Content::Cms(located) => {
            report.signed_end = Some(located.covered.end);
            report.covers_whole_file = located.covers_whole_file;
            report.bytes_after = located.bytes_after;
            let (later, changes, notes) = later_changes(entry, located, &mut report, ctx);
            facts.later = later;
            report.changes = changes;
            if notes.contains(&Note::Structure(Structure::NotInSignedRevision)) {
                facts.shape = Shape::Malformed;
            }
            report.notes.extend(notes);
            if facts.shape == Shape::Fine {
                let answer = crypto(&CryptoInput {
                    bytes: ctx.bytes,
                    located,
                    sha1_message: entry.sub_filter == "adbe.pkcs7.sha1",
                    sub_filter: &entry.sub_filter,
                    claimed_time: report.signing_time,
                });
                facts.integrity = answer.integrity;
                facts.trust = answer.trust;
                report.signer = answer.signer;
                if answer.signing_time.is_some() {
                    report.signing_time = answer.signing_time;
                }
                report.notes.extend(answer.notes);
            }
        }
    }
    if facts.shape != Shape::Fine {
        report.signed_end = None;
    }
    report.integrity = facts.integrity;
    report.later = facts.later;
    report.state = derive(facts);
    report
}

/// Parses a signed revision.
fn read_revision(bytes: &[u8], password: Option<&str>) -> Result<Revision, Unread> {
    let signature::Loaded { doc, damaged } =
        signature::load(bytes, password).map_err(|e| match e {
            ScanError::WrongPassword => Unread::Password,
            ScanError::Unreadable(_) => Unread::Damaged,
        })?;
    // (Without a password an encrypted file is read as one without objects.)
    if doc.is_encrypted() {
        return Err(Unread::Password);
    }
    let locks = DocumentLocks::read(&doc);
    let usage = Usage::new(&doc, locks.tree());
    Ok(Revision {
        doc,
        damaged,
        locks,
        usage,
    })
}

/// What came after the signed range of `entry`. The rules of the signature (its lock, `/P`) are read
/// from the signed revision and put into `report`: the later part could say something looser.
fn later_changes(
    entry: &SigEntry,
    located: &Located,
    report: &mut SigReport,
    ctx: &mut Context,
) -> (Later, Changes, Vec<Note>) {
    let none = Changes::default();
    if located.covers_whole_file {
        return if ctx.damaged {
            (Later::NoChangeFound, none, vec![Note::Damaged])
        } else {
            (Later::Nothing, none, Vec::new())
        };
    }
    let not_examined = |why: String| {
        (
            Later::NotExamined,
            Changes::default(),
            vec![Note::NotExamined(why)],
        )
    };
    if ctx.damaged {
        return not_examined("the cross-reference table of the file was rebuilt".into());
    }
    let end = located.covered.end;
    let password = ctx.password;
    let bytes = ctx.bytes;
    let whole = &mut *ctx.whole;
    if whole.tree.cut {
        return not_examined("the form has too many fields or too long names".into());
    }
    if whole.revision.as_ref().is_none_or(|(at, _)| *at != end) {
        if whole.read >= FREE_REVISIONS && whole.examined >= MAX_EXAMINED {
            return not_examined("the file has too many signed revisions".into());
        }
        // (The old one goes first: two at a time are not needed.)
        whole.revision = None;
        let revision = read_revision(&bytes[..end], password);
        let objects = revision.as_ref().map_or(0, |r| r.doc.objects.len());
        whole.read += 1;
        whole.examined += objects + end / 64;
        whole.revision = Some((end, revision));
    }
    let Some((_, revision)) = &whole.revision else {
        return not_examined("the signed revision cannot be read".into());
    };
    let revision = match revision {
        Ok(revision) => revision,
        Err(Unread::Damaged) => {
            return not_examined("the signed revision cannot be read".into());
        }
        // The password opens the file, but not what was signed: the encryption was changed (#186).
        Err(Unread::Password) => {
            let why = "the signed revision has another password";
            return (
                Later::NotAllowed,
                signature_diff::other_encryption(),
                vec![Note::NotExamined(why.into())],
            );
        }
    };
    if revision.damaged {
        return not_examined("the signed revision has no usable cross-reference table".into());
    }
    // The signature dictionary must be part of the signed revision, unchanged.
    let in_revision = entry.dict_id.is_some_and(|id| {
        let before = revision.doc.objects.get(&id);
        before.is_some() && before == whole.doc.objects.get(&id)
    });
    if !in_revision {
        // With another key every text of the file reads differently, those of the signature too.
        let (later, changes) = if signature_diff::same_encryption(&revision.doc, whole.doc) {
            (Later::NotExamined, none)
        } else {
            (Later::NotAllowed, signature_diff::other_encryption())
        };
        return (
            later,
            changes,
            vec![Note::Structure(Structure::NotInSignedRevision)],
        );
    }
    // A signature that no field of the signed revision holds: what it locks is not known.
    let lock = entry
        .dict_id
        .and_then(|id| revision.locks.of_signature(id))
        .unwrap_or_else(Restriction::unclear);
    // The level the signed revision has: the later part may have made it looser.
    let level = entry
        .dict_id
        .and_then(|id| signature::level_in(&revision.doc, id));
    let docmdp = tighter(tighter(report.docmdp, level), lock.p);
    let signed = Side {
        doc: &revision.doc,
        usage: &revision.usage,
    };
    let full = Side {
        doc: whole.doc,
        usage: whole
            .usage
            .get_or_init(|| Usage::new(whole.doc, whole.tree.clone())),
    };
    let mut changes = signature_diff::compare(signed, full, &lock);
    report.docmdp = docmdp;
    // Changes that are not allowed are certain. That there are none of them is only when the pages
    // are drawn from the same file that was compared.
    if changes.all_allowed(docmdp) {
        let table = whole
            .table
            .get_or_init(|| signature_diff::plain_file(bytes, whole.doc));
        let rules = Rules {
            lock: &lock,
            docmdp,
        };
        let unexplained = table.as_ref().map_err(|why| *why).and_then(|table| {
            let update = signature_diff::read_alike(bytes, end, signed, full, table)?;
            let sides = (signed, full);
            whole
                .between
                .unexplained((bytes, password), sides, rules, &update, table)
        });
        match unexplained {
            Ok(orphans) => changes.unexplained(&orphans),
            Err(why) => {
                report.lock = lock;
                let notes = vec![Note::NotExamined(why.into())];
                return (Later::NotExamined, changes, notes);
            }
        }
    }
    report.lock = lock;
    let later = if changes.is_empty() {
        Later::NoChangeFound
    } else if changes.all_allowed(docmdp) {
        Later::Allowed
    } else {
        Later::NotAllowed
    };
    (later, changes, Vec::new())
}

// ---------------------------------------------------------------------------------------------
// The certificate chain: what the status bits of the system mean. Pure, so it is tested here.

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

/// The verdict for a chain built at the time of the check (`now`); when a certificate of it is
/// out of its time, `at_signing` builds the chain again at the time the signer claims and gives
/// its status (`None`: there is no such time). The claimed time can excuse nothing but the time:
/// every other error of the chain of now counts too (a revocation would disappear at a time before
/// it), and the result is at best [`Trust::Qualified`], because the signer chooses the claim.
pub fn judge_chain(now: u32, at_signing: impl FnOnce() -> Option<u32>) -> ChainVerdict {
    let (verdict, time_invalid) = judge(now);
    if !time_invalid {
        return verdict;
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
            let (mut earlier, still_invalid) = judge(status | (now & !trust_bits::NOT_TIME_VALID));
            if still_invalid {
                return not_valid(earlier);
            }
            if earlier.trust == Trust::Trusted {
                earlier.trust = Trust::Qualified;
            }
            earlier.notes.push(Note::ExpiredSince);
            earlier
        }
    }
}

/// Whether a certificate with these extended key usages may sign documents: no restriction, any
/// use, e-mail protection, or a use made for documents. A certificate of a web server, which
/// anybody gets for a domain, is not one.
pub fn signs_documents(usages: Option<&[String]>) -> bool {
    const FITTING: [&str; 5] = [
        "2.5.29.37.0",             // any use
        "1.3.6.1.5.5.7.3.4",       // e-mail protection
        "1.3.6.1.5.5.7.3.36",      // document signing (RFC 9336)
        "1.3.6.1.4.1.311.10.3.12", // document signing (Microsoft)
        "1.2.840.113583.1.1.5",    // authentic documents (Adobe)
    ];
    usages.is_none_or(|list| list.iter().any(|u| FITTING.contains(&u.as_str())))
}

/// Whether the digest is so weak that the signature proves nothing (MD2, MD4, MD5).
pub fn digest_is_broken(oid: &str) -> bool {
    matches!(
        oid,
        "1.2.840.113549.2.2" | "1.2.840.113549.2.4" | "1.2.840.113549.2.5"
    )
}

/// The name of a digest algorithm and whether it is weak (collisions are known).
pub fn digest_name(oid: &str) -> (String, bool) {
    match oid {
        "1.2.840.113549.2.2" => ("MD2".into(), true),
        "1.2.840.113549.2.4" => ("MD4".into(), true),
        "1.2.840.113549.2.5" => ("MD5".into(), true),
        "1.3.14.3.2.26" => ("SHA-1".into(), true),
        "2.16.840.1.101.3.4.2.4" => ("SHA-224".into(), false),
        "2.16.840.1.101.3.4.2.1" => ("SHA-256".into(), false),
        "2.16.840.1.101.3.4.2.2" => ("SHA-384".into(), false),
        "2.16.840.1.101.3.4.2.3" => ("SHA-512".into(), false),
        other => (other.to_owned(), false),
    }
}

#[cfg(test)]
#[path = "sigverify_tests.rs"]
mod tests;
