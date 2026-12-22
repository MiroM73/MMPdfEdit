//! Following links (#93): the links of the pages in view, a click on one, the Back / Forward
//! history of the view. What is safe to open is decided by the pure rules of `pdf::links`.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::app::document::DocView;
use crate::app::*;
use crate::config::WebLinks;
use crate::pdf::links::{self, LinkTarget, PageLink, UriKind};
use crate::tools::PagePos;
use crate::view::{self, ZoomMode};

/// How far from the current page the links of a page are kept.
const KEEP_LINK_PAGES: usize = 24;

/// The links of the pages that were asked for, and the pages asked for but not answered yet.
#[derive(Default)]
pub(in crate::app) struct LinkCache {
    pages: HashMap<usize, Vec<PageLink>>,
    pending: HashSet<usize>,
}

impl LinkCache {
    /// The link under a point of a page, when the links of the page are known.
    pub fn at(&self, at: PagePos) -> Option<&PageLink> {
        links::link_at(self.pages.get(&at.page)?, at.x, at.y)
    }

    /// The links of a page, when they are known.
    pub fn on_page(&self, page: usize) -> &[PageLink] {
        self.pages.get(&page).map_or(&[], Vec::as_slice)
    }

    /// Forgets everything (the pages were renumbered, or a page changed).
    pub fn clear(&mut self) {
        self.pages.clear();
        self.pending.clear();
    }

    /// Forgets what was asked for and not answered: the worker drops it after a page operation.
    pub fn release_requests(&mut self) {
        self.pending.clear();
    }

    /// Forgets the links of one page (it changed).
    pub fn forget(&mut self, page: usize) {
        self.pages.remove(&page);
    }
}

/// Asks the worker for the links of a page unless they are known or already asked for.
pub(in crate::app) fn want_links(doc: &mut DocView, pdf: &PdfService, page: usize) {
    if !doc.links.pages.contains_key(&page) && doc.links.pending.insert(page) {
        pdf.page_links(doc.id, page);
    }
}

/// The text shown when the pointer is over a link: where it leads.
pub(in crate::app) fn describe(target: &LinkTarget) -> String {
    match target {
        LinkTarget::Page { page, .. } => t!("link.to_page", page = page + 1),
        LinkTarget::Uri(uri) => uri.clone(),
        LinkTarget::File { path } => t!("link.to_file", path = path),
        LinkTarget::Unsupported => t!("link.unsupported"),
    }
}

impl App {
    pub(in crate::app) fn links_received(
        &mut self,
        doc_id: DocId,
        page: usize,
        result: Result<Vec<PageLink>, PdfError>,
    ) {
        let Some(doc) = self
            .tabs
            .iter_mut()
            .filter_map(|t| t.doc.as_mut())
            .find(|d| d.id == doc_id)
        else {
            return;
        };
        // An answer for a page that was renumbered meanwhile is not wanted any more.
        if !doc.links.pending.remove(&page) {
            return;
        }
        // A page whose links cannot be read has none.
        doc.links.pages.insert(page, result.unwrap_or_default());
        if doc.links.pages.len() > KEEP_LINK_PAGES * 2 {
            // Near either view of a split document (#114), or they would drop each other's.
            let currents: Vec<usize> = doc.views().map(|v| v.current).collect();
            doc.links.pages.retain(|p, _| {
                currents.iter().any(|c| p.abs_diff(*c) <= KEEP_LINK_PAGES) || *p == page
            });
        }
    }

    /// A click on a link at `at` of the active document.
    pub(in crate::app) fn follow_link(&mut self, at: PagePos) {
        let Some(tab) = self.tabs.get(self.active) else {
            return;
        };
        let Some(target) = tab
            .doc
            .as_ref()
            .and_then(|d| d.links.at(at))
            .map(|l| l.target.clone())
        else {
            return;
        };
        let doc_path = tab.path.clone();
        match target {
            LinkTarget::Page { page, at, zoom } => self.jump_in_document(page, at, zoom),
            LinkTarget::Uri(uri) => self.open_web_link(&uri),
            LinkTarget::File { path } => self.open_file_link(&doc_path, &path),
            LinkTarget::Unsupported => self.info(t!("link.unsupported")),
        }
    }

    /// Jumps to a page of the active document (a link, a bookmark): the place left is remembered
    /// for Back. `at` is the point of the page to put at the top left of the view.
    pub(in crate::app) fn jump_in_document(
        &mut self,
        page: usize,
        at: Option<(Option<f32>, Option<f32>)>,
        zoom: Option<f32>,
    ) {
        if let Some(zoom) = zoom
            && let Some(tab) = self.tabs.get_mut(self.active)
        {
            tab.set_zoom(ZoomMode::Percent(
                (zoom * 100.0).clamp(view::ZOOM_MIN, view::ZOOM_MAX),
            ));
        }
        let presenting = self.presenting();
        let Some(doc) = self.doc_mut() else { return };
        if !presenting {
            doc.record_jump();
        }
        let (x, y) = at.unwrap_or((None, None));
        doc.view.goto_place = Some(GotoPlace {
            page,
            x,
            y,
            upright: true,
            centred: false,
            restored: false,
        });
    }

