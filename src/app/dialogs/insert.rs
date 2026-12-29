//! The Insert Pages window (Organize → Insert Pages…): the pages of another PDF file go into the
//! active document before or after the page in view, at the start or at the end. The other file
//! is read on a thread of its own (`ImportSet`, so the PDF worker never parses it); the pages
//! then go through the same path as every page operation (`App::request_pages`), so the insertion
//! can be undone.

use std::path::Path;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::pdf::edit::{EditError, ImportSet, PageOp, Source};
use crate::print::{RangeError, parse_range};

/// Where the pages go, relative to the page in view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum Place {
    #[default]
    After,
    Before,
    Start,
    End,
}

impl Place {
    /// The page the pages are put before, in a document of `count` pages with `current` in view.
    pub(in crate::app) fn index(self, current: usize, count: usize) -> usize {
        match self {
            Place::After => (current + 1).min(count),
            Place::Before => current.min(count),
            Place::Start => 0,
            Place::End => count,
        }
    }
}

pub(super) enum Failure {
    Range(RangeError),
    Edit(EditError),
    Io(String),
}

/// The other file is being read.
struct Reading {
    doc: DocId,
    place: Place,
    rx: Receiver<Result<ImportSet, Failure>>,
}

#[derive(Default)]
pub(in crate::app) struct InsertDialog {
    pub(in crate::app) path: Option<PathBuf>,
    range_text: String,
    place: Place,
    error: Option<String>,
    reading: Option<Reading>,
    /// The file asked for a password (shown after the first refusal, #73). Never saved or logged.
    password: String,
    ask_password: bool,
    /// Changes every time the password is dropped: the field gets a new id, so the undo history of the
    /// old text edit (which holds the old password) is not reachable any more.
    password_epoch: u32,
}

impl InsertDialog {
    /// The password is not kept longer than the file it belongs to.
    fn forget_password(&mut self) {
        self.clear_password();
        self.ask_password = false;
    }

    fn clear_password(&mut self) {
        self.password.clear();
        self.password_epoch = self.password_epoch.wrapping_add(1);
    }
}

enum Request {
    Browse,
    Insert,
    Close,
}

/// Reads the file and takes the pages (all of them when `range` is empty).
pub(super) fn read_pages(
    path: &Path,
    range: &str,
    password: Option<&str>,
) -> Result<ImportSet, Failure> {
    let bytes = std::fs::read(path).map_err(|e| Failure::Io(e.to_string()))?;
    let source = Source::open(&bytes, password).map_err(Failure::Edit)?;
    // As Split and Merge: a file whose permissions forbid assembling is not taken apart, or its
    // pages would end up in a document without the protection.
    if !source.may_assemble() {
        return Err(Failure::Edit(EditError::PagesForbidden));
    }
    let count = source.count();
    let pages = if range.trim().is_empty() {
        (0..count).collect()
    } else {
        parse_range(range, count).map_err(Failure::Range)?
    };
    source.take(&pages).map_err(Failure::Edit)
}

pub(super) fn message(failure: &Failure) -> String {
    match failure {
        Failure::Io(e) => t!("insert.err.read", error = e),
        Failure::Edit(EditError::Encrypted) => t!("insert.err.password"),
        Failure::Edit(EditError::Undecrypted) => t!("edit.error.undecrypted"),
        Failure::Edit(EditError::WrongPassword) => t!("insert.err.wrong_password"),
        Failure::Edit(EditError::PagesForbidden) => t!("insert.err.forbidden"),
        Failure::Edit(e) => t!("insert.err.unreadable", error = format!("{e:?}")),
        Failure::Range(e) => match e {
            RangeError::Empty => t!("print.err.empty"),
            RangeError::Syntax(part) => t!("print.err.syntax", part = part),
            RangeError::OutOfRange { page, count } => {
                t!("print.err.out_of_range", page = page, count = count)
            }
            RangeError::Reversed(part) => t!("print.err.reversed", part = part),
        },
    }
}

impl App {
    /// Organize → Insert Pages…
    pub(in crate::app) fn open_insert_dialog(&mut self) {
        self.insert_dlg.error = None;
        let busy = self.insert_dlg.reading.is_some();
        self.insert_win.open_for(self.here(), busy);
    }

