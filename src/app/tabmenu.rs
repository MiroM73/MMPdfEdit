//! The context menu of a document tab (#87): Rename, Move, Close, Duplicate, Copy full file name,
//! Open containing folder, Document properties. The menu returns a [`TabCmd`] for the clicked tab
//! (not the active one); `run_tab_command` carries it out.

use crate::app::document::{lexical_key, path_key};
use crate::app::*;
use crate::pdf::DocProperties;
use crate::pdf::fileinfo;
use std::path::Path;

/// What the menu of a tab asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum TabCmd {
    Rename,
    Move,
    Close,
    Duplicate,
    CopyName,
    OpenFolder,
    Properties,
}

/// The Rename window: the new name of the file of a document.
pub(in crate::app) struct RenameState {
    pub doc: DocId,
    pub input: String,
    pub error: Option<String>,
    pub focus: bool,
}

/// The Document Properties window: what the worker answered for a document.
pub(in crate::app) struct PropertiesState {
    pub doc: DocId,
    pub path: PathBuf,
    pub pages: usize,
    /// First page, points.
    pub page_size: Option<(f32, f32)>,
    /// `None` until the worker answers.
    pub result: Option<Result<DocProperties, String>>,
}

impl App {
    /// Why the file of the tab cannot be renamed or moved now (`None`: it can).
    fn relocate_blocked(&self, index: usize) -> Option<String> {
        let tab = self.tabs.get(index)?;
        let Some(doc) = tab.doc.as_ref() else {
            return Some(t!("tabmenu.not_open"));
        };
        if tab.relocating || self.saving.busy(doc.id) {
            return Some(t!("save.busy"));
        }
        if doc.edit.unsaved() || tab.read_from.is_some() {
            return Some(t!("tabmenu.save_first"));
        }
        if self.print_job.as_ref().is_some_and(|j| j.doc() == doc.id) {
            return Some(t!("tabmenu.printing"));
        }
        None
    }

    /// The entries of the menu of the tab `index`.
    pub(in crate::app) fn tab_menu(&self, ui: &mut egui::Ui, index: usize) -> Option<TabCmd> {
        let mut chosen = None;
        let blocked = self.relocate_blocked(index);
        let has_doc = self.tabs.get(index).is_some_and(|t| t.doc.is_some());
        let has_file = self.tabs.get(index).is_some_and(|t| t.path.is_file());
        let mut item =
            |ui: &mut egui::Ui, cmd: TabCmd, key: &str, enabled: bool, why: &Option<String>| {
                let response = ui.add_enabled(enabled, egui::Button::new(t!(key)));
                let response = match why {
                    Some(why) if !enabled => response.on_disabled_hover_text(why.as_str()),
                    _ => response,
                };
                if response.clicked() {
                    chosen = Some(cmd);
                    ui.close();
                }
            };
        item(
            ui,
            TabCmd::Rename,
            "tabmenu.rename",
            blocked.is_none(),
            &blocked,
        );
        item(
            ui,
            TabCmd::Move,
            "tabmenu.move",
            blocked.is_none(),
            &blocked,
        );
        ui.separator();
        item(ui, TabCmd::Close, "tabmenu.close", true, &None);
        item(
            ui,
            TabCmd::Duplicate,
            "tabmenu.duplicate",
            has_doc,
            &Some(t!("tabmenu.not_open")),
        );
        ui.separator();
        item(ui, TabCmd::CopyName, "tabmenu.copy_name", true, &None);
        item(
            ui,
            TabCmd::OpenFolder,
            "tabmenu.open_folder",
            has_file,
            &None,
        );
        ui.separator();
        item(
            ui,
            TabCmd::Properties,
            "tabmenu.properties",
            has_doc,
            &Some(t!("tabmenu.not_open")),
        );
        chosen
    }

