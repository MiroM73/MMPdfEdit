//! Signing a document (#110), the flow around the core (`pdf/edit/sign.rs`): what the window asks
//! for and the thread that does it. The signed file is made in memory, **checked before it is
//! written** (the verifier of #109 reads it and PDFium opens it with the same pages) and written
//! atomically into a new file; the open document is never changed.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use crate::pdf::DocId;
use crate::pdf::edit::sign::{SignError, SignSpec, Signer, Target, prepare, seal};
use crate::pdf::edit::sign_look::Look;
use crate::pdf::inmemory::Engine;
use crate::pdf::picture::EncodedImage;
use crate::pdf::protocol::CancelToken;
use crate::sigverify::{self, Later, State};
use crate::t;
use crate::timestamp::TimeStamp;

/// The longest side of a picture in the appearance (pixels).
const PICTURE_SIDE: u32 = 600;

/// A certificate the user can sign with, as the window shows it.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CertEntry {
    /// SHA-1 of the certificate: how the choice is remembered.
    pub thumbprint: Vec<u8>,
    pub subject: String,
    pub issuer: String,
    /// Unix seconds.
    pub not_before: i64,
    pub not_after: i64,
    pub smart_card: bool,
    /// Windows trusts the chain (as far as it can see without the network).
    pub trusted: bool,
    /// Its key usage lets it sign documents.
    pub fits: bool,
}

impl CertEntry {
    /// Whether it may be chosen at `now` (Unix seconds).
    pub fn usable(&self, now: i64) -> bool {
        self.fits && self.not_before <= now && now <= self.not_after
    }
}

/// The certificates of the current user with a private key. Slow with a smart card: not for the
/// UI thread.
pub fn certificates() -> Result<Vec<CertEntry>, SignError> {
    #[cfg(windows)]
    {
        crate::sign_win::certificates()
    }
    #[cfg(not(windows))]
    {
        Err(SignError::Signer(t!("tabmenu.windows_only")))
    }
}

/// The thumbprint as text, the way it is kept in the settings.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect()
}

/// What to sign and how.
#[derive(Clone, Debug)]
// Who signs is Windows only.
#[cfg_attr(not(windows), allow(dead_code))]
pub struct Request {
    pub doc: DocId,
    /// The file of the tab.
    pub source: PathBuf,
    pub target: PathBuf,
    /// Pages of the open document, to compare with the signed file.
    pub pages: usize,
    /// [`hex`] of the certificate.
    pub thumbprint: String,
    /// The window a PIN prompt belongs to.
    pub window: isize,
    pub place: Target,
    pub visible: bool,
    pub reason: String,
    pub location: String,
    pub contact: String,
    pub picture: Option<PathBuf>,
    pub certify: Option<u8>,
    /// The server that is asked for a time stamp of the signature (#173); `None`: no server is.
    pub time_stamp: Option<String>,
}

/// What the window and the thread that signs tell each other.
#[derive(Debug, Default)]
pub struct Control {
    /// Stops the signing before the file is written.
    pub cancel: AtomicBool,
    /// The thread waits for the time stamp server.
    pub waiting: AtomicBool,
}

#[derive(Debug, PartialEq)]
pub enum Failure {
    Sign(SignError),
    /// The file on disk is not the document that is open.
    Changed,
    Picture(String),
    /// The result did not pass the check; nothing was written.
    Check(String),
    Write(String),
    Read(String),
}

impl From<SignError> for Failure {
    fn from(e: SignError) -> Self {
        Self::Sign(e)
    }
}

/// A signed file that was written.
#[derive(Debug)]
pub struct Done {
    pub path: PathBuf,
    pub state: State,
    /// The time stamp that was asked for.
    pub stamp: Option<TimeStamp>,
}

/// What the check says of the new signature.
#[derive(Debug, PartialEq)]
struct Checked {
    state: State,
    stamp: Option<TimeStamp>,
}

