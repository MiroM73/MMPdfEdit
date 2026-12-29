//! The Signatures window (Protect → Signatures…, #109): every signature of the active document
//! with the result of its verification. The check reads the file **on disk** on a thread of its
//! own (it needs the whole file and the system's certificate functions) and never touches the
//! network; unsaved changes of the open document are not part of it, and the window says so.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

use lopdf::ObjectId;

use crate::app::lock_text::lock_text;
use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::pdf::edit::Stamp;
use crate::pdf::signature::{Structure, Unsupported};
use crate::pdf::signature_diff::ChangeKind;
use crate::signedversion::{self, Offer};
use crate::sigverify::{self, Later, Note, Report, SigReport, State, Trust, VerifyError};
use crate::timestamp::TimeStamp;

/// What the window shows for a document.
enum Outcome {
    Ready(Box<Report>),
    Failed(String),
}

#[derive(Default)]
pub(in crate::app) struct SignaturesDialog {
    /// The document the window was opened for; another one is checked in its turn.
    doc: Option<DocId>,
    /// A check is wanted in the next frame.
    start: bool,
    job: Option<Receiver<Result<Report, VerifyError>>>,
    outcome: Option<Outcome>,
}

enum Request {
    Again,
    Copy(String),
    Close,
    /// Sign this empty field (#190): the Sign Document window with it chosen.
    Sign(ObjectId),
    /// Show what this signature (its place in the report) covers (#173).
    Signed(usize),
}

/// What the window knows of the document it shows.
struct Subject {
    id: DocId,
    path: PathBuf,
    password: Option<String>,
    name: String,
    unsaved: bool,
    /// The file the open document was read from (or last saved to), when known.
    stamp: Stamp,
}

impl App {
    /// Protect → Signatures… (and a click on the "Signed" hint of the status bar).
    pub(in crate::app) fn open_signatures_dialog(&mut self) {
        if !self.signatures_win.is_open() {
            // A window that was closed starts a new check.
            self.signatures_dlg.doc = None;
        }
        self.signatures_win.open_from(self.win.id, false);
    }

