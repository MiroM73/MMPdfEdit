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
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use crate::pdf::edit::{Stamp, file_stamp};
use crate::pdf::field_lock::{DocumentLocks, Restriction};
use crate::pdf::signature::{
    self, Content, FieldTree, Located, ScanError, SigEntry, Structure, Unsupported,
    pdf_date_to_unix,
};
use crate::pdf::signature_diff::{self, Between, Changes, Plain, Rules, Side, Table, Usage, Work};
use crate::pdf::signature_raw;
use crate::timestamp::{self, TimeStamp};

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
    /// The certificate has expired since; it was valid at this time, which the time stamp proves.
    ExpiredSinceStamped(i64),
    /// With one of the two before: whether the certificate was revoked before it expired cannot be found
    /// out for certain any more.
    RevocationLost,
    /// The signer claims a time after the one of the time stamp.
    ClaimedAfterStamp,
    // Of a time stamp.
    /// Something else than a time stamp, or one that is not exactly as the standard says.
    NotATimeStamp,
    /// The time stamp of a signature was made for another one.
    StampOfAnother,
    /// Several time stamps in one signature (or an empty place for one): none was looked at.
    SeveralTimeStamps,
    /// The digest algorithm of what was stamped is not accepted.
    StampDigest(String),
    /// The certificate is not one of a time stamp server, or not of one only.
    StampUsage,
    /// The certificate does not mark that use as critical, as RFC 3161 demands (only a remark).
    StampUsageNotCritical,
    /// The time stated is still to come.
    StampInFuture,
    /// The file names a document time stamp as the signature that certifies it.
    StampAsCertification,
    /// The certificate of the time stamp server is out of its time now.
    StampExpired,
    /// The time stated is outside the time of the certificate of the server.
    StampOutsideCertificate,
    /// The file's structure was rebuilt; what is shown may differ from what other programs show.
    Damaged,
    /// The later revision could not be compared (reason).
    NotExamined(String),
    /// It was not compared because the file is too much work, perhaps on purpose.
    TooMuchWork,
}

fn not_examined(why: &str) -> Note {
    if why == signature_diff::TOO_MUCH {
        Note::TooMuchWork
    } else {
        Note::NotExamined(why.into())
    }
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
    /// The signing time of the message (a claim of the signer); for a document time stamp the time
    /// the server states.
    pub signing_time: Option<i64>,
    /// The time stamp in the signature.
    pub stamp: Option<TimeStamp>,
    pub notes: Vec<Note>,
}

impl Crypto {
    pub fn cannot(note: Note) -> Self {
        Self {
            integrity: Integrity::Cannot,
            trust: Trust::Cannot,
            signer: None,
            signing_time: None,
            stamp: None,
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

#[cfg_attr(not(windows), allow(dead_code))]
impl CryptoInput<'_> {
    /// The two signed parts of the file.
    pub fn ranges(&self) -> [&[u8]; 2] {
        let c = self.located.covered;
        [&self.bytes[..c.gap_start], &self.bytes[c.gap_end..c.end]]
    }
}

#[cfg(windows)]
pub(crate) fn crypto(input: &CryptoInput) -> Crypto {
    if input.sub_filter == timestamp::SUB_FILTER {
        crate::timestamp_win::verify_document(input)
    } else {
        crate::sigverify_win::verify(input)
    }
}

#[cfg(not(windows))]
fn crypto(_: &CryptoInput) -> Crypto {
    Crypto::cannot(Note::NotWindows)
}

/// One signature or document time stamp in the report.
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
    /// What it says of the certificate.
    pub trust: Trust,
    /// Where the signed bytes end; `None` when the signature was not located in the file.
    pub signed_end: Option<usize>,
    /// It is a document time stamp: `signer` is the server and `signing_time` the time it states. It
    /// says nothing about who made the document.
    pub document_stamp: bool,
    /// Reasons of a bad state first, then remarks.
    pub notes: Vec<Note>,
    pub signer: Option<CertInfo>,
    /// The signing time the signer claims (message first, then `/M`), seconds since 1970.
    pub signing_time: Option<i64>,
    /// The time stamp in the signature.
    pub stamp: Option<TimeStamp>,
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
    /// Signatures and time stamps whose bytes are in the file, but which the document does not list any
    /// more (#215). A program may have taken them out on purpose. They are not verified.
    pub lost: usize,
}

/// `held`: how many signatures and time stamps the bytes of the file hold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VerifyError {
    Read(String),
    WrongPassword {
        held: usize,
    },
    Unreadable {
        why: String,
        held: usize,
    },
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
    let gaps = signature_raw::signed_gaps(bytes);
    let held = gaps.len();
    let loaded = signature::load(bytes, password).map_err(|e| match e {
        ScanError::WrongPassword => VerifyError::WrongPassword { held },
        ScanError::Unreadable(why) => VerifyError::Unreadable { why, held },
    })?;
    let (scan, tree) = signature::scan_with_tree(&loaded.doc, bytes, loaded.damaged);
    let mut whole = Whole {
        doc: &loaded.doc,
        tree,
        usage: OnceCell::new(),
        table: OnceCell::new(),
        between: Between::default(),
        revision: None,
        work: Work::default(),
    };
    let listed: HashSet<_> = scan.entries.iter().filter_map(|e| e.gap).collect();
    let lost = gaps.iter().filter(|gap| !listed.contains(gap)).count();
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
        lost,
    })
}

