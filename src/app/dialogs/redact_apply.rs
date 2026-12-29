//! The window of Protect → Apply Redactions… (#108). It shows what would happen before anything is
//! written ([`redaction::plan`]), asks for a new file, and then redacts into it
//! ([`redaction::redact_to`]). Both run on a thread of their own that asks the PDF worker itself;
//! closing the window cancels it.

use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::editing::Phase as Session;
use crate::pdf::edit::{EditError, Place, RasterReason, Removed};
use crate::redaction::{
    self, Done, EngineEyes, Failure, Limits, Plan, Progress, Repeats, Stage, Target,
};
use crate::save::SaveError;

/// How many pages, bookmarks … of a kind are listed.
const LISTED: usize = 12;

/// Work on a thread; dropping it cancels it.
struct Job<T> {
    progress: Arc<Progress>,
    result: Receiver<Result<T, Failure>>,
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.progress.try_cancel();
    }
}

impl<T: Send + 'static> Job<T> {
    fn start(
        ctx: &egui::Context,
        name: &str,
        work: impl FnOnce(&Progress) -> Result<T, Failure> + Send + 'static,
    ) -> std::io::Result<Self> {
        let repaint = ctx.clone();
        let progress = Arc::new(Progress::new(move || repaint.request_repaint()));
        let (tx, result) = channel();
        let (shared, repaint) = (progress.clone(), ctx.clone());
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let done = catch_unwind(AssertUnwindSafe(|| work(&shared)));
                let _ = tx.send(done.unwrap_or_else(|_| Err(broken())));
                repaint.request_repaint();
            })?;
        Ok(Self { progress, result })
    }

    fn poll(&self) -> Option<Result<T, Failure>> {
        match self.result.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(broken())),
        }
    }
}

fn broken() -> Failure {
    Failure::Engine(PdfError::Failed("internal error".into()))
}

#[derive(Default)]
enum Phase {
    /// The changes of the document are still on their way to the worker.
    #[default]
    Waiting,
    Planning(Job<Option<Plan>>),
    NoMarks,
    Ready(Arc<Plan>),
    Working(Job<Done>, PathBuf),
    Finished(Done, PathBuf),
    Failed(String),
}

#[derive(Default)]
pub(in crate::app) struct RedactApply {
    doc: Option<DocId>,
    /// `DocEdit::revision` the plan was made for.
    revision: u64,
    phase: Phase,
    clear: bool,
    /// Why the chosen file cannot be used.
    refused: Option<String>,
}

impl RedactApply {
    pub(in crate::app) fn running(&self) -> bool {
        matches!(self.phase, Phase::Planning(_) | Phase::Working(..))
    }

    fn writing(&self) -> bool {
        matches!(self.phase, Phase::Working(..) | Phase::Finished(..))
    }
}

enum Request {
    Run,
    Cancel,
    Again,
    Close,
}

impl App {
    /// Protect → Apply Redactions…
    pub(in crate::app) fn open_redact_apply(&mut self) {
        // What runs goes on; the window comes to the front.
        let busy = matches!(self.redact_apply.phase, Phase::Working(..));
        if !busy {
            self.finish_typing();
            self.redact_apply = RedactApply {
                doc: self.doc().map(|d| d.id),
                ..RedactApply::default()
            };
        }
        self.redact_apply_win.open_from(self.win.id, busy);
    }