    pub(in crate::app) fn signatures_window(&mut self, ctx: &egui::Context) {
        self.poll_signatures(ctx);
        if !self.signatures_win.is_open() {
            return;
        }
        let Some(subject) = self.signatures_subject() else {
            self.signatures_win.close();
            return;
        };
        if self.signatures_dlg.doc != Some(subject.id) {
            let dlg = &mut self.signatures_dlg;
            dlg.doc = Some(subject.id);
            dlg.job = None;
            dlg.outcome = None;
            // Also when the document lists none: it may have lost them (#215).
            dlg.start = true;
        }
        if self.signatures_dlg.start {
            self.signatures_dlg.start = false;
            self.start_signature_check(ctx, &subject);
        }
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("signatures.title"),
            default_size: [620.0, 520.0],
            min_size: [460.0, 300.0],
            on_top: false,
        };
        let mut window = std::mem::replace(&mut self.signatures_win, ToolWindow::new("signatures"));
        let mut state = std::mem::take(&mut self.cfg.signatures_window);
        let before = state.clone();
        let running = self.signatures_dlg.job.is_some();
        // The same condition as that of the command.
        let can_sign = crate::commands::can_sign(&self.command_state()) && !self.read_only_active();
        let cutting = self.cutting_signed();
        let outcome = self.signatures_dlg.outcome.take();
        let mut request = None;
        window.show(ctx, native, &spec, &mut state, |ui| {
            request = signatures_ui(ui, &subject, outcome.as_ref(), running, can_sign, cutting);
        });
        self.signatures_dlg.outcome = outcome;
        self.signatures_win = window;
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.signatures_window = state;
        match request {
            Some(Request::Again) => self.signatures_dlg.start = true,
            Some(Request::Copy(text)) => ctx.copy_text(text),
            Some(Request::Close) => self.signatures_win.close(),
            Some(Request::Sign(field)) => self.open_sign_dialog(Some(field)),
            Some(Request::Signed(index)) => self.request_signed_version(ctx, &subject, index),
            None => {}
        }
    }

    /// Opens what the signature `index` of the report covers (#173).
    fn request_signed_version(&mut self, ctx: &egui::Context, subject: &Subject, index: usize) {
        let Some(Outcome::Ready(report)) = &self.signatures_dlg.outcome else {
            return;
        };
        let Some(sig) = report.signatures.get(index) else {
            return;
        };
        let (end, verified) = match signedversion::offer(sig) {
            Offer::Verified(end) => (end, true),
            Offer::Unverified(end) => (end, false),
            Offer::No => return,
        };
        let wanted = signed_tab::Wanted {
            source: subject.path.clone(),
            password: subject.password.clone(),
            stamp: report.stamp,
            length: report.file_len,
            end,
            field: sig.field.clone(),
            verified,
        };
        self.open_signed_version(ctx, wanted);
    }

    fn signatures_subject(&self) -> Option<Subject> {
        let tab = self.active_tab()?;
        let doc = tab.doc.as_ref()?;
        let (path, password) = self.pdf.source_of(doc.id)?;
        Some(Subject {
            id: doc.id,
            name: tab.name(),
            path,
            password,
            unsaved: doc.edit.unsaved(),
            stamp: doc.edit.stamp,
        })
    }

    /// The check runs on a thread of its own; panics are caught and reported as a failure.
    fn start_signature_check(&mut self, ctx: &egui::Context, subject: &Subject) {
        let (tx, rx) = channel();
        let (path, password) = (subject.path.clone(), subject.password.clone());
        let repaint = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("signatures".into())
            .spawn(move || {
                let check = || sigverify::verify_file(&path, password.as_deref());
                let result =
                    catch_unwind(AssertUnwindSafe(check)).unwrap_or_else(|_| Err(internal_error()));
                let _ = tx.send(result);
                repaint.request_repaint();
            });
        let dlg = &mut self.signatures_dlg;
        match spawned {
            Ok(_) => {
                dlg.job = Some(rx);
                dlg.outcome = None;
            }
            Err(e) => dlg.outcome = Some(Outcome::Failed(e.to_string())),
        }
    }

    fn poll_signatures(&mut self, ctx: &egui::Context) {
        let dlg = &mut self.signatures_dlg;
        let Some(rx) = &dlg.job else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(150));
                return;
            }
            Err(TryRecvError::Disconnected) => Err(internal_error()),
        };
        dlg.job = None;
        dlg.outcome = Some(match result {
            Ok(report) => Outcome::Ready(Box::new(report)),
            Err(e) => Outcome::Failed(error_text(&e)),
        });
    }
}

fn internal_error() -> VerifyError {
    VerifyError::Unreadable {
        why: "internal error".into(),
        held: 0,
    }
}

/// What went wrong; also that the file holds signatures all the same (#215).
fn error_text(e: &VerifyError) -> String {
    let (text, held) = match e {
        VerifyError::Read(e) => (t!("signatures.err.read", error = e), 0),
        VerifyError::WrongPassword { held } => (t!("signatures.err.password"), *held),
        VerifyError::Unreadable { why, held } => {
            (t!("signatures.err.unreadable", error = why), *held)
        }
        VerifyError::Changed => (t!("signatures.err.changed"), 0),
    };
    if held == 0 {
        return text;
    }
    format!("{text}\n{}", t!("signatures.held", count = held))
}

/// What is said about the document as a whole: signatures it does not list any more (#215), with `true`,
/// or that there are none.
fn summary(report: &Report) -> Option<(String, bool)> {
    match (report.lost, report.signatures.len()) {
        (0, 0) => Some((t!("signatures.none"), false)),
        (0, _) => None,
        (lost, _) => Some((t!("signatures.lost", count = lost), true)),
    }
}

