//! The window of Protect → Sign Document… (#110): the certificate, the look and the place of a
//! signature, and the signing itself on a thread (`signing.rs`). The open document is not changed;
//! the signed file is a new one, which the window offers to open.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lopdf::ObjectId;

use crate::app::lock_text::{blocked_text, lock_text};
use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::config::SignSettings;
use crate::editing::Phase as Session;
use crate::pdf::Rights;
use crate::pdf::edit::sign::{EmptyField, Places, SignError, Target, places};
use crate::pdf::edit::sign_rights::{Forbidden, SignRights};
use crate::pdf::field_lock::Blocked;
use crate::pdf::protocol::CancelToken;
use crate::pdf::signature::{self, Content};
use crate::signing::{self, CertEntry, Control, Done, Failure};
use crate::sigverify::State;

#[path = "sign_form.rs"]
mod form;
use form::{certificate_list, place_ui, texts_ui, time_stamp_ui};

#[path = "sign_stamp.rs"]
mod stamp;
use stamp::{address_missing, stamp_done, stamp_failure};

/// What the thread that fills the window finds out.
struct Found {
    certs: Vec<CertEntry>,
    fields: Vec<EmptyField>,
    /// Why an earlier signature does not let a new field be added (#188).
    new_locked: Option<Blocked>,
    /// What the permissions of the document allow (#186).
    rights: SignRights,
    /// The document has a signature already (no certification then).
    signed: bool,
}

impl Found {
    /// Why an earlier signature does not let the chosen place (`None`: a new signature) be signed.
    fn locked(&self, field: Option<usize>) -> Option<&Blocked> {
        match field {
            Some(i) => self.fields.get(i)?.locked.as_ref(),
            None => self.new_locked.as_ref(),
        }
    }

    /// Why the chosen place cannot be signed: the permissions of the document, or a lock.
    fn refused(&self, field: Option<usize>) -> Option<String> {
        match self.rights.refuse(field.is_some(), false) {
            Some(forbidden) => Some(forbidden_text(forbidden)),
            None => self.locked(field).map(blocked_text),
        }
    }

    /// Whether the document can be certified (only by its first signature, #186: if it may be).
    fn certifiable(&self) -> bool {
        !self.signed && self.rights.certify
    }
}

#[derive(Default)]
enum Phase {
    #[default]
    Waiting,
    Reading(Receiver<Result<Found, String>>),
    Ready(Found),
    Failed(String),
}

#[derive(Default)]
enum Job {
    #[default]
    Idle,
    Running(Receiver<Result<Done, Failure>>, Arc<Control>),
    Done(Done),
}

/// Signing jobs whose window is gone (closed, another tab, the command chosen again). Each has its
/// cancel flag set; the thread may still be past its last check, and then the signed file is
/// written: the user is told about it instead of finding a file nobody mentioned (#189).
#[derive(Default)]
pub(in crate::app) struct Leftovers(Vec<Receiver<Result<Done, Failure>>>);

impl Leftovers {
    /// Takes over the running job of a dialog that goes away.
    fn adopt(&mut self, job: Job) {
        if let Job::Running(rx, control) = job {
            control.cancel.store(true, Ordering::Relaxed);
            self.0.push(rx);
        }
    }

    pub(in crate::app) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// What the finished jobs have to say; they are forgotten. A cancelled job and the other
    /// failures are silent: the user gave up and nothing was written. The exception is a failure
    /// of the writer: it can leave the signed bytes in a temporary file next to the target (the
    /// old target is gone then, `save::Stranded`), so the user is told.
    fn poll(&mut self) -> Vec<Outcome> {
        let mut said = Vec::new();
        self.0.retain(|rx| match rx.try_recv() {
            Ok(Ok(done)) => {
                said.push(Outcome::Written(done.path));
                false
            }
            Ok(Err(Failure::Write(e))) => {
                said.push(Outcome::WriteFailed(e));
                false
            }
            Ok(Err(_)) | Err(TryRecvError::Disconnected) => false,
            Err(TryRecvError::Empty) => true,
        });
        said
    }
}

/// What a job without a window reports.
#[derive(Debug, PartialEq)]
enum Outcome {
    /// The signed file was written before the cancel was seen.
    Written(std::path::PathBuf),
    WriteFailed(String),
}