    pub(in crate::app) fn redact_apply_window(&mut self, ctx: &egui::Context) {
        if !self.redact_apply_win.is_open() {
            // Too late to cancel: the file is being written, so its end is told.
            if let Phase::Working(job, _) = &self.redact_apply.phase
                && !job.progress.try_cancel()
            {
                self.redact_apply_step(ctx);
            } else if self.redact_apply.doc.is_some() {
                self.redact_apply = RedactApply::default();
            }
            return;
        }
        // The check is about the document that is shown. What is being written does not need it.
        let active = self.doc().map(|d| d.id);
        if !self.redact_apply.writing() && active != self.redact_apply.doc {
            self.redact_apply = RedactApply::default();
            self.redact_apply_win.close();
            return;
        }
        self.redact_apply_step(ctx);

        let denied = self.redact_denied() && !self.redact_apply.writing();
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("redact.apply.title"),
            default_size: [600.0, 560.0],
            min_size: [460.0, 360.0],
            on_top: false,
        };
        let mut window =
            std::mem::replace(&mut self.redact_apply_win, ToolWindow::new("redact_apply"));
        let mut state = std::mem::take(&mut self.cfg.redact_apply_window);
        let before = state.clone();
        let mut dlg = std::mem::take(&mut self.redact_apply);
        let mut request = None;
        window.show(ctx, native, &spec, &mut state, |ui| {
            request = apply_ui(ui, &mut dlg, denied);
        });
        self.redact_apply_win = window;
        self.redact_apply = dlg;
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.redact_apply_window = state;
        match request {
            Some(Request::Run) => self.start_redacting(ctx),
            Some(Request::Again) => self.open_redact_apply(),
            Some(Request::Cancel) => {
                let late = matches!(&self.redact_apply.phase,
                    Phase::Working(job, _) if !job.progress.try_cancel());
                if !late {
                    self.redact_apply.phase = Phase::Failed(t!("redact.err.cancelled"));
                }
            }
            Some(Request::Close) => self.redact_apply_win.close(),
            None => {}
        }
    }

    /// Goes on with what the window is doing.
    fn redact_apply_step(&mut self, ctx: &egui::Context) {
        if !self.redact_apply.writing() && self.redact_denied() {
            return;
        }
        if !self.redact_apply.writing()
            && let Some(doc) = self.doc()
        {
            let edit = &doc.edit;
            let settled = edit.settled() && !edit.has_queued() && edit.phase != Session::Preparing;
            let (id, revision) = (doc.id, edit.revision);
            // The document was changed: what was found out is about another one.
            let old = revision != self.redact_apply.revision || !settled;
            if old && !matches!(self.redact_apply.phase, Phase::Waiting | Phase::Failed(_)) {
                self.redact_apply.phase = Phase::Waiting;
            }
            if settled && matches!(self.redact_apply.phase, Phase::Waiting) {
                self.redact_apply.revision = revision;
                self.start_redact_plan(ctx, id);
            }
        }
        let phase = std::mem::take(&mut self.redact_apply.phase);
        self.redact_apply.phase = match phase {
            Phase::Planning(job) => match job.poll() {
                None => Phase::Planning(job),
                Some(Ok(Some(plan))) => Phase::Ready(Arc::new(plan)),
                Some(Ok(None)) => Phase::NoMarks,
                Some(Err(e)) => Phase::Failed(message(&e)),
            },
            Phase::Working(job, path) => match job.poll() {
                None => Phase::Working(job, path),
                Some(Ok(done)) => {
                    self.info(t!("redact.done.status", path = path.display()));
                    self.open_file_at(path.clone(), true, None);
                    Phase::Finished(done, path)
                }
                Some(Err(e)) => Phase::Failed(message(&e)),
            },
            phase => phase,
        };
    }

    fn start_redact_plan(&mut self, ctx: &egui::Context, id: DocId) {
        let engine = self.pdf.engine();
        let job = Job::start(ctx, "redact-plan", move |progress| {
            let snapshot = engine.snapshot(id, &progress.cancel)?;
            let password = snapshot.password.clone();
            let mut eyes = EngineEyes::new(engine, password, progress.cancel.clone());
            redaction::plan(&snapshot, &mut eyes, progress)
        });
        self.redact_apply.phase = match job {
            Ok(job) => Phase::Planning(job),
            Err(e) => Phase::Failed(t!("redact.err.other", error = e)),
        };
    }

    /// Asks for the new file and starts.
    fn start_redacting(&mut self, ctx: &egui::Context) {
        let Phase::Ready(plan) = &self.redact_apply.phase else {
            return;
        };
        let plan = plan.clone();
        let Some(original) = self.active_tab().map(|t| t.path.clone()) else {
            return;
        };
        self.redact_apply.refused = None;
        let stem = original.file_stem().unwrap_or_default().to_string_lossy();
        let name = t!("redact.file_name", name = stem);
        let mut dialog = rfd::FileDialog::new()
            .set_title(t!("redact.save_title"))
            .add_filter(t!("filter.pdf"), &["pdf"])
            .set_file_name(format!("{name}.pdf"));
        if let Some(dir) = original.parent() {
            dialog = dialog.set_directory(dir);
        }
        let Some(path) = self.save_target(dialog) else {
            return;
        };
        if self.is_active_file(&path) {
            self.redact_apply.refused = Some(t!("redact.err.same_file"));
            return;
        }
        if self.open_elsewhere(&path) {
            self.redact_apply.refused = Some(t!("save.error.open"));
            return;
        }
        let (engine, clear) = (self.pdf.engine(), self.redact_apply.clear);
        let target = Target {
            path: path.clone(),
            original,
        };
        let job = Job::start(ctx, "redact", move |progress| {
            let mut eyes = EngineEyes::new(engine, plan.password(), progress.cancel.clone());
            let limits = Limits::default();
            redaction::redact_to(&target, &plan, clear, &mut eyes, progress, &limits)
        });
        self.redact_apply.phase = match job {
            Ok(job) => Phase::Working(job, path),
            Err(e) => Phase::Failed(t!("redact.err.other", error = e)),
        };
    }
}

