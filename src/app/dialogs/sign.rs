//! The window of Protect → Sign Document… (#110): the certificate, the look and the place of a
//! signature, and the signing itself on a thread (`signing.rs`). The open document is not changed;
//! the signed file is a new one, which the window offers to open.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::config::SignSettings;
use crate::editing::Phase as Session;
use crate::pdf::edit::sign::{EmptyField, SignError, Target, empty_fields};
use crate::pdf::protocol::CancelToken;
use crate::pdf::signature::{self, Content};
use crate::signing::{self, CertEntry, Done, Failure};
use crate::sigverify::State;

/// What the thread that fills the window finds out.
struct Found {
    certs: Vec<CertEntry>,
    fields: Vec<EmptyField>,
    /// The document has a signature already (no certification then).
    signed: bool,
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
    Running(Receiver<Result<Done, Failure>>, Arc<AtomicBool>),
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
        if let Job::Running(rx, cancel) = job {
            cancel.store(true, Ordering::Relaxed);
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
    phase: Phase,
    job: Job,
    /// The chosen empty field; `None` = a new signature.
    field: Option<usize>,
    /// Why the last attempt failed.
    error: Option<String>,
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

/// The sentence of a failure; empty when the user cancelled.
fn failure_text(failure: &Failure) -> String {
    match failure {
        Failure::Sign(e) => match e {
            SignError::Encrypted => t!("sign.err.encrypted"),
            SignError::Damaged => t!("sign.err.damaged"),
            SignError::Certified => t!("sign.err.certified"),
            SignError::CertifyNotFirst => t!("sign.err.certify_first"),
            SignError::NoSuchPage | SignError::NoSuchField => t!("sign.err.place"),
            SignError::FieldSigned => t!("sign.err.field_signed"),
            SignError::FieldConstraints => t!("sign.err.field_constraints"),
            SignError::TooSmall { .. } => t!("sign.err.too_small"),
            SignError::Locked => t!("sign.err.locked"),
            SignError::PageTree => t!("sign.err.page_tree"),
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
    /// Protect → Sign Document…
    pub(in crate::app) fn open_sign_dialog(&mut self) {
        self.finish_typing();
        // The window is open for this document with a job running: nothing to start over.
        if self.sign_win.is_open()
            && self.sign_dlg.doc.is_some()
            && self.sign_dlg.doc == self.doc().map(|d| d.id)
            && matches!(self.sign_dlg.job, Job::Running(..))
        {
            self.sign_win.open();
            return;
        }
        // Certifying is asked for each time, never carried over to another document.
        self.cfg.sign.certify = 0;
        let doc = self.doc().map(|d| d.id);
        let old = std::mem::replace(
            &mut self.sign_dlg,
            SignDialog {
                doc,
                ..SignDialog::default()
            },
        );
        self.sign_left.adopt(old.job);
        self.sign_win.open();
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
                if let Job::Running(_, cancel) = &self.sign_dlg.job {
                    cancel.store(true, Ordering::Relaxed);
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
                .is_some_and(|f| doc.edit.can_remove_signature_field(f.id))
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
        let (id, revision) = (doc.id, edit.revision);
        let engine = self.pdf.engine();
        let dlg = &mut self.sign_dlg;
        if revision != dlg.revision && matches!(dlg.phase, Phase::Ready(_)) {
            dlg.phase = Phase::Waiting;
        }
        if settled && matches!(dlg.phase, Phase::Waiting) {
            dlg.revision = revision;
            dlg.field = None;
            dlg.phase = match start_reading(engine, ctx, id) {
                Ok(rx) => Phase::Reading(rx),
                Err(e) => Phase::Failed(t!("sign.err.other", error = e)),
            };
        }
        if let Phase::Reading(rx) = &dlg.phase {
            match rx.try_recv() {
                Ok(Ok(found)) => dlg.phase = Phase::Ready(found),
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
        let Some(tab) = self.tabs.get(self.active) else {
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
        let certify = (!found.signed && settings.certify > 0).then_some(settings.certify);

        let stem = source.file_stem().unwrap_or_default().to_string_lossy();
        let mut dialog = rfd::FileDialog::new()
            .set_title(t!("sign.save_title"))
            .add_filter(t!("filter.pdf"), &["pdf"])
            .set_file_name(format!("{}.pdf", t!("sign.file_name", name = stem)));
        if let Some(dir) = source.parent() {
            dialog = dialog.set_directory(dir);
        }
        let Some(target) = crate::modal::save_file(dialog) else {
            return;
        };
        // Not over a document that is open (its own file included).
        if self.open_elsewhere(&target) || self.is_tab_file(self.active, &target) {
            self.sign_dlg.error = Some(t!("save.error.open"));
            return;
        }
        let request = signing::Request {
            doc: id,
            source,
            target,
            pages,
            thumbprint: settings.thumbprint,
            window: self.window_handle,
            place,
            visible,
            reason: settings.reason,
            location: settings.location,
            contact: settings.contact,
            picture: (visible && !settings.picture.is_empty()).then(|| settings.picture.into()),
            certify,
        };
        let engine = self.pdf.engine();
        let cancel = Arc::new(AtomicBool::new(false));
        let (stop, repaint) = (cancel.clone(), ctx.clone());
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new()
            .name("sign".into())
            .spawn(move || {
                let _ = tx.send(signing::run(&engine, &request, &stop));
                repaint.request_repaint();
            });
        self.sign_dlg.error = None;
        match spawned {
            Ok(_) => self.sign_dlg.job = Job::Running(rx, cancel),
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
                if snapshot.password.is_some() {
                    return Err(t!("sign.err.encrypted"));
                }
                let bytes = snapshot.bytes().map_err(|e| e.to_string())?;
                let fields = empty_fields(&bytes).map_err(fail)?;
                let loaded = signature::load(&bytes, None);
                let signed = loaded.is_ok_and(|l| {
                    let s = signature::scan_document(&l.doc, &bytes, l.damaged);
                    s.doc_mdp.is_some() || s.entries.iter().any(|e| e.content != Content::Unsigned)
                });
                let certs = signing::certificates().map_err(fail)?;
                Ok(Found {
                    certs,
                    fields,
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
            });
        });
    dlg.field = field;
    ui.separator();
    if subject.unsaved {
        ui.colored_label(ui.visuals().warn_fg_color, t!("sign.unsaved"));
    }
    if let Some(e) = &dlg.error {
        ui.colored_label(ui.visuals().error_fg_color, e);
    }
    let chosen = found
        .certs
        .iter()
        .any(|c| signing::hex(&c.thumbprint) == settings.thumbprint && c.usable(now));
    let placed = field.is_some() || !settings.visible || subject.area.is_some();
    ui.horizontal(|ui| {
        if running {
            ui.spinner();
            ui.label(t!("sign.working"));
            if ui.button(t!("sign.cancel")).clicked() {
                request = Some(Request::Cancel);
            }
            return;
        }
        let ready = chosen && placed && !subject.unsaved;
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

fn certificate_list(ui: &mut egui::Ui, certs: &[CertEntry], settings: &mut SignSettings, now: i64) {
    ui.strong(t!("sign.certificate"));
    if certs.is_empty() {
        ui.add(egui::Label::new(t!("sign.no_certificate")).wrap());
    }
    for cert in certs {
        let id = signing::hex(&cert.thumbprint);
        let mut label = t!(
            "sign.cert",
            subject = &cert.subject,
            issuer = &cert.issuer,
            date = day(cert.not_after)
        );
        if cert.smart_card {
            label.push_str(&t!("sign.smart_card"));
        }
        ui.add_enabled_ui(cert.usable(now), |ui| {
            ui.radio_value(&mut settings.thumbprint, id.clone(), label);
        });
        if !cert.usable(now) {
            let why = if cert.fits {
                t!("sign.cert.expired")
            } else {
                t!("sign.cert.unfit")
            };
            ui.weak(why);
        } else if !cert.trusted && settings.thumbprint == id {
            ui.colored_label(ui.visuals().warn_fg_color, t!("sign.cert.untrusted"));
        }
    }
}

fn place_ui(
    ui: &mut egui::Ui,
    subject: &Subject,
    found: &Found,
    settings: &mut SignSettings,
    field: &mut Option<usize>,
    request: &mut Option<Request>,
) {
    ui.strong(t!("sign.place"));
    if !found.fields.is_empty() {
        let name = |i: Option<usize>| match i.and_then(|i| found.fields.get(i)) {
            Some(f) => t!("sign.field", name = &f.name),
            None => t!("sign.new_signature"),
        };
        egui::ComboBox::from_id_salt("sign_field")
            .selected_text(name(*field))
            .show_ui(ui, |ui| {
                ui.selectable_value(field, None, name(None));
                for i in 0..found.fields.len() {
                    ui.selectable_value(field, Some(i), name(Some(i)));
                }
            });
        if field.is_some()
            && ui
                .add_enabled(subject.removable, egui::Button::new(t!("sign.remove")))
                .on_hover_text(t!("sign.remove.hint"))
                .on_disabled_hover_text(t!("sign.remove.unavailable"))
                .clicked()
        {
            *request = Some(Request::RemoveField);
        }
    }
    ui.radio_value(&mut settings.visible, false, t!("sign.invisible"));
    ui.radio_value(&mut settings.visible, true, t!("sign.visible"));
    if settings.visible && field.is_none() {
        ui.horizontal(|ui| {
            if ui.button(t!("sign.draw")).clicked() {
                *request = Some(Request::Draw);
            }
            match subject.area {
                Some((page, w, h)) => ui.label(t!(
                    "sign.area",
                    page = page + 1,
                    width = format!("{w:.0}"),
                    height = format!("{h:.0}")
                )),
                None if subject.drawing => ui.label(t!("sign.draw_hint")),
                None => ui.label(t!("sign.no_area")),
            };
        });
    }
}

/// Reason, location, contact, the picture, the preview and the certification.
fn texts_ui(
    ui: &mut egui::Ui,
    found: &Found,
    settings: &mut SignSettings,
    request: &mut Option<Request>,
) {
    egui::Grid::new("sign_texts").num_columns(2).show(ui, |ui| {
        for (label, value) in [
            (t!("sign.reason"), &mut settings.reason),
            (t!("sign.location"), &mut settings.location),
            (t!("sign.contact"), &mut settings.contact),
        ] {
            ui.label(label);
            ui.add(egui::TextEdit::singleline(value).desired_width(300.0));
            ui.end_row();
        }
    });
    if settings.visible {
        ui.horizontal(|ui| {
            ui.label(t!("sign.picture"));
            if ui.button(t!("sign.browse")).clicked() {
                *request = Some(Request::Browse);
            }
            if !settings.picture.is_empty() && ui.button(t!("sign.picture_clear")).clicked() {
                settings.picture.clear();
            }
        });
        if !settings.picture.is_empty() {
            ui.add(egui::Label::new(&settings.picture).truncate());
        }
        preview(ui, &found.certs, settings);
    }
    ui.separator();
    ui.add_enabled_ui(!found.signed, |ui| {
        ui.label(t!("sign.certify"));
        for (level, label) in [
            (0, t!("sign.certify.none")),
            (1, t!("sign.certify.no_changes")),
            (2, t!("sign.certify.forms")),
            (3, t!("sign.certify.comments")),
        ] {
            ui.radio_value(&mut settings.certify, level, label);
        }
    });
    if found.signed {
        ui.weak(t!("sign.certify.signed"));
    }
}

/// The lines as they will be drawn, in a frame.
fn preview(ui: &mut egui::Ui, certs: &[CertEntry], settings: &SignSettings) {
    let Some(cert) = certs
        .iter()
        .find(|c| signing::hex(&c.thumbprint) == settings.thumbprint)
    else {
        return;
    };
    ui.weak(t!("sign.preview"));
    egui::Frame::group(ui.style()).show(ui, |ui| {
        for line in signing::lines(
            &cert.subject,
            SystemTime::now(),
            &settings.reason,
            &settings.location,
        ) {
            ui.label(line);
        }
    });
}

#[cfg(test)]
#[path = "sign_tests.rs"]
mod tests;