    /// The bookmark / thumbnail panes jump to a page: Back returns from there too.
    pub(in crate::app) fn remember_place(&mut self) {
        let presenting = self.presenting();
        if !presenting && let Some(doc) = self.doc_mut() {
            doc.record_jump();
        }
    }

    /// Previous View (#93, #175). The place the view rested at last is remembered first when the
    /// reader has moved a page or more on without resting, so Back leads to it and not past it.
    pub(in crate::app) fn nav_back(&mut self) {
        let turn = self.view_turn();
        let Some(doc) = self.doc_mut() else { return };
        let pages = &doc.pages;
        let height = |p: usize| pages.get(p).map_or(800.0, |s| s.height);
        let far =
            |a: &_, b: &_| crate::reading::distance_pages(a, b, height) >= crate::reading::FAR;
        if let Some(settled) = doc.view.settled.unrecorded(&doc.view.top, far) {
            doc.view.history.remember(settled);
        }
        if let Some(to) = doc.view.history.back(doc.view.top) {
            doc.view.arriving = true;
            doc.view.goto_place = Some(rotateview::goto_for(to, turn));
        }
    }

    pub(in crate::app) fn nav_forward(&mut self) {
        let turn = self.view_turn();
        let Some(doc) = self.doc_mut() else { return };
        if let Some(to) = doc.view.history.forward(doc.view.top) {
            doc.view.arriving = true;
            doc.view.goto_place = Some(rotateview::goto_for(to, turn));
        }
    }

    /// A link to a web address: only `http(s)` and `mailto` are ever handed to the system, after
    /// asking unless the settings say otherwise.
    pub(in crate::app) fn open_web_link(&mut self, uri: &str) {
        let Some(address) = links::uri_to_open(uri) else {
            self.info(t!("link.refused", uri = uri));
            return;
        };
        let open = match self.cfg.web_links {
            WebLinks::Never => {
                self.info(t!("link.web_off", uri = address));
                false
            }
            WebLinks::Open => true,
            WebLinks::Ask => {
                let kind = links::uri_kind(&address);
                let text = if kind == UriKind::Mail {
                    t!("link.ask_mail", uri = address)
                } else {
                    t!("link.ask_web", uri = address)
                };
                // Standard buttons only: Windows' message box ignores custom labels.
                crate::modal::message(
                    rfd::MessageDialog::new()
                        .set_level(rfd::MessageLevel::Info)
                        .set_title(t!("link.ask_title"))
                        .set_description(text)
                        .set_buttons(rfd::MessageButtons::YesNo),
                ) == rfd::MessageDialogResult::Yes
            }
        };
        if open && let Err(e) = open::that_detached(&address) {
            self.info(t!("link.failed", uri = address, error = e));
        }
    }

    /// A link to another file: a PDF opens as a tab of this program; any other file is never
    /// started, it can only be shown in its folder.
    fn open_file_link(&mut self, document: &Path, link: &str) {
        // The file system is not asked here: a share that does not answer would stop the window
        // (#57 / #58), and even a look sends the user's credentials to that server.
        let Some((path, inside)) = links::link_file(document, link) else {
            self.info(t!("link.unsupported"));
            return;
        };
        if links::is_pdf(&path) {
            // A missing or unreachable file is reported by the opening itself (#58).
            let go = inside
                || crate::modal::message(
                    rfd::MessageDialog::new()
                        .set_level(rfd::MessageLevel::Warning)
                        .set_title(t!("link.file_title"))
                        .set_description(t!("link.pdf_outside", path = path.display()))
                        .set_buttons(rfd::MessageButtons::YesNo),
                ) == rfd::MessageDialogResult::Yes;
            if go {
                self.open_file(path, true);
            }
            return;
        }
        let show = crate::modal::message(
            rfd::MessageDialog::new()
                .set_level(rfd::MessageLevel::Warning)
                .set_title(t!("link.file_title"))
                .set_description(t!("link.file_text", path = path.display()))
                .set_buttons(rfd::MessageButtons::YesNo),
        ) == rfd::MessageDialogResult::Yes;
        if show && let Err(e) = super::tabmenu::reveal(&path) {
            self.info(t!("link.failed", uri = path.display(), error = e));
        }
    }
}

/// Show this place of a page in the next frame: the point `x` / `y` (view coordinates of the
/// page; `None` = keep the scroll position across / the top of the page) at the top left.
/// `upright`: the place comes from the file (a link, a bookmark) and means the top left of the
/// upright page; in a turned view (#113) what follows it on the page is shown
/// (`PageTransform::scroll_to`). Otherwise the point is put at the top left of the view as it is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app) struct GotoPlace {
    pub page: usize,
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub upright: bool,
    /// The point goes to the middle of the view, not to its top left (Back at another turn, #163).
    pub centred: bool,
    /// The place comes from Back / Forward: the current page is the one that fills the view, not
    /// the page of the place (#167).
    pub restored: bool,
}