    pub(in crate::app) fn insert_window(&mut self, ctx: &egui::Context) {
        self.poll_insert(ctx);
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("insert.title"),
            default_size: [480.0, 300.0],
            min_size: [400.0, 260.0],
            on_top: false,
        };
        let (current, count) = self
            .doc()
            .map_or((0, 0), |d| (d.view.current, d.pages.len()));
        let mut window = std::mem::replace(&mut self.insert_win, ToolWindow::new("insert"));
        let mut state = std::mem::take(&mut self.cfg.insert_window);
        let before = state.clone();
        let mut dlg = std::mem::take(&mut self.insert_dlg);
        let mut request = None;
        window.show(ctx, native, &spec, &mut state, |ui| {
            request = insert_ui(ui, &mut dlg, current, count);
        });
        self.insert_win = window;
        if state != before {
            self.cfg_dirty = true;
        }
        self.cfg.insert_window = state;
        match request {
            Some(Request::Browse) => {
                let mut dialog = rfd::FileDialog::new()
                    .set_title(t!("insert.pick"))
                    .add_filter(t!("filter.pdf"), &["pdf"]);
                if let Some(dir) = dlg.path.as_deref().and_then(Path::parent) {
                    dialog = dialog.set_directory(dir);
                }
                if let Some(path) = crate::modal::pick_file(dialog) {
                    dlg.path = Some(path);
                    dlg.error = None;
                    dlg.forget_password();
                }
            }
            Some(Request::Insert) => self.start_reading(ctx, &mut dlg),
            Some(Request::Close) => {
                dlg.forget_password();
                self.insert_win.close();
            }
            None => {}
        }
        self.insert_dlg = dlg;
    }

    fn start_reading(&mut self, ctx: &egui::Context, dlg: &mut InsertDialog) {
        if let Some(error) = self.other_document(&self.insert_win) {
            dlg.error = Some(error);
            return;
        }
        let (Some(path), Some(doc)) = (dlg.path.clone(), self.doc().map(|d| d.id)) else {
            return;
        };
        let (tx, rx) = channel();
        let repaint = ctx.clone();
        let range = dlg.range_text.clone();
        // Only the reading thread gets the password.
        let password = dlg.ask_password.then(|| dlg.password.clone());
        let spawned = std::thread::Builder::new()
            .name("pdf-import".into())
            .spawn(move || {
                let _ = tx.send(read_pages(&path, &range, password.as_deref()));
                repaint.request_repaint();
            });
        match spawned {
            Ok(_) => {
                dlg.error = None;
                dlg.reading = Some(Reading {
                    doc,
                    place: dlg.place,
                    rx,
                });
            }
            Err(e) => dlg.error = Some(t!("insert.err.read", error = e)),
        }
    }

    /// Takes the answer of the reading thread: the pages go into the document.
    fn poll_insert(&mut self, ctx: &egui::Context) {
        let Some(reading) = self.insert_dlg.reading.as_ref() else {
            return;
        };
        let result = match reading.rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(100));
                return;
            }
            Err(TryRecvError::Disconnected) => Err(Failure::Io("internal error".into())),
        };
        let Some(reading) = self.insert_dlg.reading.take() else {
            return;
        };
        match result {
            Err(failure) => {
                let dlg = &mut self.insert_dlg;
                if matches!(
                    failure,
                    Failure::Edit(
                        EditError::Encrypted | EditError::WrongPassword | EditError::PagesForbidden
                    )
                ) {
                    dlg.ask_password = true;
                    dlg.clear_password();
                }
                dlg.error = Some(message(&failure));
            }
            Ok(set) => {
                self.insert_dlg.forget_password();
                // The document the pages were meant for may be gone, or another one is shown.
                let Some(doc) = self.doc().filter(|d| d.id == reading.doc) else {
                    self.insert_dlg.error = Some(t!("insert.err.moved"));
                    return;
                };
                let at = reading.place.index(doc.view.current, doc.pages.len());
                let count = set.len();
                self.request_pages(PageOp::Insert {
                    set: Arc::new(set),
                    at,
                });
                self.info(t!("insert.done", count = count));
                self.insert_win.close();
            }
        }
    }

    /// Organize → Blank Page: after the page in view.
    pub(in crate::app) fn blank_page(&mut self) {
        let Some(doc) = self.doc() else {
            return;
        };
        let at = Place::After.index(doc.view.current, doc.pages.len());
        self.request_pages(PageOp::Blank { at });
    }
}

