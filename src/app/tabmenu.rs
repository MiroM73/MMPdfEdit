//! The context menu of a document tab (#87): Rename, Move, Close, Duplicate, Copy full file name,
//! Open containing folder, Document properties. The menu returns a [`TabCmd`] for the clicked tab
//! (not the active one); `run_tab_command` carries it out.

use crate::app::document::{lexical_key, path_key};
use crate::app::tabs::{CloseSet, TitleStyle, tabs_to_close};
use crate::app::window_state::{WinId, tabs_of};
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
    /// Close Other Tabs / Close Tabs to the Right (#92).
    CloseOthers,
    CloseRight,
    Duplicate,
    /// Move to New Window / Move to Window (#130).
    NewWindow,
    ToWindow(WinId),
    /// New Window: the document in one more window.
    SecondView,
    /// Tab Title Style: the choice made.
    TitleStyle(TitleStyle),
    CopyName,
    /// The file itself on the clipboard (Explorer can paste it).
    CopyFile,
    OpenFolder,
    MoveToTrash,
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
    /// The four entries as typed (#91); filled when the answer arrives.
    pub fields: Option<crate::pdf::edit::InfoFields>,
    /// Apply was pressed before the document was ready for editing: sent when it is.
    pub queued: Option<crate::pdf::edit::InfoFields>,
}

