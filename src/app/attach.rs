//! Attached files in the program (#100): choosing and reading the file of the Attach File tool,
//! its icon bar, *Save attachment as…* and *Open*. Files are read and written on threads of their
//! own. The name of an attached file comes from the document and is never trusted
//! (`pdf::attach::safe_name`), a file that runs code is never opened from here, any other only
//! after asking.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::app::*;
use crate::pdf::annot::Annot;
use crate::pdf::attach::{
    AttachedFile, Attachment, ICON_SIZE, Icon, MAX_FILE, is_executable, safe_name,
};
use crate::pdf::edit::AnnotKey;
use crate::pdf::text::TextRect;
use crate::tools::PagePos;

/// The colour of a new attached file.
const COLOR: [u8; 3] = [255, 204, 51];

/// The file being read for the place that was clicked.
struct Picking {
    doc: DocId,
    at: PagePos,
    file: Receiver<Result<(String, Vec<u8>), String>>,
}

#[derive(Default)]
pub(in crate::app) struct AttachState {
    picking: Option<Picking>,
    /// What threads that write files have to say when they are done.
    writing: Vec<Receiver<String>>,
}

/// What becomes of the bytes of an attached file.
enum Target {
    Save(PathBuf),
    /// Into a new folder of the temporary files, then opened with its program.
    Open(String),
}