/// More signatures than this are listed but not verified: each one hashes the whole file.
const MAX_VERIFIED: usize = 100;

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
    /// Too much work, or something else that makes it useless to go on.
    Refused(&'static str),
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
    usage: OnceCell<Plain<Usage>>,
    /// Whether all programs read its table alike.
    table: OnceCell<Plain<Table>>,
    /// The revisions without a signature, as far as they were needed.
    between: Between,
    /// The signed revision parsed last, with its end.
    revision: Option<(usize, Result<Revision, Unread>)>,
    /// What all revisions may cost together: each is parsed and compared anew.
    work: Work,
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
    let document_stamp = entry.sub_filter == timestamp::SUB_FILTER;
    let claimed = entry.date.as_deref().and_then(pdf_date_to_unix);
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
        // (A server certifies nothing. What `/P` forbids holds all the same.)
        certifying: entry.certifying && !document_stamp,
        lock: entry.lock.clone(),
        state: State::NotSigned,
        integrity: Integrity::Cannot,
        trust: Trust::Cannot,
        signed_end: None,
        document_stamp,
        notes: Vec::new(),
        signer: None,
        // (`/M` of a time stamp is written by anybody, its own time is in the token.)
        signing_time: claimed.filter(|_| !document_stamp),
        stamp: None,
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
            let kind = match u {
                Unsupported::SubFilter(name) => Unsupported::SubFilter(timestamp::brief(name)),
                other => other.clone(),
            };
            report.notes.push(Note::Unsupported(kind));
        }
        Content::Cms(located) | Content::TimeStamp(located) if ctx.too_many => {
            report.signed_end = Some(located.covered.end);
            report.covers_whole_file = located.covers_whole_file;
            report.bytes_after = located.bytes_after;
            facts.later = Later::NotExamined;
            report
                .notes
                .push(Note::System("too many signatures".into()));
        }
        Content::Cms(located) | Content::TimeStamp(located) => {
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
                report.stamp = answer.stamp;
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
    if entry.certifying && document_stamp {
        report.notes.push(Note::StampAsCertification);
    }
    report.integrity = facts.integrity;
    report.trust = facts.trust;
    report.later = facts.later;
    report.state = derive(facts);
    report
}

/// Parses a signed revision.
fn read_revision(
    bytes: &[u8],
    password: Option<&str>,
    work: &mut Work,
) -> Result<Revision, Unread> {
    let loaded = work.load(bytes, password).map_err(Unread::Refused)?;
    let (signature::Loaded { doc, damaged }, _) = loaded.map_err(|e| match e {
        ScanError::WrongPassword => Unread::Password,
        ScanError::Unreadable(_) => Unread::Damaged,
    })?;
    // (Without a password an encrypted file is read as one without objects.)
    if doc.is_encrypted() {
        return Err(Unread::Password);
    }
    let locks = DocumentLocks::read(&doc);
    work.spend(locks.work).map_err(Unread::Refused)?;
    let usage = Usage::new(&doc, locks.tree(), work).map_err(Unread::Refused)?;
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
    let unknown = |why: &str| {
        (
            Later::NotExamined,
            Changes::default(),
            vec![not_examined(why)],
        )
    };
    if ctx.damaged {
        return unknown("the cross-reference table of the file was rebuilt");
    }
    let end = located.covered.end;
    let password = ctx.password;
    let bytes = ctx.bytes;
    let whole = &mut *ctx.whole;
    if whole.tree.cut {
        return unknown("the form has too many fields or too long names");
    }
    if whole.revision.as_ref().is_none_or(|(at, _)| *at != end) {
        // (The old one goes first: two at a time are not needed.)
        whole.revision = None;
        let revision = read_revision(&bytes[..end], password, &mut whole.work);
        whole.revision = Some((end, revision));
    }
    let Some((_, revision)) = &whole.revision else {
        return unknown("the signed revision cannot be read");
    };
    let revision = match revision {
        Ok(revision) => revision,
        Err(Unread::Damaged) => {
            return unknown("the signed revision cannot be read");
        }
        Err(Unread::Refused(why)) => return unknown(why),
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
        return unknown("the signed revision has no usable cross-reference table");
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
    let work = &mut whole.work;
    let usage = whole
        .usage
        .get_or_init(|| Usage::new(whole.doc, whole.tree.clone(), work));
    let compared = usage.as_ref().map_err(|why| *why).and_then(|usage| {
        let doc = whole.doc;
        let full = Side { doc, usage };
        Ok((
            full,
            signature_diff::compare_within(signed, full, &lock, work)?,
        ))
    });
    report.docmdp = docmdp;
    let (full, mut changes) = match compared {
        Ok(compared) => compared,
        Err(why) => {
            report.lock = lock;
            return unknown(why);
        }
    };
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
            let update = signature_diff::read_alike(bytes, end, signed, full, &lock, table, work)?;
            let sides = (signed, full);
            whole
                .between
                .unexplained((bytes, password), sides, rules, (&update, table), work)
        });
        match unexplained {
            Ok(orphans) => changes.unexplained(&orphans),
            Err(why) => {
                report.lock = lock;
                let notes = vec![not_examined(why)];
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
        // (From the file: a name of any length.)
        other => (timestamp::brief(other), false),
    }
}

#[cfg(test)]
#[path = "sigverify_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "sigverify_lost_tests.rs"]
mod lost_tests;