fn signatures_ui(
    ui: &mut egui::Ui,
    subject: &Subject,
    outcome: Option<&Outcome>,
    running: bool,
    can_sign: bool,
    cutting: bool,
) -> Option<Request> {
    let mut request = None;
    ui.label(t!("signatures.file", name = &subject.name));
    ui.add(egui::Label::new(egui::RichText::new(t!("signatures.disk_only")).weak()).wrap());
    if subject.unsaved {
        ui.colored_label(ui.visuals().warn_fg_color, t!("signatures.unsaved"));
    }
    // The object numbers of another file may mean something else.
    let stale = matches!(outcome, Some(Outcome::Ready(report))
        if report.stamp.is_some() && subject.stamp.is_some() && report.stamp != subject.stamp);
    if stale {
        ui.colored_label(ui.visuals().warn_fg_color, t!("signatures.file_changed"));
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        if ui
            .add_enabled(!running, egui::Button::new(t!("signatures.again")))
            .clicked()
        {
            request = Some(Request::Again);
        }
        if let Some(Outcome::Ready(report)) = outcome
            && ui.button(t!("signatures.copy")).clicked()
        {
            request = Some(Request::Copy(report_text(&subject.name, report)));
        }
        if running {
            ui.spinner();
            ui.label(t!("signatures.checking"));
        }
    });
    ui.separator();
    let sign_enabled = can_sign && !running && !stale;
    let height = (ui.available_height() - 34.0).max(60.0);
    egui::ScrollArea::vertical()
        .max_height(height)
        .auto_shrink([false, false])
        .show(ui, |ui| match outcome {
            _ if running => {}
            None => {}
            Some(Outcome::Failed(e)) => {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
            Some(Outcome::Ready(report)) => {
                if let Some((text, warning)) = summary(report) {
                    let mut text = egui::RichText::new(text);
                    if warning {
                        text = text.color(ui.visuals().warn_fg_color);
                    }
                    ui.add(egui::Label::new(text).wrap());
                    ui.add_space(4.0);
                }
                // The next ones are below the visible part: say how many there are.
                if report.signatures.len() > 1 {
                    ui.label(t!("signatures.count", count = report.signatures.len()));
                }
                for (i, sig) in report.signatures.iter().enumerate() {
                    let asked = signature_block(ui, i, sig, sign_enabled, !stale && !cutting);
                    request = asked.or(request.take());
                    ui.add_space(6.0);
                }
            }
        });
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if ui.button(t!("insert.close")).clicked() {
            request = Some(Request::Close);
        }
    });
    request
}

/// The look of a state: a symbol, so it does not depend on colour alone.
fn state_look(state: State, ui: &egui::Ui) -> (&'static str, egui::Color32) {
    let v = ui.visuals();
    match state {
        State::Valid => ("✔", egui::Color32::from_rgb(40, 150, 80)),
        State::Qualified | State::Extended | State::CannotVerify => ("⚠", v.warn_fg_color),
        State::UnknownSigner => ("?", v.warn_fg_color),
        State::Modified | State::Invalid => ("✖", v.error_fg_color),
        State::Unsupported => ("–", v.weak_text_color()),
        State::NotSigned => ("○", v.weak_text_color()),
    }
}