impl App {
    /// Why the file of the tab cannot be renamed or moved now (`None`: it can).
    fn relocate_blocked(&self, index: usize) -> Option<String> {
        let tab = self.tabs.get(self.holder(index))?;
        let Some(doc) = tab.doc.as_ref() else {
            return Some(t!("tabmenu.not_open"));
        };
        if tab.relocating || self.saving.busy(doc.id) {
            return Some(t!("save.busy"));
        }
        if tab.signed.is_some() {
            return Some(t!("signed.no_file"));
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
        let blocked = self.relocate_blocked(index);
        // The window is that of the clicked tab, the document may be in another view (#130).
        let window = self.tabs.get(index).map_or(self.win.id, |t| t.window);
        let tab = self.tabs.get(self.holder(index));
        let has_doc = tab.is_some_and(|t| t.doc.is_some());
        let unsaved = tab
            .and_then(|t| t.doc.as_ref())
            .is_some_and(|d| d.edit.unsaved());
        // The other tabs are those of the same window.
        let own = tabs_of(&self.tabs, window);
        let others = own.len() > 1;
        let right = own.last().is_some_and(|&last| last != index);
        let not_open = Some(t!("tabmenu.not_open"));
        let windows_only = (!crate::shellfile::SUPPORTED).then(|| t!("tabmenu.windows_only"));
        // The file of a document that is not open is not asked for on this thread (#57). The rule
        // is the one of the Share tab and the quick access toolbar (#160); here a tab that is not
        // loaded yet is what "no document" means.
        let copy_why =
            commands::copy_file_why(crate::shellfile::SUPPORTED, has_doc, has_doc, unsaved).map(
                |key| {
                    if key == "command.no_document" {
                        t!("tabmenu.not_open")
                    } else {
                        t!(key)
                    }
                },
            );
        let signed = tab.is_some_and(|t| t.signed.is_some());
        let no_file = signed.then(|| t!("signed.no_file"));
        let copy_why = no_file.clone().or(copy_why);
        let folder_why = match has_doc {
            true => no_file.clone(),
            false => not_open.clone(),
        };
        let trash_why = windows_only.or_else(|| blocked.clone());
        let item =
            |ui: &mut egui::Ui, cmd: TabCmd, key: &str, why: &Option<String>| -> Option<TabCmd> {
                let enabled = why.is_none();
                let response = ui.add_enabled(enabled, egui::Button::new(t!(key)));
                let response = match why {
                    Some(why) => response.on_disabled_hover_text(why.as_str()),
                    None => response,
                };
                if response.clicked() {
                    ui.close();
                    return Some(cmd);
                }
                None
            };
        let mut chosen = None;
        let mut pick = |c: Option<TabCmd>| chosen = c.or(chosen);
        pick(item(ui, TabCmd::Rename, "tabmenu.rename", &blocked));
        pick(item(ui, TabCmd::Move, "tabmenu.move", &blocked));
        ui.separator();
        pick(item(ui, TabCmd::Close, "tabmenu.close", &None));
        let none_to_close = Some(t!("tabmenu.no_other"));
        pick(item(
            ui,
            TabCmd::CloseOthers,
            "tabmenu.close_others",
            &(if others { None } else { none_to_close.clone() }),
        ));
        pick(item(
            ui,
            TabCmd::CloseRight,
            "tabmenu.close_right",
            &(if right { None } else { none_to_close }),
        ));
        pick(item(
            ui,
            TabCmd::Duplicate,
            "tabmenu.duplicate",
            &(if has_doc { None } else { not_open.clone() }),
        ));
        ui.separator();
        let no_window = match (self.windows.native, others) {
            (false, _) => Some(t!("tabmenu.no_windows")),
            (_, false) => Some(t!("tabmenu.only_tab")),
            _ => None,
        };
        pick(item(
            ui,
            TabCmd::NewWindow,
            "tabmenu.new_window",
            &no_window,
        ));
        let no_view = match (self.windows.native, has_doc) {
            (false, _) => Some(t!("tabmenu.no_windows")),
            (_, false) => not_open.clone(),
            _ => None,
        };
        pick(item(
            ui,
            TabCmd::SecondView,
            "tabmenu.second_view",
            &no_view,
        ));
        let windows = self.other_windows(window);
        if !windows.is_empty() {
            let mut to = None;
            ui.menu_button(t!("tabmenu.to_window"), |ui| {
                for (id, name) in windows {
                    if ui.button(name).clicked() {
                        to = Some(TabCmd::ToWindow(id));
                        ui.close();
                    }
                }
            });
            pick(to);
        }
        ui.separator();
        let current = TitleStyle::from_id(&self.cfg.tab_title);
        let mut style = None;
        ui.menu_button(t!("tabmenu.title_style"), |ui| {
            for s in TitleStyle::ALL {
                if ui.selectable_label(s == current, t!(s.label())).clicked() {
                    style = Some(TabCmd::TitleStyle(s));
                    ui.close();
                }
            }
        });
        pick(style);
        pick(item(ui, TabCmd::CopyName, "tabmenu.copy_name", &no_file));
        pick(item(ui, TabCmd::CopyFile, "tabmenu.copy_file", &copy_why));
        pick(item(
            ui,
            TabCmd::OpenFolder,
            "tabmenu.open_folder",
            &folder_why,
        ));
        ui.separator();
        pick(item(ui, TabCmd::MoveToTrash, "tabmenu.trash", &trash_why));
        pick(item(
            ui,
            TabCmd::Properties,
            "tabmenu.properties",
            &(if has_doc { None } else { not_open }),
        ));
        chosen
    }

    pub(in crate::app) fn run_tab_command(
        &mut self,
        ctx: &egui::Context,
        index: usize,
        cmd: TabCmd,
    ) {
        self.bring_document(index);
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        // The menu does not offer these for a signed version: it has no file of its own (#173).
        if tab.signed.is_some()
            && matches!(
                cmd,
                TabCmd::CopyFile | TabCmd::CopyName | TabCmd::OpenFolder
            )
        {
            return;
        }
        let path = tab.path.clone();
        match cmd {
            TabCmd::Close => self.request_close_tab(index),
            TabCmd::CloseOthers => {
                let own = tabs_of(&self.tabs, tab.window);
                let set = tabs_to_close(CloseSet::Others, &own, index);
                self.request_close_tabs(&set, Some(index));
            }
            TabCmd::CloseRight => {
                let own = tabs_of(&self.tabs, tab.window);
                let set = tabs_to_close(CloseSet::Right, &own, index);
                self.request_close_tabs(&set, Some(index));
            }
            TabCmd::NewWindow => self.move_tab_to_window(index, None),
            TabCmd::SecondView => self.show_in_new_window(index),
            TabCmd::ToWindow(window) => self.move_tab_to_window(index, Some(window)),
            TabCmd::TitleStyle(style) => {
                self.cfg.tab_title = style.id().to_owned();
                self.cfg_dirty = true;
            }
            TabCmd::CopyFile => match crate::shellfile::copy_file_to_clipboard(&path) {
                Ok(()) => self.info(t!("tabmenu.file_copied")),
                Err(e) => self.info(t!("tabmenu.copy_failed", error = e)),
            },
            TabCmd::MoveToTrash => self.trash_tab(index),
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
                self.rename_win.open_for((self.win.id, Some(doc)), false);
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
                if let Some(target) = self.save_target(dialog) {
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
                    fields: None,
                    queued: None,
                });
                self.pdf.properties(id);
                self.properties_win.open_for((self.win.id, Some(id)), false);
            }
        }
    }

    /// Tab menu → Move to Trash: asks, closes the tab and, once the worker let go of the file,
    /// sends it to the Recycle Bin (a file that PDFium holds open cannot be moved).
    fn trash_tab(&mut self, index: usize) {
        if self.relocate_blocked(index).is_some() {
            return;
        }
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        let Some(id) = tab.doc.as_ref().map(|d| d.id) else {
            return;
        };
        let path = tab.path.clone();
        let go = crate::modal::message(
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Warning)
                .set_title(t!("tabmenu.trash_title"))
                .set_description(t!("tabmenu.trash_text", path = path.display()))
                .set_buttons(rfd::MessageButtons::YesNo),
        ) == rfd::MessageDialogResult::Yes;
        if !go {
            return;
        }
        self.close_document(index);
        self.trashing.push((id, path));
        self.pdf.release(id);
    }

    /// The worker has let go of the file of a closed document: the file goes to the Recycle Bin.
    /// When that fails or is cancelled the document is opened again.
    pub(in crate::app) fn released(&mut self, doc: DocId) {
        let Some(at) = self.trashing.iter().position(|(id, _)| *id == doc) else {
            return;
        };
        let (_, path) = self.trashing.remove(at);
        match crate::shellfile::move_to_recycle_bin(&path) {
            Ok(crate::shellfile::Trashed::Done) => {
                let key = lexical_key(&path);
                self.cfg
                    .recent_files
                    .retain(|p| lexical_key(Path::new(p)) != key);
                self.cfg_dirty = true;
                self.info(t!("tabmenu.trashed", path = path.display()));
            }
            Ok(crate::shellfile::Trashed::Cancelled) => {
                self.open_file_at(path, true, None);
                self.info(t!("tabmenu.trash_cancelled"));
            }
            Err(e) => {
                self.open_file_at(path, true, None);
                self.info(t!("tabmenu.trash_failed", error = e));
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
        self.win.scroll_to_active_tab = true;
        self.info(t!("tabmenu.moved", path = to.display()));
    }

    /// The worker answered [`Request::Properties`](crate::pdf::service).
    pub(in crate::app) fn properties_received(
        &mut self,
        doc: DocId,
        result: Result<DocProperties, PdfError>,
    ) {
        self.report_properties(doc, &result);
        if let Some(state) = self.properties.as_mut()
            && state.doc == doc
        {
            if let Ok(p) = &result {
                state.fields = Some(crate::pdf::edit::InfoFields {
                    title: p.title.clone(),
                    author: p.author.clone(),
                    subject: p.subject.clone(),
                    keywords: p.keywords.clone(),
                });
            }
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
pub(in crate::app) fn reveal(path: &Path) -> std::io::Result<()> {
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