#[derive(Default)]
pub(in crate::app) struct SignDialog {
    doc: Option<DocId>,
    revision: u64,
    /// The rights the window was filled with: the owner password changes them (#172).
    rights: Option<Rights>,
    phase: Phase,
    job: Job,
    /// The chosen empty field; `None` = a new signature.
    field: Option<usize>,
    /// The field to choose once the fields are read (#190).
    wanted: Option<ObjectId>,
    /// The field that was chosen before the window read the document again.
    kept: Option<ObjectId>,
    /// Why the last attempt failed.
    error: Option<String>,
}

impl SignDialog {
    /// The document is `revision` with `rights` now: what was read (or could not be) of another
    /// one is read again. It is asked for once for each change, also when it fails again.
    fn refresh(&mut self, revision: u64, rights: Rights) {
        if revision == self.revision && Some(rights) == self.rights {
            return;
        }
        match &self.phase {
            Phase::Ready(found) => {
                let chosen = self.field.and_then(|i| found.fields.get(i));
                self.kept = chosen.map(|f| f.id).or(self.kept);
            }
            Phase::Failed(_) => {}
            Phase::Waiting | Phase::Reading(_) => return,
        }
        self.phase = Phase::Waiting;
        self.error = None;
    }

    /// Takes what was read of `revision` with `rights`; what is outdated is read again in the next
    /// frame.
    fn fill(&mut self, found: Found, revision: u64, rights: Rights) {
        if revision == self.revision && Some(rights) == self.rights {
            // The field chosen before, when it is still there; one that is asked for goes first.
            let kept = self.kept.take();
            self.field = kept.and_then(|id| found.fields.iter().position(|f| f.id == id));
            match take_wanted(&found.fields, &mut self.wanted) {
                Some(Ok(at)) => self.field = Some(at),
                Some(Err(())) => self.error = Some(t!("sign.wanted_gone")),
                None => {}
            }
        }
        self.phase = Phase::Ready(found);
    }
}

enum Request {
    Draw,
    Browse,
    Sign,
    Cancel,
    Save,
    Open,
    Show,
    Close,
    /// Take the chosen empty field out of the document (#187).
    RemoveField,
}

/// What the window knows of the document it signs.
#[derive(Default)]
struct Subject {
    unsaved: bool,
    /// Page and size of the rectangle drawn.
    area: Option<(usize, f32, f32)>,
    drawing: bool,
    /// The chosen empty field may be taken out (the session knows it, or will be asked).
    removable: bool,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn day(unix: i64) -> String {
    chrono::DateTime::from_timestamp(unix, 0)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%Y-%m-%d")
                .to_string()
        })
        .unwrap_or_default()
}

/// The field that was asked for, once the fields are known: its place in the list, or an error
/// when it is not offered. It is asked for once.
fn take_wanted(fields: &[EmptyField], wanted: &mut Option<ObjectId>) -> Option<Result<usize, ()>> {
    let id = wanted.take()?;
    Some(fields.iter().position(|f| f.id == id).ok_or(()))
}

/// What the permissions of the document forbid, and what lifts it.
fn forbidden_text(forbidden: Forbidden) -> String {
    match forbidden {
        Forbidden::NewField => t!("sign.err.forbidden.new"),
        Forbidden::Field => t!("sign.err.forbidden.field"),
        Forbidden::Certify => t!("sign.err.forbidden.certify"),
    }
}

/// The sentence of a failure; empty when the user cancelled.
fn failure_text(failure: &Failure) -> String {
    match failure {
        Failure::Sign(e) => match e {
            SignError::Password => t!("sign.err.password"),
            SignError::Encryption => t!("sign.err.encryption"),
            SignError::Forbidden(what) => forbidden_text(*what),
            SignError::Damaged => t!("sign.err.damaged"),
            SignError::Certified => t!("sign.err.certified"),
            SignError::CertifyNotFirst => t!("sign.err.certify_first"),
            SignError::NoSuchPage | SignError::NoSuchField => t!("sign.err.place"),
            SignError::FieldSigned => t!("sign.err.field_signed"),
            SignError::FieldConstraints => t!("sign.err.field_constraints"),
            SignError::TooSmall { .. } => t!("sign.err.too_small"),
            SignError::Locked(why) => t!("sign.err.locked", why = blocked_text(why)),
            SignError::PageTree => t!("sign.err.page_tree"),
            SignError::TimeStamp(e) => stamp_failure(e),
            SignError::Cancelled => String::new(),
            SignError::TooLarge => t!("sign.err.too_large"),
            SignError::Unreadable(e) | SignError::Write(e) | SignError::Signer(e) => {
                t!("sign.err.other", error = e)
            }
        },
        Failure::Changed => t!("sign.err.changed"),
        Failure::Picture(e) => t!("sign.err.picture", error = e),
        Failure::Check(e) => t!("sign.err.check", error = e),
        Failure::Write(e) => t!("sign.err.write", error = e),
        Failure::Read(e) => t!("sign.err.other", error = e),
    }
}