fn insert_ui(
    ui: &mut egui::Ui,
    dlg: &mut InsertDialog,
    current: usize,
    count: usize,
) -> Option<Request> {
    let mut request = None;
    let busy = dlg.reading.is_some();
    egui::Grid::new("insert_grid")
        .num_columns(2)
        .spacing([14.0, 10.0])
        .show(ui, |ui| {
            ui.label(t!("insert.file"));
            ui.horizontal(|ui| {
                let name = dlg.path.as_ref().and_then(|p| p.file_name()).map_or_else(
                    || t!("insert.no_file"),
                    |n| n.to_string_lossy().into_owned(),
                );
                ui.add(egui::Label::new(name).truncate());
                if ui
                    .add_enabled(!busy, egui::Button::new(t!("insert.browse")))
                    .clicked()
                {
                    request = Some(Request::Browse);
                }
            });
            ui.end_row();

            ui.label(t!("insert.pages"));
            ui.add_enabled(
                !busy,
                egui::TextEdit::singleline(&mut dlg.range_text)
                    .hint_text(t!("insert.pages.hint"))
                    .desired_width(uizoom::px(ui.ctx(), 200.0)),
            );
            ui.end_row();

            if dlg.ask_password {
                ui.label(t!("insert.password"));
                let field = ui.add_enabled(
                    !busy,
                    egui::TextEdit::singleline(&mut dlg.password)
                        .id_salt(("insert_password", dlg.password_epoch))
                        .password(true)
                        .desired_width(uizoom::px(ui.ctx(), 200.0)),
                );
                if field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    request = Some(Request::Insert);
                }
                ui.end_row();
            }

            ui.label(t!("insert.place"));
            ui.add_enabled_ui(!busy, |ui| {
                ui.vertical(|ui| {
                    ui.radio_value(
                        &mut dlg.place,
                        Place::After,
                        t!("insert.after", page = current + 1),
                    );
                    ui.radio_value(
                        &mut dlg.place,
                        Place::Before,
                        t!("insert.before", page = current + 1),
                    );
                    ui.radio_value(&mut dlg.place, Place::Start, t!("insert.start"));
                    ui.radio_value(&mut dlg.place, Place::End, t!("insert.end", count = count));
                });
            });
            ui.end_row();
        });
    ui.add_space(8.0);
    if let Some(error) = &dlg.error {
        ui.colored_label(ui.visuals().error_fg_color, error);
    }
    if busy {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(t!("insert.reading"));
        });
    }
    ui.with_layout(egui::Layout::bottom_up(egui::Align::Max), |ui| {
        ui.horizontal(|ui| {
            let insert = egui::Button::new(t!("insert.insert"));
            if ui
                .add_enabled(dlg.path.is_some() && !busy, insert)
                .clicked()
            {
                request = Some(Request::Insert);
            }
            if ui.button(t!("insert.close")).clicked() {
                request = Some(Request::Close);
            }
        });
    });
    request
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_place_is_a_page_to_put_the_pages_before() {
        assert_eq!(Place::After.index(0, 3), 1);
        assert_eq!(Place::After.index(2, 3), 3);
        assert_eq!(Place::Before.index(2, 3), 2);
        assert_eq!(Place::Start.index(2, 3), 0);
        assert_eq!(Place::End.index(1, 3), 3);
        assert_eq!(Place::After.index(9, 3), 3);
    }

    #[test]
    fn a_source_that_forbids_assembling_is_refused() {
        use crate::pdf::edit::{NewSecurity, Security, SecurityChange, clean_with};
        use lopdf::{Document, Object, Permissions, dictionary};
        let locked = Security::Change(SecurityChange {
            current_owner: String::new(),
            new: Some(NewSecurity {
                open: String::new(),
                owner: "majitel".into(),
                permissions: Permissions::all()
                    - Permissions::ASSEMBLABLE
                    - Permissions::MODIFIABLE,
            }),
        });
        let mut doc = Document::with_version("1.7");
        let pages = doc.new_object_id();
        let page = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages,
            "MediaBox" => vec![0.into(), 0.into(), 300.into(), 200.into()],
        });
        doc.objects.insert(
            pages,
            dictionary! { "Type" => "Pages", "Count" => 1, "Kids" => vec![Object::from(page)] }
                .into(),
        );
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        doc.trailer.set("Root", catalog);
        let mut plain = Vec::new();
        doc.save_to(&mut plain).unwrap();
        let owned = clean_with(&plain, None, None, &locked).unwrap().bytes;
        let dir = std::env::temp_dir();
        let id = std::process::id();
        let (plain_path, owned_path) = (
            dir.join(format!("mmpdfedit-insert-plain-{id}.pdf")),
            dir.join(format!("mmpdfedit-insert-owned-{id}.pdf")),
        );
        std::fs::write(&plain_path, plain).unwrap();
        std::fs::write(&owned_path, owned).unwrap();
        let with_owner = read_pages(&owned_path, "", Some("majitel"));
        let wrong = read_pages(&owned_path, "", Some("zle"));
        let refused = read_pages(&owned_path, "", None);
        let refused_range = read_pages(&owned_path, "1", None);
        let allowed = read_pages(&plain_path, "", None);
        let _ = std::fs::remove_file(&plain_path);
        let _ = std::fs::remove_file(&owned_path);
        for r in [refused, refused_range] {
            let failure = r.expect_err("refused");
            assert!(matches!(failure, Failure::Edit(EditError::PagesForbidden)));
            assert_eq!(message(&failure), t!("insert.err.forbidden"));
        }
        assert!(allowed.is_ok());
        // The owner password allows it (#166); a wrong one is reported.
        assert_eq!(with_owner.ok().expect("owner").len(), 1);
        assert!(matches!(
            wrong,
            Err(Failure::Edit(EditError::WrongPassword))
        ));
    }
}