/// The text of the date of the appearance: the instant of `/M` in the local zone.
fn shown_time(time: SystemTime) -> String {
    let local: chrono::DateTime<chrono::Local> = time.into();
    local.format("%Y-%m-%d %H:%M %:z").to_string()
}

/// The lines of a visible signature.
pub fn lines(name: &str, time: SystemTime, reason: &str, location: &str) -> Vec<String> {
    let mut lines = vec![
        t!("sign.look.by", name = name),
        t!("sign.look.date", date = shown_time(time)),
    ];
    if !reason.is_empty() {
        lines.push(t!("sign.look.reason", reason = reason));
    }
    if !location.is_empty() {
        lines.push(t!("sign.look.location", location = location));
    }
    lines
}

/// The font of the appearance: Ubuntu Light, which the program carries (it has the Latin, Greek and
/// Cyrillic letters and may be embedded).
fn look_font() -> Result<crate::pdf::appearance::Font, Failure> {
    let fonts = eframe::egui::FontDefinitions::default();
    let data = fonts.font_data["Ubuntu-Light"].font.as_ref().as_ref();
    crate::pdf::appearance::Font::new(Arc::new(data.to_vec()), 0)
        .map_err(|e| Failure::Sign(SignError::Write(format!("{e:?}"))))
}

/// The signer of the chosen certificate and the name it signs with.
fn signer(request: &Request) -> Result<(Box<dyn Signer>, String), Failure> {
    #[cfg(windows)]
    {
        let thumb = request.thumbprint.as_bytes().chunks(2);
        let thumb: Vec<u8> = thumb
            .filter_map(|p| u8::from_str_radix(std::str::from_utf8(p).ok()?, 16).ok())
            .collect();
        let signer = crate::sign_win::WinSigner::from_store(&thumb, request.window)?;
        let name = signer.subject();
        Ok((Box::new(signer), name))
    }
    #[cfg(not(windows))]
    {
        let _ = request;
        Err(SignError::Signer(t!("tabmenu.windows_only")).into())
    }
}

/// The signer of the request, with a time stamp for its signature when one is asked for.
#[cfg_attr(not(windows), allow(unused_variables))]
fn with_stamp(
    request: &Request,
    control: &Control,
    signer: &dyn Signer,
    sign: impl FnOnce(&dyn Signer) -> Result<Vec<u8>, SignError>,
) -> Result<Vec<u8>, SignError> {
    match &request.time_stamp {
        None => sign(signer),
        #[cfg(windows)]
        Some(url) => sign(&crate::stamping_win::Stamping {
            signer,
            url,
            cancel: &control.cancel,
            waiting: &control.waiting,
        }),
        #[cfg(not(windows))]
        Some(_) => Err(SignError::Signer(t!("tabmenu.windows_only"))),
    }
}

/// Makes and checks the signed bytes of `bytes`; `password` opens an encrypted document.
fn signed(
    bytes: &[u8],
    password: Option<&str>,
    request: &Request,
    signer: &dyn Signer,
    name: String,
    control: &Control,
) -> Result<(Vec<u8>, Checked), Failure> {
    let time = SystemTime::now();
    let look = if request.visible {
        let picture = match &request.picture {
            Some(path) => {
                let data = std::fs::read(path).map_err(|e| Failure::Picture(e.to_string()))?;
                let picture = EncodedImage::from_file(data, PICTURE_SIDE)
                    .map_err(|e| Failure::Picture(format!("{e:?}")))?;
                Some(Arc::new(picture))
            }
            None => None,
        };
        Some(Look {
            font: look_font()?,
            lines: lines(&name, time, &request.reason, &request.location),
            picture,
        })
    } else {
        None
    };
    let spec = SignSpec {
        target: request.place.clone(),
        name,
        reason: request.reason.clone(),
        location: request.location.clone(),
        contact: request.contact.clone(),
        time,
        certify: request.certify,
        look,
    };
    let out = with_stamp(request, control, signer, |signer| {
        seal(prepare(bytes, password, &spec, signer.reserve())?, signer)
    })?;
    let checked = check(bytes, &out, password)?;
    // The time stamp that was asked for is there and right; whether the server is trusted is said.
    let stamped = checked.stamp.as_ref().is_some_and(|s| s.time.is_some());
    if stamped != request.time_stamp.is_some() {
        return Err(Failure::Check(format!("time stamp: {:?}", checked.stamp)));
    }
    Ok((out, checked))
}