impl App {
    /// Protect → Sign Document…; `wanted`: the empty field to start with.
    pub(in crate::app) fn open_sign_dialog(&mut self, wanted: Option<ObjectId>) {
        if self.refuse_read_only() {
            return;
        }
        self.finish_typing();
        // The window is open for this document with a job running: nothing to start over.
        if self.sign_win.is_open()
            && self.sign_dlg.doc.is_some()
            && self.sign_dlg.doc == self.doc().map(|d| d.id)
            && matches!(self.sign_dlg.job, Job::Running(..))
        {
            self.sign_win.open_from(self.win.id, false);
            return;
        }
        // Certifying is asked for each time, never carried over to another document.
        self.cfg.sign.certify = 0;
        let doc = self.doc().map(|d| d.id);
        let old = std::mem::replace(
            &mut self.sign_dlg,
            SignDialog {
                doc,
                wanted,
                ..SignDialog::default()
            },
        );
        self.sign_left.adopt(old.job);
        self.sign_win.open_from(self.win.id, false);
    }

    pub(in crate::app) fn sign_window(&mut self, ctx: &egui::Context) {
        // A removal that the worker has done (it says so once, not when it is only asked for).
        let removed: Vec<String> = self
            .tabs
            .iter_mut()
            .filter_map(|t| t.doc.as_mut()?.edit.take_signature_removed())
            .collect();
        for name in removed {
            self.info(t!("sign.remove.done", name = name));
        }
        // Dropped (a page operation is on its way) or not a field the session knows.
        let mut refused = false;
        for doc in self.tabs.iter_mut().filter_map(|t| t.doc.as_mut()) {
            refused |= doc.edit.take_signature_refused();
        }
        if refused {
            self.info(t!("sign.remove.refused"));
        }
        for outcome in self.sign_left.poll() {
            let text = match outcome {
                Outcome::Written(path) => t!("sign.left_over", path = path.display()),
                Outcome::WriteFailed(e) => failure_text(&Failure::Write(e)),
            };
            self.info(text);
        }
        if !self.sign_left.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        if !self.sign_win.is_open() {
            if self.sign_dlg.doc.is_some() {
                self.end_sign();
            }
            return;
        }
        if self.doc().map(|d| d.id) != self.sign_dlg.doc {
            self.end_sign();
            self.sign_win.close();
            return;
        }
        self.sign_step(ctx);

        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("sign.title"),
            default_size: [520.0, 640.0],
            min_size: [420.0, 420.0],
            on_top: true,
        };
        let subject = self.sign_subject();
        let mut window = std::mem::replace(&mut self.sign_win, ToolWindow::new("sign"));
        let mut state = std::mem::take(&mut self.cfg.sign_window);
        let before = state.clone();
        let mut dlg = std::mem::take(&mut self.sign_dlg);
        let mut settings = self.cfg.sign.clone();
        let mut request = None;
        window.show(ctx, native, &spec, &mut state, |ui| {
            request = sign_ui(ui, &subject, &mut dlg, &mut settings);
        });
        self.sign_win = window;
        if state != before || settings != self.cfg.sign {
            self.cfg_dirty = true;
        }
        self.cfg.sign_window = state;
        self.cfg.sign = settings;
        self.sign_dlg = dlg;
        if let Some(request) = request {
            self.sign_request(ctx, request);
        }
    }

    fn sign_request(&mut self, ctx: &egui::Context, request: Request) {
        match request {
            Request::Draw => self.set_tool("sign"),
            Request::Browse => {
                let dialog = rfd::FileDialog::new()
                    .set_title(t!("sign.picture_title"))
                    .add_filter(t!("sign.picture_filter"), &["png", "jpg", "jpeg"]);
                if let Some(path) = crate::modal::pick_file(dialog) {
                    self.cfg.sign.picture = path.to_string_lossy().into_owned();
                    self.cfg_dirty = true;
                }
            }
            Request::Sign => self.start_signing(ctx),
            Request::Cancel => {
                if let Job::Running(_, control) = &self.sign_dlg.job {
                    control.cancel.store(true, Ordering::Relaxed);
                }
            }
            Request::Save => {
                if let Some(id) = self.sign_dlg.doc {
                    self.save(id);
                }
            }
            Request::Open => {
                if let Job::Done(done) = &self.sign_dlg.job {
                    let path = done.path.clone();
                    self.sign_win.close();
                    self.open_file(path, true);
                }
            }
            Request::Show => {
                if let Job::Done(done) = &self.sign_dlg.job
                    && let Err(e) = crate::app::tabmenu::reveal(&done.path)
                {
                    self.info(e.to_string());
                }
            }
            Request::Close => self.sign_win.close(),
            Request::RemoveField => {
                let Some(field) = self.chosen_field().cloned() else {
                    return;
                };
                if let Some(doc) = self.doc_mut() {
                    doc.edit.remove_signature_field(field.id);
                    self.sign_dlg.field = None;
                }
            }
        }
    }

    /// Forgets the window: the tool goes back to the hand and the rectangle goes.
    fn end_sign(&mut self) {
        let old = std::mem::take(&mut self.sign_dlg);
        self.sign_left.adopt(old.job);
        if self.cfg.tool == "sign" {
            self.set_tool("hand");
        }
        for tab in &mut self.tabs {
            if let Some(doc) = tab.doc.as_mut() {
                doc.edit.sign_area = None;
            }
        }
    }

    /// The empty field chosen in the window.
    fn chosen_field(&self) -> Option<&EmptyField> {
        let Phase::Ready(found) = &self.sign_dlg.phase else {
            return None;
        };
        found.fields.get(self.sign_dlg.field?)
    }

    fn sign_subject(&self) -> Subject {
        let Some(doc) = self.doc() else {
            return Subject::default();
        };
        Subject {
            unsaved: doc.edit.unsaved(),
            area: doc
                .edit
                .sign_area
                .map(|(page, r)| (page, r.x1 - r.x0, r.y1 - r.y0)),
            drawing: self.cfg.tool == "sign",
            removable: self
                .chosen_field()
                .is_some_and(|f| f.lock.is_empty() && doc.edit.can_remove_signature_field(f.id))
                && !self.printing_active(),
        }
    }

    /// Waits for the changes, then reads the certificates and the fields; takes the answers.
    fn sign_step(&mut self, ctx: &egui::Context) {
        let Some(doc) = self.doc() else {
            return;
        };
        let edit = &doc.edit;
        let settled = edit.settled() && !edit.has_queued() && edit.phase != Session::Preparing;
        let (id, revision, rights) = (doc.id, edit.revision, doc.rights);
        let engine = self.pdf.engine();
        let dlg = &mut self.sign_dlg;
        dlg.refresh(revision, rights);
        if settled && matches!(dlg.phase, Phase::Waiting) {
            dlg.revision = revision;
            dlg.rights = Some(rights);
            dlg.field = None;
            dlg.phase = match start_reading(engine, ctx, id) {
                Ok(rx) => Phase::Reading(rx),
                Err(e) => Phase::Failed(t!("sign.err.other", error = e)),
            };
        }
        if let Phase::Reading(rx) = &dlg.phase {
            match rx.try_recv() {
                Ok(Ok(found)) => dlg.fill(found, revision, rights),
                Ok(Err(e)) => dlg.phase = Phase::Failed(e),
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(100)),
                Err(TryRecvError::Disconnected) => {
                    dlg.phase = Phase::Failed(t!("sign.err.other", error = "internal error"));
                }
            }
        }
        if let Job::Running(rx, _) = &dlg.job {
            match rx.try_recv() {
                Ok(Ok(done)) => dlg.job = Job::Done(done),
                Ok(Err(failure)) => {
                    let text = failure_text(&failure);
                    dlg.error = (!text.is_empty()).then_some(text);
                    dlg.job = Job::Idle;
                }
                Err(TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(150)),
                Err(TryRecvError::Disconnected) => {
                    dlg.error = Some(t!("sign.err.other", error = "internal error"));
                    dlg.job = Job::Idle;
                }
            }
        }
    }

    /// Asks for the file and starts the thread.
    fn start_signing(&mut self, ctx: &egui::Context) {
        if self.refuse_read_only() {
            return;
        }
        let Some(tab) = self.active_tab() else {
            return;
        };
        let Some(doc) = tab.doc.as_ref() else {
            return;
        };
        let source = tab.path.clone();
        let (id, pages) = (doc.id, doc.pages.len());
        let Phase::Ready(found) = &self.sign_dlg.phase else {
            return;
        };
        let settings = self.cfg.sign.clone();
        let field = self
            .sign_dlg
            .field
            .and_then(|i| found.fields.get(i))
            .map(|f| f.id);
        let place = match (field, doc.edit.sign_area) {
            (Some(field), _) => Target::Field(field),
            (None, Some((page, rect))) if settings.visible => Target::New {
                page,
                rect: Some(rect),
            },
            (None, _) if !settings.visible => Target::New {
                page: doc.view.current,
                rect: None,
            },
            _ => return,
        };
        let visible = settings.visible;
        let certify = (found.certifiable() && settings.certify > 0).then_some(settings.certify);

        let stem = source.file_stem().unwrap_or_default().to_string_lossy();
        let mut dialog = rfd::FileDialog::new()
            .set_title(t!("sign.save_title"))
            .add_filter(t!("filter.pdf"), &["pdf"])
            .set_file_name(format!("{}.pdf", t!("sign.file_name", name = stem)));
        if let Some(dir) = source.parent() {
            dialog = dialog.set_directory(dir);
        }
        let Some(target) = self.save_target(dialog) else {
            return;
        };
        // Not over a document that is open (its own file included).
        if self.open_elsewhere(&target) || self.is_active_file(&target) {
            self.sign_dlg.error = Some(t!("save.error.open"));
            return;
        }
        let request = signing::Request {
            doc: id,
            source,
            target,
            pages,
            thumbprint: settings.thumbprint,
            window: self.win.window_handle,
            place,
            visible,
            reason: settings.reason,
            location: settings.location,
            contact: settings.contact,
            picture: (visible && !settings.picture.is_empty()).then(|| settings.picture.into()),
            certify,
            time_stamp: settings
                .time_stamp
                .then(|| settings.time_stamp_url.trim().to_owned()),
        };
        let engine = self.pdf.engine();
        let control = Arc::new(Control::default());
        let (shared, repaint) = (control.clone(), ctx.clone());
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("sign".into())
            .spawn(move || {
                let _ = tx.send(signing::run(&engine, &request, &shared));
                repaint.request_repaint();
            });
        self.sign_dlg.error = None;
        match spawned {
            Ok(_) => self.sign_dlg.job = Job::Running(rx, control),
            Err(e) => self.sign_dlg.error = Some(t!("sign.err.other", error = e)),
        }
    }
}