fn message(failure: &Failure) -> String {
    // The kind only: the log never holds names or texts of a document.
    if !matches!(failure, Failure::Cancelled) {
        crate::diag::warn("redact", failure.kind());
    }
    match failure {
        Failure::Cancelled => t!("redact.err.cancelled"),
        Failure::Left(pages) => t!("redact.err.left", pages = page_list(pages)),
        Failure::SameFile => t!("redact.err.same_file"),
        Failure::Edit(EditError::Damaged) => t!("copy.error.damaged"),
        Failure::Edit(EditError::Undecrypted) => t!("edit.error.undecrypted"),
        Failure::Edit(EditError::Changed) => t!("save.error.changed"),
        Failure::Edit(EditError::EmptyMark(page)) => t!("redact.err.empty_mark", page = page + 1),
        Failure::Edit(e) => t!("redact.err.other", error = e),
        Failure::Engine(e) => t!("redact.err.other", error = e),
        Failure::Write(SaveError::ReadOnly) => t!("save.error.read_only"),
        Failure::Write(e) => t!("save.error.io", error = e),
    }
}

/// Page numbers (from 1), the first ones of a long list.
fn page_list(pages: &[usize]) -> String {
    let mut text = pages
        .iter()
        .take(LISTED)
        .map(|p| (p + 1).to_string())
        .collect::<Vec<_>>()
        .join(", ");
    if pages.len() > LISTED {
        text.push_str(" …");
    }
    text
}

fn reason(reason: RasterReason) -> String {
    match reason {
        RasterReason::Unreadable => t!("redact.reason.unreadable"),
        RasterReason::Limit => t!("redact.reason.limit"),
        RasterReason::Unusual => t!("redact.reason.unusual"),
        RasterReason::Font => t!("redact.reason.font"),
        RasterReason::DrawnFont => t!("redact.reason.drawn_font"),
        RasterReason::ClipText => t!("redact.reason.clip_text"),
        RasterReason::Picture => t!("redact.reason.picture"),
        RasterReason::Path => t!("redact.reason.path"),
        RasterReason::Clip => t!("redact.reason.clip"),
        RasterReason::Shading => t!("redact.reason.shading"),
        RasterReason::Pattern => t!("redact.reason.pattern"),
        RasterReason::SoftMask => t!("redact.reason.soft_mask"),
        RasterReason::FormLoop => t!("redact.reason.form_loop"),
    }
}

fn place(place: Place) -> String {
    match place {
        Place::Bookmark => t!("redact.place.bookmark"),
        Place::Property => t!("redact.place.property"),
        Place::Attachment => t!("redact.place.attachment"),
        Place::Comment => t!("redact.place.comment"),
        Place::Field => t!("redact.place.field"),
    }
}

fn stage(stage: Stage) -> String {
    match stage {
        Stage::Reading => t!("redact.stage.reading"),
        Stage::Checking => t!("redact.stage.checking"),
        Stage::Searching => t!("redact.stage.searching"),
        Stage::Drawing => t!("redact.stage.drawing"),
        Stage::Removing => t!("redact.stage.removing"),
        Stage::Verifying => t!("redact.stage.verifying"),
        Stage::Writing => t!("redact.stage.writing"),
    }
}