/// The verifier reads the result: the new signature covers the file and is not damaged, and no
/// signature the file had before got worse.
fn check(before: &[u8], out: &[u8], password: Option<&str>) -> Result<Checked, Failure> {
    let verify = |bytes: &[u8]| {
        sigverify::verify_bytes(bytes, password).map_err(|e| Failure::Check(format!("{e:?}")))
    };
    let report = verify(out)?;
    let bad = |s: &sigverify::SigReport| {
        matches!(s.state, State::Modified | State::Invalid) || s.later == Later::NotAllowed
    };
    for old in verify(before)?.signatures.iter().filter(|s| !bad(s)) {
        let now = report.signatures.iter().find(|s| s.field == old.field);
        if let Some(now) = now.filter(|s| bad(s)) {
            return Err(Failure::Check(format!(
                "the signature {} would be broken: {:?}",
                old.field, now.changes
            )));
        }
    }
    let new = report
        .signatures
        .iter()
        .find(|s| s.covers_whole_file && !s.document_stamp)
        .ok_or_else(|| Failure::Check("no signature covers the file".into()))?;
    match new.state {
        State::Valid | State::Qualified | State::UnknownSigner => Ok(Checked {
            state: new.state,
            stamp: new.stamp.clone(),
        }),
        other => Err(Failure::Check(format!("{other:?} {:?}", new.notes))),
    }
}

/// Signs and writes. Runs on a thread of its own; `control.cancel` stops it before the file is
/// written.
pub fn run(engine: &Engine, request: &Request, control: &Control) -> Result<Done, Failure> {
    let token = CancelToken::default();
    let snapshot = engine
        .snapshot(request.doc, &token)
        .map_err(|e| Failure::Read(e.to_string()))?;
    let bytes = snapshot.bytes().map_err(|e| Failure::Read(e.to_string()))?;
    unchanged(&request.source, &bytes)?;
    let password = snapshot.password.as_ref().map(|p| p.0.as_str());
    let (signer, name) = signer(request)?;
    let (out, checked) = signed(&bytes, password, request, signer.as_ref(), name, control)?;
    let out = Arc::new(out);
    let opened = engine
        .open(out.clone(), password, &token)
        .map_err(|e| Failure::Check(e.to_string()))?;
    if opened.pages != request.pages {
        return Err(Failure::Check("the page count differs".into()));
    }
    drop(opened);
    if control.cancel.load(Ordering::Relaxed) {
        return Err(SignError::Cancelled.into());
    }
    let content = crate::save::Content::Bytes(Arc::unwrap_or_clone(out));
    crate::save::write(&request.target, &content, None)
        .map_err(|e| Failure::Write(e.to_string()))?;
    Ok(Done {
        path: request.target.clone(),
        state: checked.state,
        stamp: checked.stamp,
    })
}

/// The file on disk is the document of the tab, byte for byte.
fn unchanged(source: &Path, bytes: &[u8]) -> Result<(), Failure> {
    let disk = std::fs::read(source).map_err(|e| Failure::Read(e.to_string()))?;
    if disk == bytes {
        Ok(())
    } else {
        Err(Failure::Changed)
    }
}

#[cfg(test)]
#[cfg(windows)]
mod tests {
    use super::*;
    use crate::pdf::edit::EditSession;
    use crate::pdf::edit::tests::{document, saved};
    use crate::sign_win::tests::{Kind, test_signer};