/// One signature; returns what the user wants: to sign the empty field, to see what was signed.
fn signature_block(
    ui: &mut egui::Ui,
    index: usize,
    sig: &SigReport,
    sign_enabled: bool,
    open_enabled: bool,
) -> Option<Request> {
    let mut request = None;
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let (symbol, color) = state_look(sig.state, ui);
        let title = if sig.field.is_empty() {
            t!("signatures.unnamed")
        } else {
            sig.field.clone()
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new(format!("{symbol} {}", t!(state_key(sig))))
                    .color(color)
                    .strong(),
            );
            ui.label(egui::RichText::new(title).weak());
        });
        ui.add(egui::Label::new(egui::RichText::new(t!(state_hint(sig))).weak()).wrap());
        // The state of an unknown signer does not say it by itself.
        if sig.later != Later::Nothing && sig.state != State::Extended {
            let warning = egui::RichText::new(t!(added_key(sig))).color(ui.visuals().warn_fg_color);
            ui.add(egui::Label::new(warning).wrap());
        }
        egui::Grid::new(("signature", index))
            .num_columns(2)
            .spacing([12.0, 4.0])
            .show(ui, |ui| {
                for (label, value) in lines(sig) {
                    ui.label(label);
                    ui.add(egui::Label::new(value).wrap());
                    ui.end_row();
                }
            });
        // Signing uses the certificates of Windows: no button elsewhere.
        if cfg!(windows)
            && sig.state == State::NotSigned
            && let Some(field) = sig.field_id
            && ui
                .add_enabled(sign_enabled, egui::Button::new(t!("signatures.sign")))
                .on_disabled_hover_text(t!("signatures.sign.unavailable"))
                .clicked()
        {
            request = Some(Request::Sign(field));
        }
        let hint = match signedversion::offer(sig) {
            Offer::No => return,
            Offer::Verified(_) => t!("signed.open.hint"),
            Offer::Unverified(_) => {
                format!("{}\n{}", t!("signed.open.hint"), t!("signed.unverified"))
            }
        };
        if ui
            .add_enabled(open_enabled, egui::Button::new(t!("signed.open")))
            .on_hover_text(hint)
            .on_disabled_hover_text(t!("signed.open.unavailable"))
            .clicked()
        {
            request = Some(Request::Signed(index));
        }
    });
    request
}

fn state_hint(sig: &SigReport) -> &'static str {
    match sig.state {
        State::Valid if sig.document_stamp => "signatures.stamp.hint.valid",
        State::Qualified if sig.document_stamp => "signatures.stamp.hint.qualified",
        State::Extended if sig.document_stamp && sig.trust == Trust::Trusted => {
            "signatures.stamp.hint.extended"
        }
        State::Extended if sig.document_stamp => "signatures.stamp.hint.extended_reserved",
        State::UnknownSigner if sig.document_stamp => {
            let has = |note| sig.notes.contains(&note);
            if has(Note::UntrustedRoot) || has(Note::PartialChain) {
                "signatures.stamp.hint.unknown"
            } else if has(Note::StampExpired) {
                "signatures.stamp.hint.expired"
            } else {
                "signatures.stamp.hint.no_proof"
            }
        }
        State::Modified if sig.document_stamp => "signatures.stamp.hint.modified",
        State::Invalid if sig.document_stamp => "signatures.stamp.hint.invalid",
        State::Valid => "signatures.hint.valid",
        State::Qualified => "signatures.hint.qualified",
        State::Extended => "signatures.hint.extended",
        State::UnknownSigner => "signatures.hint.unknown",
        State::Modified => "signatures.hint.modified",
        State::Invalid => "signatures.hint.invalid",
        State::Unsupported => "signatures.hint.unsupported",
        State::NotSigned => "signatures.hint.not_signed",
        State::CannotVerify => "signatures.hint.cannot",
    }
}

fn added_key(sig: &SigReport) -> &'static str {
    if sig.document_stamp {
        "signatures.stamp.added"
    } else {
        "signatures.added"
    }
}

/// The time a time stamp states and the name of its server.
pub(in crate::app::dialogs) fn stamp_line(stamp: &TimeStamp) -> String {
    let server = stamp.server.as_ref().map(|c| c.subject.as_str());
    t!(
        "signatures.stamp.line",
        time = stamp.time.map(time_text).unwrap_or_default(),
        server = server.unwrap_or_default()
    )
}

/// The time stamp of a signature: what it states, whether that counts, and the remarks.
fn stamp_text(stamp: &TimeStamp) -> String {
    let mut lines = Vec::new();
    if stamp.time.is_some() {
        lines.push(stamp_line(stamp));
    }
    if !stamp.proven {
        lines.push(t!("signatures.stamp.no_proof"));
    }
    lines.extend(stamp.notes.iter().map(note_text));
    lines.join("\n")
}