fn apply_ui(ui: &mut egui::Ui, dlg: &mut RedactApply, denied: bool) -> Option<Request> {
    let mut request = None;
    let height = (ui.available_height() - uizoom::px(ui.ctx(), 40.0)).max(60.0);
    egui::ScrollArea::vertical()
        .max_height(height)
        .auto_shrink(false)
        .show(ui, |ui| {
            if denied {
                ui.colored_label(ui.visuals().error_fg_color, t!("redact.err.denied"));
                return;
            }
            match &dlg.phase {
                Phase::Waiting => busy(ui, None),
                Phase::Planning(job) => busy(ui, Some(&job.progress)),
                Phase::Working(job, _) => busy(ui, Some(&job.progress)),
                Phase::NoMarks => {
                    ui.label(t!("redact.none"));
                    ui.weak(t!("redact.none.hint"));
                }
                Phase::Ready(plan) => plan_ui(ui, plan, &mut dlg.clear),
                Phase::Finished(done, path) => done_ui(ui, done, &path.display().to_string()),
                Phase::Failed(text) => {
                    ui.colored_label(ui.visuals().error_fg_color, text);
                    ui.label(t!("redact.nothing_written"));
                }
            }
            if let Some(text) = &dlg.refused {
                ui.add_space(6.0);
                ui.colored_label(ui.visuals().error_fg_color, text);
            }
        });
    ui.separator();
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if ui.button(t!("insert.close")).clicked() {
            request = Some(Request::Close);
        }
        if denied {
            return;
        }
        let action = match &dlg.phase {
            Phase::Planning(_) | Phase::Working(..) => Some(("split.cancel", Request::Cancel)),
            Phase::Ready(_) => Some(("redact.apply.run", Request::Run)),
            Phase::Failed(_) => Some(("redact.apply.again", Request::Again)),
            Phase::Waiting | Phase::NoMarks | Phase::Finished(..) => None,
        };
        if let Some((key, wanted)) = action
            && ui.button(t!(key)).clicked()
        {
            request = Some(wanted);
        }
    });
    request
}

fn busy(ui: &mut egui::Ui, progress: Option<&Arc<Progress>>) {
    let (at, done, total) = progress.map(|p| p.get()).unwrap_or_default();
    ui.horizontal(|ui| {
        ui.spinner();
        ui.label(stage(at));
    });
    if total > 1 {
        let bar = egui::ProgressBar::new(done as f32 / total as f32);
        ui.add(bar.text(format!("{done} / {total}")));
    }
}

fn heading(ui: &mut egui::Ui, text: String) {
    ui.add_space(8.0);
    ui.strong(text);
}

/// What is removed, a line for each kind that occurs. The marks themselves are counted by the core
/// as comments.
fn removed_lines(removed: &Removed, marks: usize) -> Vec<String> {
    [
        (removed.characters, "redact.removed.characters"),
        (removed.pictures, "redact.removed.pictures"),
        (removed.drawings, "redact.removed.drawings"),
        (
            removed.comments.saturating_sub(marks),
            "redact.removed.comments",
        ),
        (removed.fields, "redact.removed.fields"),
        (removed.links, "redact.removed.links"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, key)| t!(key, count = count))
    .collect()
}

fn plan_ui(ui: &mut egui::Ui, plan: &Plan, clear: &mut bool) {
    ui.label(t!(
        "redact.apply.marks",
        marks = plan.marks,
        pages = plan.marked_pages
    ));
    heading(ui, t!("redact.apply.removed"));
    let lines = removed_lines(&plan.survey.removed, plan.marks);
    if lines.is_empty() {
        ui.label(t!("redact.removed.nothing"));
    }
    for line in lines {
        ui.label(format!("• {line}"));
    }
    if !plan.survey.rasters.is_empty() {
        heading(
            ui,
            t!("redact.apply.pictures", count = plan.survey.rasters.len()),
        );
        ui.label(t!("redact.apply.pictures.hint"));
        for (page, reasons) in &plan.survey.rasters {
            let reasons: Vec<String> = reasons.iter().map(|r| reason(*r)).collect();
            let text = t!(
                "redact.apply.page",
                page = page + 1,
                reasons = reasons.join("; ")
            );
            ui.label(format!("• {text}"));
        }
    }
    repeats_ui(ui, &plan.repeats);
    if plan.properties {
        ui.add_space(6.0);
        ui.checkbox(clear, t!("redact.apply.clear"))
            .on_hover_text(t!("redact.apply.clear.tip"));
    }
    if plan.survey.signatures > 0 {
        ui.add_space(6.0);
        let text = t!("redact.apply.signed", count = plan.survey.signatures);
        ui.colored_label(ui.visuals().warn_fg_color, text);
    }
    heading(ui, t!("redact.apply.good_to_know"));
    for key in [
        "redact.note.new_file",
        "redact.note.elsewhere",
        "redact.note.width",
        "redact.note.rest",
    ] {
        ui.label(format!("• {}", t!(key)));
    }
}

