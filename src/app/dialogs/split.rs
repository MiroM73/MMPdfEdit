//! The Split Document window (Organize → Split Document…, #105): the active document, as it is
//! shown, into several files. The work is a job of the saving code (`App::start_split`), so it
//! runs on a thread of its own with the bytes a save would write.

use std::sync::atomic::Ordering;

use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::pdf::edit::{Part, PlanError, SplitBy, every, part_names, ranges};
use crate::splitmerge::{self, DEFAULT_TEMPLATE, Progress, SplitSpec};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    Every,
    Ranges,
    Bookmarks,
    Size,
}

pub(in crate::app) struct SplitDialog {
    mode: Mode,
    pages: usize,
    ranges: String,
    megabytes: String,
    template: String,
    folder: Option<PathBuf>,
    /// The document the window was opened for; another one gets its own folder again.
    doc: Option<DocId>,
    running: Option<(DocId, Arc<Progress>)>,
}

impl Default for SplitDialog {
    fn default() -> Self {
        Self {
            mode: Mode::default(),
            pages: 1,
            ranges: String::new(),
            megabytes: "5".into(),
            template: DEFAULT_TEMPLATE.into(),
            folder: None,
            doc: None,
            running: None,
        }
    }
}

enum Request {
    Browse,
    Split(SplitBy),
    Close,
}

/// What the window shows of the document.
struct Shown {
    stem: String,
    pages: usize,
}

impl SplitDialog {
    /// How to split, or why the fields do not say.
    fn by(&self) -> Result<SplitBy, String> {
        match self.mode {
            Mode::Every => Ok(SplitBy::Every(self.pages.max(1))),
            Mode::Ranges => Ok(SplitBy::Ranges(self.ranges.clone())),
            Mode::Bookmarks => Ok(SplitBy::Bookmarks),
            Mode::Size => crate::cli::parse_megabytes(&self.megabytes)
                .map(SplitBy::Size)
                .ok_or_else(|| t!("split.err.zero")),
        }
    }

    /// The files known before the document is read (bookmarks and sizes are found then).
    fn preview(&self, pages: usize) -> Option<Result<Vec<Part>, PlanError>> {
        match self.mode {
            Mode::Every => Some(Ok(every(pages, self.pages))),
            Mode::Ranges if !self.ranges.trim().is_empty() => Some(ranges(&self.ranges, pages)),
            _ => None,
        }
    }
}

impl App {
    /// Organize → Split Document…
    pub(in crate::app) fn open_split_dialog(&mut self) {
        self.split_win.open_from(self.win.id, false);
    }

    pub(in crate::app) fn split_window(&mut self, ctx: &egui::Context) {
        if let Some((doc, _)) = &self.split_dlg.running
            && !self.saving.busy(*doc)
        {
            self.split_dlg.running = None;
        }
        if !self.split_win.is_open() {
            return;
        }
        let Some((id, shown, folder, allowed)) = self.active_tab().and_then(|tab| {
            let doc = tab.doc.as_ref()?;
            let shown = Shown {
                stem: splitmerge::stem(&tab.path),
                pages: doc.pages.len(),
            };
            let folder = tab.path.parent().map(PathBuf::from);
            Some((doc.id, shown, folder, doc.edit.pages_allowed))
        }) else {
            self.split_win.close();
            return;
        };
        if self.split_dlg.doc != Some(id) {
            self.split_dlg.doc = Some(id);
            self.split_dlg.folder = folder;
        }
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("split.title"),
            default_size: [520.0, 360.0],
            min_size: [460.0, 330.0],
            on_top: false,
        };
        let mut window = std::mem::replace(&mut self.split_win, ToolWindow::new("split"));
        let mut state = std::mem::take(&mut self.cfg.split_window);
        let before = state.clone();
        let mut dlg = std::mem::take(&mut self.split_dlg);
        let mut request = None;
        window.show(ctx, native, &spec, &mut state, |ui| {
            request = split_ui(ui, &mut dlg, &shown, allowed);
        });
        self.split_win = window;
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.split_window = state;
        match request {
            Some(Request::Browse) => {
                let mut dialog = rfd::FileDialog::new().set_title(t!("split.folder"));
                if let Some(folder) = &dlg.folder {
                    dialog = dialog.set_directory(folder);
                }
                if let Some(folder) = crate::modal::pick_folder(dialog) {
                    dlg.folder = Some(folder);
                }
            }
            Some(Request::Split(by)) => {
                if let Some(folder) = dlg.folder.clone() {
                    dlg.running = self.start_split(SplitSpec {
                        by,
                        template: dlg.template.clone(),
                        stem: shown.stem,
                        folder,
                    });
                }
            }
            Some(Request::Close) => self.split_win.close(),
            None => {}
        }
        self.split_dlg = dlg;
    }
}