/// Reads the certificates and the empty signature fields on a thread of its own.
fn start_reading(
    engine: crate::pdf::inmemory::Engine,
    ctx: &egui::Context,
    id: DocId,
) -> std::io::Result<Receiver<Result<Found, String>>> {
    let repaint = ctx.clone();
    let (tx, rx) = channel();
    std::thread::Builder::new()
        .name("sign-read".into())
        .spawn(move || {
            let made = || -> Result<Found, String> {
                let fail = |e: SignError| failure_text(&Failure::Sign(e));
                let snapshot = engine
                    .snapshot(id, &CancelToken::default())
                    .map_err(|e| e.to_string())?;
                let password = snapshot.password.as_ref().map(|p| p.0.as_str());
                let bytes = snapshot.bytes().map_err(|e| e.to_string())?;
                let Places {
                    fields,
                    new_locked,
                    rights,
                } = places(&bytes, password).map_err(fail)?;
                let loaded = signature::load(&bytes, password);
                let signed = loaded.is_ok_and(|l| {
                    let s = signature::scan_document(&l.doc, &bytes, l.damaged);
                    s.doc_mdp.is_some() || s.entries.iter().any(|e| e.content != Content::Unsigned)
                });
                let certs = signing::certificates().map_err(fail)?;
                Ok(Found {
                    certs,
                    fields,
                    new_locked,
                    rights,
                    signed,
                })
            };
            let _ = tx.send(made());
            repaint.request_repaint();
        })?;
    Ok(rx)
}