fn time_text(unix: i64) -> String {
    chrono::DateTime::from_timestamp(unix, 0)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

fn kind_text(kind: ChangeKind, count: usize) -> String {
    let key = match kind {
        ChangeKind::Signature => "signatures.kind.signature",
        ChangeKind::TimeStamp => "signatures.kind.timestamp",
        ChangeKind::Dss => "signatures.kind.dss",
        ChangeKind::FormFill => "signatures.kind.form",
        ChangeKind::Comment => "signatures.kind.comment",
        ChangeKind::Metadata => "signatures.kind.metadata",
        ChangeKind::LockedField => "signatures.kind.locked",
        ChangeKind::Other => "signatures.kind.other",
    };
    t!(key, count = count)
}

/// The label / value rows of one signature; the window and the copied report share them.
fn lines(sig: &SigReport) -> Vec<(String, String)> {
    let mut rows: Vec<(String, String)> = Vec::new();
    let mut add = |label: &str, value: String| {
        if !value.trim().is_empty() {
            rows.push((label.to_owned(), value));
        }
    };
    // What is written beside a document time stamp (a name, a reason) is not part of it: anybody can
    // have any file stamped, so it must not look like a signature of that name.
    let stamp = sig.document_stamp;
    if let Some(cert) = &sig.signer {
        let label = if stamp {
            t!("signatures.stamp.server")
        } else {
            t!("signatures.signer")
        };
        add(&label, cert.subject.clone());
        add(&t!("signatures.issuer"), cert.issuer.clone());
        if let (Some(from), Some(to)) = (cert.not_before, cert.not_after) {
            add(
                &t!("signatures.cert_valid"),
                t!(
                    "signatures.range",
                    from = time_text(from),
                    to = time_text(to)
                ),
            );
        }
        add(&t!("signatures.serial"), cert.serial.clone());
    }
    if let Some(name) = sig.name.as_ref().filter(|_| !stamp) {
        add(&t!("signatures.claimed_name"), name.clone());
    }
    if let Some(time) = sig.signing_time.filter(|_| stamp) {
        add(
            &t!("signatures.stamp.time"),
            t!("signatures.stamp.time_stated", time = time_text(time)),
        );
    } else if let Some(time) = sig.signing_time {
        add(
            &t!("signatures.time"),
            t!("signatures.time_claimed", time = time_text(time)),
        );
    }
    if let Some(stamp) = &sig.stamp {
        add(&t!("signatures.stamp"), stamp_text(stamp));
    }
    if !stamp {
        add(
            &t!("signatures.reason"),
            sig.reason.clone().unwrap_or_default(),
        );
        add(
            &t!("signatures.location"),
            sig.location.clone().unwrap_or_default(),
        );
    }
    if !sig.field.is_empty() {
        let page = sig
            .page
            .map(|p| t!("signatures.on_page", page = p + 1))
            .unwrap_or_default();
        add(
            &t!("signatures.field"),
            format!("{} {page}", sig.field).trim().to_owned(),
        );
    }
    if sig.state != State::NotSigned && sig.state != State::Unsupported {
        let covers = if sig.covers_whole_file {
            t!("signatures.covers_all")
        } else {
            t!("signatures.covers_part", bytes = sig.bytes_after)
        };
        add(&t!("signatures.covers"), covers);
    }
    // (A server certifies nothing, whatever the file says; the remarks tell.)
    if let Some(level) = sig.docmdp.filter(|_| !stamp) {
        let key = match level {
            1 => "signatures.docmdp.1",
            2 => "signatures.docmdp.2",
            _ => "signatures.docmdp.3",
        };
        let which = if sig.certifying {
            t!("signatures.certifying")
        } else if sig.lock.p == Some(level) {
            t!("signatures.restricted_lock")
        } else {
            t!("signatures.restricted")
        };
        add(&t!("signatures.docmdp"), format!("{which}: {}", t!(key)));
    }
    add(&t!("signatures.locks"), lock_text(&sig.lock));
    if !matches!(sig.later, Later::Nothing | Later::NotExamined) {
        let locked = sig.changes.counts.contains_key(&ChangeKind::LockedField);
        let verdict = t!(match sig.later {
            Later::Allowed => "signatures.later.found",
            Later::NotAllowed if sig.docmdp.is_some() || locked => "signatures.later.not_allowed",
            Later::NotAllowed => "signatures.later.found",
            _ => "signatures.later.nothing_found",
        });
        let list: Vec<String> = sig
            .changes
            .counts
            .iter()
            .map(|(k, n)| kind_text(*k, *n))
            .collect();
        let label = if stamp {
            t!("signatures.stamp.later")
        } else {
            t!("signatures.later")
        };
        add(
            &label,
            format!("{verdict}\n{}", list.join("\n")).trim().to_owned(),
        );
        add(&t!("signatures.details"), sig.changes.others.join("\n"));
    }
    let remarks: Vec<String> = sig.notes.iter().map(note_text).collect();
    add(&t!("signatures.remarks"), remarks.join("\n"));
    rows
}

pub(in crate::app::dialogs) fn note_text(note: &Note) -> String {
    match note {
        Note::Structure(s) => t!(match s {
            Structure::NoDictionary => "signatures.note.no_dictionary",
            Structure::NoByteRange => "signatures.note.no_byterange",
            Structure::ByteRangeMalformed => "signatures.note.byterange_malformed",
            Structure::ByteRangeOutsideFile => "signatures.note.byterange_outside",
            Structure::GapNotOneHexString => "signatures.note.gap",
            Structure::NoContents => "signatures.note.no_contents",
            Structure::ContentsDiffer => "signatures.note.contents_differ",
            Structure::BadBlob => "signatures.note.bad_blob",
            Structure::NotInSignedRevision => "signatures.note.not_in_revision",
        }),
        Note::Unsupported(Unsupported::IndefiniteLength) => t!("signatures.note.indefinite"),
        Note::Unsupported(Unsupported::SubFilter(name)) => {
            t!("signatures.note.subfilter", name = name)
        }
        Note::NotWindows => t!("signatures.note.not_windows"),
        Note::CmsUnreadable => t!("signatures.note.cms_unreadable"),
        Note::NoSignerCertificate => t!("signatures.note.no_signer_cert"),
        Note::MoreThanOneSigner => t!("signatures.note.multiple_signers"),
        Note::ContentInside => t!("signatures.note.content_inside"),
        Note::ContentType => t!("signatures.note.content_type"),
        Note::DigestAttribute => t!("signatures.note.digest_attribute"),
        Note::AnotherCertificate => t!("signatures.note.another_certificate"),
        Note::TooLarge => t!("signatures.note.too_large"),
        Note::IssuerSerial => t!("signatures.note.issuer_serial"),
        Note::SigningCertificateRest => t!("signatures.note.signing_certificate_rest"),
        Note::NoSigningCertificate => t!("signatures.note.no_signing_certificate"),
        Note::SigningCertificateNotChecked(name) => {
            t!("signatures.note.signing_certificate_hash", name = name)
        }
        Note::AlgorithmNotSupported => t!("signatures.note.algorithm"),
        Note::DigestMismatch => t!("signatures.note.digest_mismatch"),
        Note::ContentDigestMismatch => t!("signatures.note.content_digest_mismatch"),
        Note::System(what) => t!("signatures.note.system", what = what),
        Note::UntrustedRoot => t!("signatures.note.untrusted_root"),
        Note::PartialChain => t!("signatures.note.partial_chain"),
        Note::Revoked => t!("signatures.note.revoked"),
        Note::NotTrusted(code) => t!("signatures.note.not_trusted", code = code),
        Note::ExplicitDistrust => t!("signatures.note.distrust"),
        Note::KeyUsage => t!("signatures.note.key_usage"),
        Note::NotValidAtSigning => t!("signatures.note.not_valid_at_signing"),
        Note::WeakDigest(name) => t!("signatures.note.weak_digest", name = name),
        Note::RevocationNotChecked => t!("signatures.note.revocation"),
        Note::ExpiredSince => t!("signatures.note.expired_since"),
        Note::ExpiredSinceStamped(time) => {
            t!("signatures.note.expired_stamped", time = time_text(*time))
        }
        Note::RevocationLost => t!("signatures.note.revocation_lost"),
        Note::StampUsageNotCritical => t!("signatures.note.stamp_usage_not_critical"),
        Note::StampInFuture => t!("signatures.note.stamp_in_future"),
        Note::StampAsCertification => t!("signatures.note.stamp_as_certification"),
        Note::ClaimedAfterStamp => t!("signatures.note.claimed_after_stamp"),
        Note::NotATimeStamp => t!("signatures.note.not_a_stamp"),
        Note::StampOfAnother => t!("signatures.note.stamp_of_another"),
        Note::SeveralTimeStamps => t!("signatures.note.several_stamps"),
        Note::StampDigest(name) => t!("signatures.note.stamp_digest", name = name),
        Note::StampUsage => t!("signatures.note.stamp_usage"),
        Note::StampExpired => t!("signatures.note.stamp_expired"),
        Note::StampOutsideCertificate => t!("signatures.note.stamp_outside"),
        Note::Damaged => t!("signatures.note.damaged"),
        Note::TooMuchWork => t!("signatures.note.too_much_work"),
        Note::NotExamined(why) => t!("signatures.note.not_examined", why = why),
    }
}

/// The report as plain text, for the clipboard.
fn report_text(name: &str, report: &Report) -> String {
    let mut out = format!("{}\n", t!("signatures.file", name = name));
    out.push_str(&t!("signatures.disk_only"));
    out.push('\n');
    if let Some((text, _)) = summary(report) {
        out.push_str(&format!("\n{text}\n"));
    }
    for (i, sig) in report.signatures.iter().enumerate() {
        let symbol = if sig.state == State::Valid { "+" } else { "-" };
        let title = if sig.field.is_empty() {
            t!("signatures.unnamed")
        } else {
            sig.field.clone()
        };
        out.push_str(&format!(
            "\n#{} {title}: [{symbol}] {}\n",
            i + 1,
            t!(state_key(sig))
        ));
        if sig.later != Later::Nothing {
            out.push_str(&format!("  {}\n", t!(added_key(sig))));
        }
        for (label, value) in lines(sig) {
            out.push_str(&format!("  {label}: {}\n", value.replace('\n', "\n    ")));
        }
    }
    out
}

fn state_key(sig: &SigReport) -> &'static str {
    match sig.state {
        State::Valid if sig.document_stamp => "signatures.stamp.state.valid",
        State::Qualified if sig.document_stamp => "signatures.stamp.state.qualified",
        State::Extended if sig.document_stamp => "signatures.stamp.state.extended",
        State::UnknownSigner if sig.document_stamp => "signatures.stamp.state.unknown",
        State::Modified if sig.document_stamp => "signatures.stamp.state.modified",
        State::Invalid if sig.document_stamp => "signatures.stamp.state.invalid",
        State::CannotVerify if sig.document_stamp => "signatures.stamp.state.cannot",
        State::Valid => "signatures.state.valid",
        State::Qualified => "signatures.state.qualified",
        State::Extended => "signatures.state.extended",
        State::UnknownSigner => "signatures.state.unknown",
        State::Modified => "signatures.state.modified",
        State::Invalid => "signatures.state.invalid",
        State::Unsupported => "signatures.state.unsupported",
        State::NotSigned => "signatures.state.not_signed",
        State::CannotVerify => "signatures.state.cannot",
    }
}

#[cfg(test)]
#[path = "signatures_tests.rs"]
mod tests;
