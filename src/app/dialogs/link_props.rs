//! The window of a link (#96): where a new link drawn with the Link tool leads, or a link double
//! clicked with it: a page of the document (a chosen page, or the place in view), a web or mail
//! address, or another PDF file (kept relative to the document's folder).

use std::path::Path;

use crate::app::native_window::{ToolSpec, ToolWindow};
use crate::app::*;
use crate::pdf::annot::{LinkAnnot, LinkDest};
use crate::pdf::edit::AnnotKey;
use crate::pdf::links::{UriKind, uri_kind};
use crate::pdf::text::TextRect;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Page,
    Web,
    File,
    /// An action the program does not change: only the place of the link can be changed.
    Kept,
}

pub(in crate::app) struct LinkDialog {
    doc: DocId,
    key: Option<AnnotKey>,
    page: usize,
    rect: TextRect,
    kind: Kind,
    /// 1-based, as shown.
    target_page: usize,
    /// The place in view instead of the top of `target_page`.
    here: bool,
    uri: String,
    file: String,
    /// The target of the link as it was (kept when its kind was not changed).
    was: Option<LinkDest>,
    error: Option<String>,
}

/// A file as a link names it: relative to the folder of the document when it is in it (or
/// below), else absolute; always with `/`.
fn link_path(document: &Path, file: &Path) -> String {
    let dir = document.parent().unwrap_or(Path::new(""));
    let path = file.strip_prefix(dir).unwrap_or(file);
    path.to_string_lossy().replace('\\', "/")
}

impl App {
    /// Opens the window for a link drawn at `rect` on `page`, or for the link `key`.
    pub(in crate::app) fn open_link_window(
        &mut self,
        key: Option<AnnotKey>,
        page: usize,
        rect: TextRect,
    ) {
        let Some(doc) = self.doc() else { return };
        let existing = key.and_then(|k| {
            doc.edit
                .links_on(page)
                .into_iter()
                .find(|l| l.0 == k)
                .map(|l| l.1)
        });
        let mut dialog = LinkDialog {
            doc: doc.id,
            key,
            page,
            rect,
            kind: Kind::Page,
            target_page: doc.view.current + 1,
            here: false,
            uri: String::new(),
            file: String::new(),
            was: existing.as_ref().map(|l| l.target.clone()),
            error: None,
        };
        if let Some(link) = existing {
            match link.target {
                LinkDest::Page { slot, .. } | LinkDest::At { slot, .. } => {
                    dialog.target_page = doc.edit.view_of_slot(slot).map_or(1, |p| p + 1);
                }
                LinkDest::Uri(uri) => {
                    dialog.kind = Kind::Web;
                    dialog.uri = uri;
                }
                LinkDest::File(file) => {
                    dialog.kind = Kind::File;
                    dialog.file = file;
                }
                LinkDest::Kept => dialog.kind = Kind::Kept,
            }
        }
        let id = doc.id;
        self.prepare_session(id);
        self.link_dialog = Some(dialog);
        self.link_win.open_from(self.win.id, false);
    }