fn read_file(path: &Path) -> Result<(String, Vec<u8>), String> {
    let failed = |e: std::io::Error| t!("attach.error.file", error = e.to_string());
    let length = std::fs::metadata(path).map_err(failed)?.len();
    if length > MAX_FILE {
        return Err(t!("attach.error.too_big", limit = MAX_FILE / (1024 * 1024)));
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok((name, std::fs::read(path).map_err(failed)?))
}

/// Says where a file came from (Windows), so that programs treat it like a download.
fn mark_as_foreign(path: &Path) {
    if cfg!(windows) {
        let mut stream = path.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        // A file system without streams keeps no mark.
        let _ = std::fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n");
    }
}

/// A new empty folder for one opened file.
fn temp_folder() -> std::io::Result<PathBuf> {
    let base = std::env::temp_dir().join("MMPdfEdit").join("attachments");
    std::fs::create_dir_all(&base)?;
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let folder = base.join(format!("{}-{time}", std::process::id()));
    std::fs::create_dir(&folder)?;
    Ok(folder)
}

/// Writes the file and says what happened.
fn deliver(data: &[u8], target: Target) -> String {
    let written = match &target {
        Target::Save(path) => std::fs::write(path, data).map(|()| path.clone()),
        Target::Open(name) => temp_folder().and_then(|folder| {
            let path = folder.join(name);
            std::fs::File::create_new(&path)?.write_all(data)?;
            Ok(path)
        }),
    };
    let path = match written {
        Ok(path) => path,
        Err(e) => return t!("attach.error.write", error = e.to_string()),
    };
    mark_as_foreign(&path);
    match target {
        Target::Save(_) => t!("attach.saved", path = path.display()),
        Target::Open(name) => match open::that_detached(&path) {
            Ok(()) => t!("attach.opened", name = name),
            Err(e) => t!("attach.error.open", error = e.to_string()),
        },
    }
}

impl App {
    /// Every frame: a click of the tool, a file that was read, writers that are done.
    pub(in crate::app) fn attach_frame(&mut self, ctx: &egui::Context) {
        self.pick_attachment(ctx);
        self.take_attachment(ctx);
        let mut said = Vec::new();
        self.attaching.writing.retain(|r| match r.try_recv() {
            Ok(message) => {
                said.push(message);
                false
            }
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) => false,
        });
        for message in said {
            self.info(message);
        }
    }

    /// The Attach File tool was clicked: asks for the file and starts reading it.
    fn pick_attachment(&mut self, ctx: &egui::Context) {
        let Some(at) = self
            .tabs
            .get_mut(self.active)
            .and_then(|t| t.doc.as_mut())
            .and_then(|d| d.edit.attach_at.take())
        else {
            return;
        };
        let Some(doc) = self.doc().map(|d| d.id) else {
            return;
        };
        if self.printing_active() || self.attaching.picking.is_some() {
            return;
        }
        let Some(path) =
            crate::modal::pick_file(rfd::FileDialog::new().set_title(t!("attach.pick_file")))
        else {
            return;
        };
        let (tx, rx) = channel();
        let repaint = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("attach".into())
            .spawn(move || {
                let _ = tx.send(read_file(&path));
                repaint.request_repaint();
            });
        if spawned.is_ok() {
            self.attaching.picking = Some(Picking { doc, at, file: rx });
        }
    }

    fn take_attachment(&mut self, ctx: &egui::Context) {
        let Some(picking) = &self.attaching.picking else {
            return;
        };
        let result = match picking.file.try_recv() {
            Err(TryRecvError::Empty) => return,
            Ok(result) => Some(result),
            Err(TryRecvError::Disconnected) => None,
        };
        let Some(Picking { doc, at, .. }) = self.attaching.picking.take() else {
            return;
        };
        let (name, data) = match result {
            Some(Ok(file)) => file,
            Some(Err(message)) => return self.info(message),
            None => return,
        };
        let icon = Icon::from_name(self.cfg.attach_icon.as_bytes());
        let Some(view) = self
            .tabs
            .iter_mut()
            .filter_map(|t| t.doc.as_mut())
            .find(|d| d.id == doc)
        else {
            return;
        };
        let Some(&size) = view.pages.get(at.page) else {
            return;
        };
        let x0 = at.x.clamp(0.0, (size.width - ICON_SIZE).max(0.0));
        let y0 = at.y.clamp(0.0, (size.height - ICON_SIZE).max(0.0));
        view.edit.paste(Annot::Attachment(Attachment {
            page: at.page,
            rect: TextRect {
                x0,
                y0,
                x1: x0 + ICON_SIZE,
                y1: y0 + ICON_SIZE,
            },
            icon,
            color: COLOR,
            comment: String::new(),
            file: AttachedFile::New {
                name,
                data: Arc::new(data),
            },
        }));
        // A file not prepared for editing yet is prepared in the next frame.
        ctx.request_repaint();
    }

    /// The bar under the ribbon while the tool is chosen: the icon of the next file.
    pub(in crate::app) fn attach_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(t!("attach.icon"));
            let chosen = Icon::from_name(self.cfg.attach_icon.as_bytes());
            for icon in Icon::ALL {
                let label = match icon {
                    Icon::PushPin => t!("attach.icon.pushpin"),
                    Icon::Paperclip => t!("attach.icon.paperclip"),
                    Icon::Graph => t!("attach.icon.graph"),
                    Icon::Tag => t!("attach.icon.tag"),
                };
                if ui.selectable_label(icon == chosen, label).clicked() {
                    self.cfg.attach_icon = icon.name().to_owned();
                    self.cfg_dirty = true;
                }
            }
            ui.separator();
            ui.weak(t!("attach.hint"));
        });
    }

    /// The attached file of a comment of the active document.
    fn attached_file(&self, key: AnnotKey) -> Option<(DocId, AttachedFile)> {
        let doc = self.doc()?;
        let listed = clipboard::listed(doc);
        match doc.edit.access_listed(listed, key)?.0 {
            Annot::Attachment(a) => Some((doc.id, a.file.clone())),
            _ => None,
        }
    }

    /// Hands the bytes of `file` to a thread that writes them to `target`.
    fn write_attachment(
        &mut self,
        ctx: &egui::Context,
        doc: DocId,
        file: AttachedFile,
        target: Target,
    ) {
        let (tx, rx) = channel();
        let repaint = ctx.clone();
        let done = move |message| {
            let _ = tx.send(message);
            repaint.request_repaint();
        };
        match file {
            AttachedFile::New { data, .. } => {
                let _ = std::thread::Builder::new()
                    .name("attach-write".into())
                    .spawn(move || done(deliver(&data, target)));
            }
            AttachedFile::Kept { stream, .. } => {
                self.pdf.attached_file(doc, stream, move |read| {
                    done(match read {
                        Ok(data) => deliver(&data, target),
                        Err(_) => t!("attach.error.read"),
                    });
                });
            }
        }
        self.attaching.writing.push(rx);
    }

    pub(in crate::app) fn save_attachment(&mut self, ctx: &egui::Context, key: AnnotKey) {
        let Some((doc, file)) = self.attached_file(key) else {
            return;
        };
        let Some(path) = crate::modal::save_file(
            rfd::FileDialog::new()
                .set_title(t!("attach.save_title"))
                .set_file_name(safe_name(file.name())),
        ) else {
            return;
        };
        self.write_attachment(ctx, doc, file, Target::Save(path));
    }

    pub(in crate::app) fn open_attachment(&mut self, ctx: &egui::Context, key: AnnotKey) {
        let Some((doc, file)) = self.attached_file(key) else {
            return;
        };
        let name = safe_name(file.name());
        if is_executable(&name) {
            self.info(t!("attach.refused", name = name));
            return;
        }
        // Standard buttons only: Windows' message box ignores custom labels.
        let answer = crate::modal::message(
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Warning)
                .set_title(t!("attach.ask_title"))
                .set_description(t!("attach.ask", name = name))
                .set_buttons(rfd::MessageButtons::YesNo),
        );
        if answer == rfd::MessageDialogResult::Yes {
            self.write_attachment(ctx, doc, file, Target::Open(name));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What was attached comes out of the temporary file unchanged.
    #[test]
    fn a_saved_file_is_byte_identical() {
        let data: Vec<u8> = (0..70_000).map(|i| (i % 256) as u8).collect();
        let folder = temp_folder().unwrap();
        let path = folder.join("data.bin");
        deliver(&data, Target::Save(path.clone()));
        assert_eq!(std::fs::read(&path).unwrap(), data);
        let back = read_file(&path).unwrap();
        assert_eq!(back, ("data.bin".to_owned(), data));
        let _ = std::fs::remove_dir_all(folder);
    }
}