    pub(in crate::app) fn run_tab_command(
        &mut self,
        ctx: &egui::Context,
        index: usize,
        cmd: TabCmd,
    ) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        let path = tab.path.clone();
        match cmd {
            TabCmd::Close => self.request_close_tab(index),
            TabCmd::CopyName => ctx.copy_text(path.to_string_lossy().into_owned()),
            TabCmd::OpenFolder => {
                if let Err(e) = reveal(&path) {
                    self.info(t!("tabmenu.folder_failed", error = e));
                }
            }
            TabCmd::Duplicate => {
                self.activate_tab(index);
                self.duplicate_active();
            }
            TabCmd::Rename => {
                if self.relocate_blocked(index).is_some() {
                    return;
                }
                let Some(doc) = tab.doc.as_ref().map(|d| d.id) else {
                    return;
                };
                self.rename = Some(RenameState {
                    doc,
                    input: tab.name(),
                    error: None,
                    focus: true,
                });
                self.rename_win.open();
            }
            TabCmd::Move => {
                if self.relocate_blocked(index).is_some() {
                    return;
                }
                let mut dialog = rfd::FileDialog::new()
                    .set_title(t!("dialog.move_pdf"))
                    .add_filter(t!("filter.pdf"), &["pdf"]);
                if let Some(dir) = path.parent() {
                    dialog = dialog.set_directory(dir);
                }
                dialog = dialog.set_file_name(tab.name());
                if let Some(target) = dialog.save_file() {
                    self.start_relocate(index, target);
                }
            }
            TabCmd::Properties => {
                let Some(doc) = tab.doc.as_ref() else {
                    return;
                };
                let id = doc.id;
                self.properties = Some(PropertiesState {
                    doc: id,
                    path,
                    pages: doc.pages.len(),
                    page_size: doc.pages.first().map(|p| (p.width, p.height)),
                    result: None,
                });
                self.pdf.properties(id);
                self.properties_win.open();
            }
        }
    }

    /// Asks the worker to move the file of the tab `index` to `target`.
    pub(in crate::app) fn start_relocate(&mut self, index: usize, target: PathBuf) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        let Some(id) = tab.doc.as_ref().map(|d| d.id) else {
            return;
        };
        let key = lexical_key(&target);
        if tab.matches(&key) {
            return;
        }
        if (0..self.tabs.len()).any(|i| i != index && self.tabs[i].matches(&key)) {
            self.info(t!("save.error.open"));
            return;
        }
        if target.exists() {
            self.info(t!("tabmenu.exists", path = target.display()));
            return;
        }
        self.tabs[index].relocating = true;
        self.pdf.relocate(id, target);
        self.info(t!("tabmenu.moving"));
    }

    /// The worker answered [`Request::Relocate`](crate::pdf::service): the tab follows its file.
    pub(in crate::app) fn relocated(
        &mut self,
        doc: DocId,
        to: PathBuf,
        result: Result<crate::pdf::edit::Stamp, PdfError>,
    ) {
        let Some(index) = self.tab_of(doc) else {
            return;
        };
        let tab = &mut self.tabs[index];
        tab.relocating = false;
        let stamp = match result {
            Ok(stamp) => stamp,
            Err(e) => {
                self.info(t!("tabmenu.failed", error = e));
                return;
            }
        };
        self.pdf.relocated(doc, to.clone());
        if let Some(view) = tab.doc.as_mut() {
            if view.edit.stamp.is_some() {
                view.edit.stamp = stamp;
            }
            // The comments are read from the other file again when they are needed.
            view.pane.comments = crate::panes::CommentList::Unknown;
        }
        let old = lexical_key(&tab.path);
        let key = lexical_key(&to);
        tab.canonical = Some(path_key(&to));
        tab.lexical = key.clone();
        tab.path = to.clone();
        self.cfg
            .recent_files
            .retain(|p| lexical_key(Path::new(p)) != old && lexical_key(Path::new(p)) != key);
        self.cfg.push_recent(&to.to_string_lossy());
        self.cfg_dirty = true;
        self.session_structure_changed = true;
        self.scroll_to_active_tab = true;
        self.info(t!("tabmenu.moved", path = to.display()));
    }

    /// The worker answered [`Request::Properties`](crate::pdf::service).
    pub(in crate::app) fn properties_received(
        &mut self,
        doc: DocId,
        result: Result<DocProperties, PdfError>,
    ) {
        if let Some(state) = self.properties.as_mut()
            && state.doc == doc
        {
            state.result = Some(result.map_err(|e| e.to_string()));
        }
    }

    /// Checks the name typed in the Rename window and starts the move; the error text otherwise.
    pub(in crate::app) fn rename_to(&mut self, doc: DocId, name: &str) -> Result<(), String> {
        let name = name.trim();
        fileinfo::check_file_name(name).map_err(|e| {
            t!(match e {
                fileinfo::NameError::Empty => "tabmenu.name.empty",
                fileinfo::NameError::BadCharacter => "tabmenu.name.character",
                fileinfo::NameError::Reserved => "tabmenu.name.reserved",
                fileinfo::NameError::BadEnd => "tabmenu.name.end",
            })
        })?;
        let index = self.tab_of(doc).ok_or_else(|| t!("tabmenu.not_open"))?;
        let dir = self.tabs[index].path.parent().map(Path::to_path_buf);
        let target = dir.unwrap_or_default().join(name);
        let same = self.tabs[index].matches(&lexical_key(&target));
        if !same && target.exists() {
            return Err(t!("tabmenu.exists", path = target.display()));
        }
        if let Some(why) = self.relocate_blocked(index) {
            return Err(why);
        }
        self.start_relocate(index, target);
        Ok(())
    }
}

/// Shows the file in Explorer (selected); other systems open its folder.
fn reveal(path: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // The path is quoted by hand: with `arg` the whole `/select,…` would be quoted when the
        // path has spaces, and Explorer then opens the wrong folder.
        std::process::Command::new("explorer")
            .raw_arg(format!("/select,\"{}\"", path.display()))
            .spawn()
            .map(|_| ())
    }
    #[cfg(not(windows))]
    {
        open::that_detached(path.parent().unwrap_or(path))
    }
}