fn repeats_ui(ui: &mut egui::Ui, repeats: &Repeats) {
    if repeats.pages.is_empty() && repeats.places.is_empty() {
        if repeats.limited {
            ui.add_space(6.0);
            ui.weak(t!("redact.repeats.limited"));
        }
        return;
    }
    heading(ui, t!("redact.repeats.title"));
    ui.label(t!("redact.repeats.hint"));
    if !repeats.pages.is_empty() {
        let pages: Vec<usize> = repeats.pages.iter().map(|p| p.0).collect();
        let count: usize = repeats.pages.iter().map(|p| p.1).sum();
        let text = t!(
            "redact.repeats.pages",
            count = count,
            pages = page_list(&pages)
        );
        ui.label(format!("• {text}"));
    }
    let kinds: BTreeSet<Place> = repeats.places.iter().map(|p| p.0).collect();
    for kind in kinds {
        let mut texts = repeats.places.iter().filter(|p| p.0 == kind);
        let shown: Vec<String> = texts
            .by_ref()
            .take(LISTED)
            .map(|p| format!("„{}“", p.1))
            .collect();
        let more = if texts.next().is_some() { " …" } else { "" };
        ui.label(format!("• {}: {}{more}", place(kind), shown.join(", ")));
    }
    if repeats.limited {
        ui.weak(t!("redact.repeats.limited"));
    }
}

fn done_ui(ui: &mut egui::Ui, done: &Done, path: &str) {
    ui.strong(t!("redact.done.title"));
    ui.label(path);
    ui.add_space(6.0);
    ui.label(t!("redact.done.checked"));
    for line in removed_lines(&done.removed, done.marks) {
        ui.label(format!("• {line}"));
    }
    if !done.pictures.is_empty() {
        let pages: Vec<usize> = done.pictures.iter().copied().collect();
        ui.label(format!(
            "• {}",
            t!("redact.done.pictures", pages = page_list(&pages))
        ));
    }
    if done.signatures > 0 {
        ui.label(format!("• {}", t!("redact.done.signed")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_marks_are_not_counted_as_comments() {
        let removed = Removed {
            characters: 6,
            comments: 3,
            ..Removed::default()
        };
        assert_eq!(removed_lines(&removed, 2).len(), 2);
        assert_eq!(removed_lines(&removed, 3).len(), 1);
        assert!(removed_lines(&Removed::default(), 1).is_empty());
    }

    /// Everything the window can show is drawn at its smallest size.
    #[test]
    fn every_state_of_the_window_is_drawn() {
        let done = Done {
            pictures: BTreeSet::from([0, 2]),
            signatures: 1,
            marks: 1,
            ..Done::default()
        };
        let repeats = Repeats {
            pages: vec![(3, 2)],
            places: vec![(Place::Bookmark, "a".into()), (Place::Field, "b".into())],
            limited: true,
        };
        let phases = [
            Phase::Waiting,
            Phase::NoMarks,
            Phase::Failed("why".into()),
            Phase::Finished(done, PathBuf::from("new.pdf")),
        ];
        for phase in phases {
            let mut dlg = RedactApply {
                phase,
                refused: Some("no".into()),
                ..RedactApply::default()
            };
            let ctx = egui::Context::default();
            let mut out = ctx.run_ui(Default::default(), |ui| {
                assert!(apply_ui(ui, &mut dlg, false).is_none());
                assert!(apply_ui(ui, &mut dlg, true).is_none());
                repeats_ui(ui, &repeats);
            });
            out.textures_delta.clear();
        }
    }

    #[test]
    fn a_long_list_of_pages_is_cut() {
        assert_eq!(page_list(&[0, 4]), "1, 5");
        let all: Vec<usize> = (0..30).collect();
        assert!(page_list(&all).ends_with("12 …"));
    }

    #[test]
    fn dropping_a_job_cancels_it() {
        let ctx = egui::Context::default();
        let (tx, rx) = channel();
        let job = Job::start(&ctx, "test", move |progress| {
            while !progress.cancel.is_cancelled() {
                std::thread::yield_now();
            }
            let _ = tx.send(());
            Ok(())
        });
        let job = job.unwrap();
        assert!(job.poll().is_none());
        drop(job);
        let ended = rx.recv_timeout(Duration::from_secs(30));
        assert!(ended.is_ok());
    }

    #[test]
    fn a_panic_is_a_failure() {
        let ctx = egui::Context::default();
        let job = Job::<()>::start(&ctx, "test", |_| panic!("on purpose")).unwrap();
        let result = job.result.recv_timeout(Duration::from_secs(30)).unwrap();
        assert!(matches!(result, Err(Failure::Engine(_))));
    }
}