    /// Signs without a word from the window.
    fn signed(
        bytes: &[u8],
        password: Option<&str>,
        request: &Request,
        signer: &dyn Signer,
        name: String,
    ) -> Result<(Vec<u8>, State), Failure> {
        super::signed(bytes, password, request, signer, name, &Control::default())
            .map(|(out, checked)| (out, checked.state))
    }

    pub(super) fn request(visible: bool) -> Request {
        Request {
            doc: 1,
            source: PathBuf::new(),
            target: PathBuf::new(),
            pages: 1,
            thumbprint: String::new(),
            window: 0,
            place: Target::New {
                page: 0,
                rect: visible.then_some(crate::pdf::text::TextRect {
                    x0: 20.0,
                    y0: 20.0,
                    x1: 200.0,
                    y1: 90.0,
                }),
            },
            visible,
            reason: "Súhlasím".into(),
            location: "Žilina".into(),
            contact: String::new(),
            picture: None,
            certify: None,
            time_stamp: None,
        }
    }

    #[test]
    fn a_visible_signature_passes_its_own_check() {
        let signer = test_signer("Ján Test", Kind::Rsa);
        let base = saved(document(1, 0));
        let (out, state) = signed(&base, None, &request(true), &signer, "Ján Test".into()).unwrap();
        assert_eq!(state, State::UnknownSigner);
        assert!(out.starts_with(&base));
    }

    #[test]
    fn a_second_visible_signature_passes_the_check() {
        let first = test_signer("First", Kind::Rsa);
        let second = test_signer("Second", Kind::Ecdsa);
        let base = saved(document(1, 0));
        let (once, _) = signed(&base, None, &request(true), &first, "First".into()).unwrap();
        signed(&once, None, &request(true), &second, "Second".into()).unwrap();
        // And with a trusted first one, which the second makes "extended".
        let _root = crate::sigverify_win::tests::TrustedRoot::new(&first.certificate());
        signed(&once, None, &request(true), &second, "Second".into()).unwrap();
    }