fn split_ui(
    ui: &mut egui::Ui,
    dlg: &mut SplitDialog,
    shown: &Shown,
    allowed: bool,
) -> Option<Request> {
    let mut request = None;
    let running = dlg.running.clone();
    ui.add_enabled_ui(running.is_none(), |ui| {
        ui.horizontal(|ui| {
            ui.radio_value(&mut dlg.mode, Mode::Every, t!("split.every"));
            let count = egui::DragValue::new(&mut dlg.pages).range(1..=shown.pages.max(1));
            if ui.add(count).changed() {
                dlg.mode = Mode::Every;
            }
            ui.label(t!("split.pages"));
        });
        ui.horizontal(|ui| {
            ui.radio_value(&mut dlg.mode, Mode::Ranges, t!("split.ranges"));
            let field = egui::TextEdit::singleline(&mut dlg.ranges)
                .hint_text("1-3; 4, 6; 7-")
                .desired_width(f32::INFINITY);
            if ui.add(field).changed() {
                dlg.mode = Mode::Ranges;
            }
        });
        ui.radio_value(&mut dlg.mode, Mode::Bookmarks, t!("split.bookmarks"));
        ui.horizontal(|ui| {
            ui.radio_value(&mut dlg.mode, Mode::Size, t!("split.size"));
            let field = egui::TextEdit::singleline(&mut dlg.megabytes)
                .desired_width(uizoom::px(ui.ctx(), 60.0));
            if ui.add(field).changed() {
                dlg.mode = Mode::Size;
            }
            ui.label("MB");
        });
        ui.add_space(6.0);
        egui::Grid::new("split_names")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                ui.label(t!("split.template"));
                ui.add(egui::TextEdit::singleline(&mut dlg.template).desired_width(f32::INFINITY))
                    .on_hover_text(t!(
                        "split.template.help",
                        name = "{name}",
                        number = "{n}",
                        title = "{title}"
                    ));
                ui.end_row();
                ui.label(t!("split.folder"));
                ui.horizontal(|ui| {
                    if ui.button(t!("split.browse")).clicked() {
                        request = Some(Request::Browse);
                    }
                    let folder = dlg.folder.as_ref().map(|f| f.display().to_string());
                    let text = folder.unwrap_or_default();
                    ui.add(egui::Label::new(&text).truncate())
                        .on_hover_text(&text);
                });
                ui.end_row();
            });
    });
    ui.add_space(6.0);
    let by = dlg.by();
    let preview = dlg.preview(shown.pages);
    let problem = match (&by, &preview) {
        (Err(e), _) => Some(e.clone()),
        (_, Some(Err(e))) => Some(splitmerge::plan_message(e)),
        _ => None,
    };
    if let Some(problem) = &problem {
        ui.colored_label(ui.visuals().error_fg_color, problem);
    } else if let Some(Ok(parts)) = &preview {
        let names = part_names(&dlg.template, &shown.stem, parts);
        let first = names.first().cloned().unwrap_or_default();
        ui.label(t!("split.preview", count = parts.len(), name = first));
    } else {
        ui.label(t!("split.preview.later"));
    }
    if !allowed {
        ui.colored_label(
            ui.visuals().error_fg_color,
            t!("edit.error.pages_forbidden"),
        );
    }
    ui.add_space(6.0);
    if let Some((_, progress)) = &running {
        let done = progress.done.load(Ordering::Relaxed);
        let total = progress.total.load(Ordering::Relaxed);
        if total == 0 {
            ui.spinner();
        } else {
            let fraction = done as f32 / total as f32;
            ui.add(egui::ProgressBar::new(fraction).text(format!("{done} / {total}")));
        }
    }
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if ui.button(t!("insert.close")).clicked() {
            request = Some(Request::Close);
        }
        match &running {
            Some((_, progress)) => {
                if ui.button(t!("split.cancel")).clicked() {
                    progress.cancel.store(true, Ordering::Relaxed);
                }
            }
            None => {
                let ready = problem.is_none() && allowed && dlg.folder.is_some();
                if ui
                    .add_enabled(ready, egui::Button::new(t!("split.run")))
                    .clicked()
                    && let Ok(by) = by
                {
                    request = Some(Request::Split(by));
                }
            }
        }
    });
    request
}