fn sign_ui(
    ui: &mut egui::Ui,
    subject: &Subject,
    dlg: &mut SignDialog,
    settings: &mut SignSettings,
) -> Option<Request> {
    let mut request = None;
    if let Job::Done(done) = &dlg.job {
        done_ui(ui, done, &mut request);
        return request;
    }
    let found = match &dlg.phase {
        Phase::Waiting | Phase::Reading(_) => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(t!("sign.reading"));
            });
            return None;
        }
        Phase::Failed(e) => {
            ui.colored_label(ui.visuals().error_fg_color, e);
            if ui.button(t!("insert.close")).clicked() {
                request = Some(Request::Close);
            }
            return request;
        }
        Phase::Ready(found) => found,
    };
    let running = matches!(dlg.job, Job::Running(..));
    let mut field = dlg.field;
    let now = now();
    let height = (ui.available_height() - 80.0).max(120.0);
    egui::ScrollArea::vertical()
        .max_height(height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_enabled_ui(!running, |ui| {
                certificate_list(ui, &found.certs, settings, now);
                ui.separator();
                place_ui(ui, subject, found, settings, &mut field, &mut request);
                ui.separator();
                texts_ui(ui, found, settings, &mut request);
                ui.separator();
                time_stamp_ui(ui, settings);
            });
        });
    dlg.field = field;
    let refused = found.refused(field);
    ui.separator();
    if subject.unsaved {
        ui.colored_label(ui.visuals().warn_fg_color, t!("sign.unsaved"));
    }
    if let Some(e) = &dlg.error {
        ui.colored_label(ui.visuals().error_fg_color, e);
    }
    if let Some(why) = &refused {
        let why = egui::RichText::new(why).color(ui.visuals().error_fg_color);
        ui.add(egui::Label::new(why).wrap());
    }
    let no_address = address_missing(settings);
    if no_address {
        let why =
            egui::RichText::new(t!("sign.stamp.no_address")).color(ui.visuals().error_fg_color);
        ui.add(egui::Label::new(why).wrap());
    }
    let chosen = found
        .certs
        .iter()
        .any(|c| signing::hex(&c.thumbprint) == settings.thumbprint && c.usable(now));
    let placed = field.is_some() || !settings.visible || subject.area.is_some();
    ui.horizontal(|ui| {
        if running {
            ui.spinner();
            let waiting =
                matches!(&dlg.job, Job::Running(_, c) if c.waiting.load(Ordering::Relaxed));
            ui.label(if waiting {
                t!("sign.stamp.waiting")
            } else {
                t!("sign.working")
            });
            if ui.button(t!("sign.cancel")).clicked() {
                request = Some(Request::Cancel);
            }
            return;
        }
        let ready = chosen && placed && refused.is_none() && !no_address && !subject.unsaved;
        if ui
            .add_enabled(ready, egui::Button::new(t!("sign.sign")))
            .clicked()
        {
            request = Some(Request::Sign);
        }
        if subject.unsaved && ui.button(t!("sign.save_first")).clicked() {
            request = Some(Request::Save);
        }
        if ui.button(t!("insert.close")).clicked() {
            request = Some(Request::Close);
        }
    });
    request
}

fn done_ui(ui: &mut egui::Ui, done: &Done, request: &mut Option<Request>) {
    let text = match done.state {
        State::Valid => t!("sign.done.valid"),
        State::Qualified => t!("sign.done.qualified"),
        _ => t!("sign.done.unknown"),
    };
    ui.add(egui::Label::new(t!("sign.done", path = done.path.display())).wrap());
    ui.add(egui::Label::new(text).wrap());
    if let Some(stamp) = &done.stamp {
        ui.add(egui::Label::new(stamp_done(stamp)).wrap());
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if ui.button(t!("sign.open")).clicked() {
            *request = Some(Request::Open);
        }
        if ui.button(t!("sign.show")).clicked() {
            *request = Some(Request::Show);
        }
        if ui.button(t!("insert.close")).clicked() {
            *request = Some(Request::Close);
        }
    });
}

#[cfg(test)]
#[path = "sign_tests.rs"]
mod tests;