    /// Two people sign one form, each with a field that locks a part of it (#188): the first
    /// signature passes the check of the second, and the locked signature field is refused.
    #[test]
    fn two_people_sign_a_form_with_locks() {
        use crate::pdf::edit::sign::places;
        let form = std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/signatures/signed_locked_one.pdf"),
        )
        .unwrap();
        let signer = test_signer("Second", Kind::Ecdsa);
        let mut request = request(true);
        request.place = Target::Field(places(&form, None).unwrap().fields[0].id);
        let (out, _) = signed(&form, None, &request, &signer, "Second".into()).unwrap();
        let report = sigverify::verify_bytes(&out, None).unwrap();
        assert_eq!(report.signatures[0].later, Later::Allowed);
        assert!(report.signatures[1].covers_whole_file);
        assert!(report.signatures[1].lock.covers("note"));
        // A result in which a locked field changed is not written.
        let forged = std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/signatures/attacks/40_locked_field_filled.pdf"),
        )
        .unwrap();
        let refused = check(&form, &forged, None).unwrap_err();
        assert!(
            matches!(&refused, Failure::Check(why) if why.contains("First")),
            "{refused:?}"
        );
    }

    /// An encrypted document (#186): the signature of Windows passes the check with the password it
    /// was opened with, a second one too, and PDFium opens the result with it.
    #[test]
    fn an_encrypted_document_is_signed_and_passes_the_check() {
        use crate::pdf::edit::sign_encrypted_tests::{Cipher, protected};
        use crate::pdf::edit::tests::look;
        let first = test_signer("Ján Test", Kind::Rsa);
        let second = test_signer("Second", Kind::Ecdsa);
        let all = lopdf::Permissions::all();
        for cipher in [Cipher::Rc4, Cipher::Aes128, Cipher::Aes256] {
            for (user, password) in [
                ("heslo", Some("heslo")),
                ("heslo", Some("owner")),
                ("", None),
            ] {
                let base = protected(cipher, user, all, false);
                let (once, state) =
                    signed(&base, password, &request(true), &first, "Ján Test".into()).unwrap();
                assert_eq!(state, State::UnknownSigner);
                let (twice, state) =
                    signed(&once, password, &request(true), &second, "Second".into()).unwrap();
                assert_eq!(state, State::UnknownSigner);
                let report = sigverify::verify_bytes(&twice, password).unwrap();
                let found: Vec<_> = report
                    .signatures
                    .iter()
                    .filter(|s| s.state != State::NotSigned)
                    .collect();
                assert_eq!(found.len(), 2);
                assert_eq!(found[0].later, Later::Allowed, "{:?}", found[0].changes);
                assert_eq!(found[0].name.as_deref(), Some("Ján Test"));
                assert_eq!(found[0].reason.as_deref(), Some("Súhlasím"));
                if let Some(seen) = look(&twice, password, 0) {
                    assert_eq!((seen.pages, seen.annots), (1, 3));
                    assert!(seen.drawn != look(&base, password, 0).unwrap().drawn);
                }
                // With one byte changed it is not intact any more.
                let mut bad = once.clone();
                bad[base.len() / 2] ^= 1;
                assert!(check(&base, &bad, password).is_err());
            }
        }
        let base = protected(Cipher::Aes256, "heslo", all, false);
        for password in [None, Some("zle")] {
            assert_eq!(
                signed(&base, password, &request(true), &first, String::new()).unwrap_err(),
                Failure::Sign(SignError::Password)
            );
        }
    }

    /// A later update that opens the permissions or changes the passwords is never an allowed change
    /// (#186), whichever password the file is opened with; a comment still is.
    #[test]
    fn a_later_change_of_the_encryption_is_not_allowed() {
        use crate::pdf::edit::sign_encrypted_tests::{Cipher, protected, read, state};
        use crate::pdf::edit::tests::{note, session, whole};
        use lopdf::Permissions;
        let signer = test_signer("First", Kind::Ecdsa);
        for cipher in [Cipher::Rc4, Cipher::Aes256] {
            let base = protected(cipher, "heslo", Permissions::PRINTABLE, false);
            let request = request(true);
            let (once, _) =
                signed(&base, Some("owner"), &request, &signer, "First".into()).unwrap();
            let doc = read(&once, Some("heslo"));
            let id = doc.encryption_state.as_ref().unwrap();
            let id = id.encrypt_object_id().unwrap().0;
            let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap().0;
            // The new user password and permissions.
            for (user, allowed) in [
                ("heslo", Permissions::all()),
                ("ine", Permissions::PRINTABLE),
                ("", Permissions::PRINTABLE),
            ] {
                let forged = state(&doc, cipher, user, allowed).encode().unwrap();
                let mut out = once.clone();
                let at = out.len() + 1;
                out.extend(format!("\n{id} 0 obj\n").bytes());
                lopdf::Writer::write_object(&mut out, &forged.into()).unwrap();
                out.extend(b"\nendobj\n");
                let xref = out.len();
                out.extend(
                    format!(
                        "xref\n{id} 1\n{at:010} 00000 n \ntrailer\n<</Size {}/Root {root} 0 R\
                         /Encrypt {id} 0 R/Prev {}/ID[<07070707070707070707070707070707>\
                         <07070707070707070707070707070707>]>>\nstartxref\n{xref}\n%%EOF\n",
                        doc.max_id + 1,
                        doc.xref_start
                    )
                    .bytes(),
                );
                for password in [Some(user).filter(|u| !u.is_empty()), Some("owner")] {
                    let case = format!("{cipher:?} {user:?} {password:?}");
                    let report = sigverify::verify_bytes(&out, password).unwrap();
                    let found = report
                        .signatures
                        .iter()
                        .find(|s| s.state != State::NotSigned);
                    let found = found.unwrap();
                    assert_eq!(found.later, Later::NotAllowed, "{case}");
                    assert!(
                        found
                            .changes
                            .others
                            .iter()
                            .any(|o| o.contains("encryption")),
                        "{case}: {:?}",
                        found.changes
                    );
                }
            }
        }
        let base = protected(Cipher::Aes256, "heslo", Permissions::all(), false);
        let (once, _) = signed(
            &base,
            Some("heslo"),
            &request(true),
            &signer,
            "First".into(),
        )
        .unwrap();
        let mut later = session(&once, Some("heslo"));
        later.apply(None, Some(note(0, "later"))).unwrap();
        let report = sigverify::verify_bytes(&whole(&mut later), Some("heslo")).unwrap();
        let found = report
            .signatures
            .iter()
            .find(|s| s.state != State::NotSigned);
        assert_eq!(found.unwrap().later, Later::Allowed);
    }

    /// Files for a look in other programs: `MMPDFEDIT_SIGN_DUMP=<folder> cargo test -- --ignored
    /// samples_of_signed_encrypted_documents`. The certificate exists only in memory.
    #[test]
    #[ignore = "writes files"]
    fn samples_of_signed_encrypted_documents() {
        use crate::pdf::edit::sign_encrypted_tests::{Cipher, protected};
        let dir = PathBuf::from(std::env::var_os("MMPDFEDIT_SIGN_DUMP").expect("a folder"));
        std::fs::create_dir_all(&dir).unwrap();
        let signer = test_signer("MM PdfEdit Test", Kind::Rsa);
        let all = lopdf::Permissions::all();
        for (name, cipher) in [
            ("rc4", Cipher::Rc4),
            ("aes128", Cipher::Aes128),
            ("aes256", Cipher::Aes256),
        ] {
            for modern in [false, true] {
                let base = protected(cipher, "test", all, modern);
                let mut request = request(true);
                let sign = |bytes: &[u8], request: &Request| {
                    let name = "MM PdfEdit Test".into();
                    signed(bytes, Some("test"), request, &signer, name)
                        .unwrap()
                        .0
                };
                let once = sign(&base, &request);
                request.visible = false;
                request.place = Target::New {
                    page: 0,
                    rect: None,
                };
                let twice = sign(&once, &request);
                let kind = if modern { "xrefstream" } else { "table" };
                std::fs::write(dir.join(format!("{name}_{kind}.pdf")), &once).unwrap();
                std::fs::write(dir.join(format!("{name}_{kind}_two.pdf")), &twice).unwrap();
            }
        }
    }

    /// Nothing the program does afterwards writes into a signed file: a session of it has nothing
    /// to save.
    #[test]
    fn a_signed_file_opened_again_has_nothing_to_save() {
        let signer = test_signer("Ján Test", Kind::Ecdsa);
        let base = saved(document(1, 0));
        let (out, _) = signed(&base, None, &request(false), &signer, "Ján Test".into()).unwrap();
        let mut session = EditSession::load(out.clone(), None).unwrap();
        assert!(session.tail().unwrap().bytes.is_empty());
    }

    #[test]
    fn a_changed_file_is_not_signed() {
        let path = std::env::temp_dir().join(format!("mmpdfedit-sign-{}.pdf", std::process::id()));
        std::fs::write(&path, b"one").unwrap();
        assert_eq!(unchanged(&path, b"one"), Ok(()));
        assert_eq!(unchanged(&path, b"two"), Err(Failure::Changed));
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn the_lines_name_what_was_filled_in() {
        let lines = lines("Ján", SystemTime::UNIX_EPOCH, "", "Žilina");
        assert_eq!(lines.len(), 3);
        assert!(lines[0].contains("Ján") && lines[2].contains("Žilina"));
    }

    #[test]
    fn a_thumbprint_reads_as_hex() {
        assert_eq!(hex(&[0x0A, 0xFF]), "0AFF");
    }
}

#[cfg(test)]
#[cfg(windows)]
#[path = "signing_stamp_tests.rs"]
mod stamp_tests;