    pub(in crate::app) fn link_window(&mut self, ctx: &egui::Context) {
        let Some(mut state) = self.link_dialog.take() else {
            return;
        };
        let native = self.cfg.separate_windows && !ctx.embed_viewports();
        let spec = ToolSpec {
            title: t!("link.props_title"),
            default_size: [460.0, 240.0],
            min_size: [360.0, 200.0],
            on_top: true,
        };
        let mut window = std::mem::replace(&mut self.link_win, ToolWindow::new("link_props"));
        let mut geometry = std::mem::take(&mut self.cfg.link_window);
        let before = geometry.clone();
        let pages = self
            .tabs
            .iter()
            .filter_map(|t| t.doc.as_ref())
            .find(|d| d.id == state.doc)
            .map_or(1, |d| d.pages.len());
        let (mut ok, mut cancel, mut browse) = (false, false, false);
        window.show(ctx, native, &spec, &mut geometry, |ui| {
            if state.kind == Kind::Kept {
                ui.label(t!("link.props_kept"));
            } else {
                ui.horizontal(|ui| {
                    ui.radio_value(&mut state.kind, Kind::Page, t!("link.props_page"));
                    ui.radio_value(&mut state.kind, Kind::Web, t!("link.props_web"));
                    ui.radio_value(&mut state.kind, Kind::File, t!("link.props_file"));
                });
                ui.separator();
                match state.kind {
                    Kind::Page => {
                        ui.horizontal(|ui| {
                            ui.add_enabled_ui(!state.here, |ui| {
                                ui.label(t!("link.props_page_number"));
                                ui.add(
                                    egui::DragValue::new(&mut state.target_page)
                                        .range(1..=pages.max(1)),
                                );
                            });
                        });
                        ui.checkbox(&mut state.here, t!("link.props_here"));
                    }
                    Kind::Web => {
                        ui.add(
                            egui::TextEdit::singleline(&mut state.uri)
                                .hint_text("https://")
                                .desired_width(f32::INFINITY),
                        );
                    }
                    Kind::File => {
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut state.file)
                                    .desired_width(uizoom::px(ui.ctx(), 300.0)),
                            );
                            browse = ui.button(t!("link.props_browse")).clicked();
                        });
                        ui.weak(t!("link.props_file_hint"));
                    }
                    Kind::Kept => {}
                }
            }
            if let Some(error) = &state.error {
                ui.colored_label(egui::Color32::from_rgb(230, 150, 40), error);
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ok = ui.button(t!("link.props_ok")).clicked();
                cancel = ui.button(t!("bookmarks.cancel")).clicked();
            });
        });
        let doc_path = self
            .tabs
            .iter()
            .find(|t| t.doc.as_ref().is_some_and(|d| d.id == state.doc))
            .map(|t| t.path.clone());
        if browse
            && let Some(path) = crate::modal::pick_file(
                rfd::FileDialog::new()
                    .add_filter(t!("filter.pdf"), &["pdf"])
                    .set_directory(
                        doc_path
                            .as_deref()
                            .and_then(Path::parent)
                            .unwrap_or(Path::new("")),
                    ),
            )
            && let Some(doc_path) = &doc_path
        {
            state.file = link_path(doc_path, &path);
        }
        if ok {
            match self.finish_link(&state) {
                Ok(()) => cancel = true,
                Err(e) => state.error = Some(e),
            }
        }
        if cancel || doc_path.is_none() {
            window.close();
        }
        if geometry != before {
            self.cfg_dirty = true;
        }
        self.cfg.link_window = geometry;
        self.link_dialog = window.is_open().then_some(state);
        self.link_win = window;
    }

    /// Makes or changes the link of the window; an error is said in the window.
    fn finish_link(&mut self, state: &LinkDialog) -> Result<(), String> {
        let Some(doc) = self
            .tabs
            .iter_mut()
            .filter_map(|t| t.doc.as_mut())
            .find(|d| d.id == state.doc)
        else {
            return Ok(());
        };
        let slot_of = |page: usize| {
            let order = &doc.edit.pages.order;
            if order.is_empty() {
                page
            } else {
                order.get(page).copied().unwrap_or(page)
            }
        };
        let target = match state.kind {
            Kind::Page if state.here => LinkDest::At {
                slot: slot_of(doc.view.top.page),
                y: doc.view.top.y.max(0.0),
            },
            Kind::Page => LinkDest::At {
                slot: slot_of(state.target_page.saturating_sub(1)),
                y: 0.0,
            },
            Kind::Web => {
                let uri = state.uri.trim();
                if uri_kind(uri) == UriKind::Refused {
                    return Err(t!("link.props_bad_web"));
                }
                let uri = if uri.to_ascii_lowercase().starts_with("www.") {
                    format!("http://{uri}")
                } else {
                    uri.to_string()
                };
                LinkDest::Uri(uri)
            }
            Kind::File => {
                let file = state.file.trim();
                if !file.to_ascii_lowercase().ends_with(".pdf") {
                    return Err(t!("link.props_bad_file"));
                }
                LinkDest::File(file.to_string())
            }
            Kind::Kept => state.was.clone().unwrap_or(LinkDest::Kept),
        };
        let link = LinkAnnot {
            page: state.page,
            rect: state.rect,
            target,
        };
        match state.key {
            Some(key) => doc.edit.change_link(key, link),
            None => doc.edit.add_links(vec![link]),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_named_relative_to_the_document() {
        let doc = Path::new("books").join("a.pdf");
        assert_eq!(
            link_path(&doc, &Path::new("books").join("sub").join("b.pdf")),
            "sub/b.pdf"
        );
        let other = Path::new("elsewhere").join("c.pdf");
        assert_eq!(link_path(&doc, &other), "elsewhere/c.pdf");
    }
}
