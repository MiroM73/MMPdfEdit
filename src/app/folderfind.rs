//! Find in the PDF files of a folder: the folder is walked on a thread (`folderscan`), then the
//! files are searched **one at a time**: the worker opens a file, the per-page jobs of `search.rs`
//! run over it, and it is closed again at once (memory: never more than one file of the search is
//! open). A file that cannot be opened (damaged, password) is listed as skipped and the search
//! goes on. The hits are listed in the results window (`dialogs/find_results.rs`); a click opens
//! the file in a tab at the hit.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use crate::app::document::lexical_key;
use crate::app::search::FindState;
use crate::app::window_state::WinId;
use crate::app::*;
use crate::folderscan::{self, Scan};
use crate::pdf::service::{PdfService, SLOW};
use crate::pdf::text::{Hit, Matcher, PageFound, Snippet};
use crate::pdf::{DocId, DocInfo};

/// The hits of one file.
pub(in crate::app) struct FileResult {
    pub path: PathBuf,
    pub hits: BTreeMap<usize, Vec<Hit>>,
    pub snippets: BTreeMap<usize, Vec<Snippet>>,
    /// Why the file was not searched (not a PDF, password, ...).
    pub skipped: Option<String>,
}

impl FileResult {
    pub fn total(&self) -> usize {
        self.hits.values().map(Vec::len).sum()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app) enum Phase {
    #[default]
    Idle,
    /// The folder is being walked.
    Walking,
    Searching,
    /// Finished or stopped; the results stay.
    Done,
}

/// The file being searched.
struct Current {
    doc: DocId,
    path: PathBuf,
    find: FindState,
    pages: usize,
    /// Characters seen on its pages (0 at the end = a scan without a text layer).
    chars: usize,
}

/// A hit to show once its file is open (a click in the results).
struct PendingHit {
    key: String,
    page: usize,
    start: usize,
}

#[derive(Default)]
pub(in crate::app) struct FolderFind {
    /// The window whose find bar the search is of (#130).
    pub by: WinId,
    pub phase: Phase,
    pub root: PathBuf,
    /// What is searched for.
    matcher: Option<Arc<Matcher>>,
    walk: Option<Receiver<Scan>>,
    cancel: Arc<AtomicBool>,
    todo: VecDeque<PathBuf>,
    /// PDF files found, and the ones searched so far.
    pub total: usize,
    pub searched: usize,
    pub truncated: bool,
    pub unreadable: usize,
    /// Files with hits and the skipped ones, in search order.
    pub results: Vec<FileResult>,
    /// Searched files without any text (scans).
    pub no_text: usize,
    /// The hit limit was reached: the remaining files were not searched.
    limited: bool,
    /// Pages that were searched only in part.
    cut_pages: usize,
    current: Option<Current>,
    pending: Option<PendingHit>,
}

impl FolderFind {
    /// The folder is being walked or searched.
    pub(in crate::app) fn running(&self) -> bool {
        matches!(self.phase, Phase::Walking | Phase::Searching)
    }

    /// The tab with the key `from` was merged into the one with `to` (another name of one file):
    /// a hit waiting for `from` is shown in `to`.
    pub(in crate::app) fn tab_merged(&mut self, from: &str, to: &str) {
        if let Some(p) = self.pending.as_mut().filter(|p| p.key == from) {
            p.key = to.to_owned();
        }
    }

    pub fn active(&self) -> bool {
        matches!(self.phase, Phase::Walking | Phase::Searching)
    }

    pub fn hits(&self) -> usize {
        self.results.iter().map(FileResult::total).sum()
    }

    pub fn skipped(&self) -> usize {
        self.results.iter().filter(|r| r.skipped.is_some()).count()
    }

    /// The path of a result relative to the searched folder.
    pub fn relative<'a>(&self, path: &'a Path) -> &'a Path {
        path.strip_prefix(&self.root).unwrap_or(path)
    }
}

/// Why a file was not searched, in the language of the interface.
fn skip_reason(e: &PdfError) -> String {
    match e {
        PdfError::NotPdf => t!("results.reason_not_pdf"),
        PdfError::Password => t!("results.reason_password"),
        PdfError::Unreachable => t!("results.reason_unreachable"),
        PdfError::Stopped => t!("results.reason_no_answer"),
        other => t!("results.reason_other", error = other),
    }
}

/// When to look at a busy engine again: when its call becomes slow, then every second (the
/// seconds shown).
fn look_again(busy: Duration) -> Duration {
    match SLOW.checked_sub(busy) {
        Some(left) if !left.is_zero() => left,
        _ => Duration::from_secs(1),
    }
}

/// The file by file part of the search. It takes the service and not the `App`, so that the
/// tests can run it.
impl FolderFind {
    fn next_file(&mut self, pdf: &mut PdfService) {
        let Some(path) = self.todo.pop_front() else {
            self.current = None;
            self.phase = Phase::Done;
            return;
        };
        // Opened without a password: a protected file is skipped, never asked about.
        let doc = pdf.open(path.clone(), None);
        self.current = Some(Current {
            doc,
            path,
            find: FindState::default(),
            pages: 0,
            chars: 0,
        });
    }

    /// The answer to opening a file of the search; true when it was one.
    fn opened(
        &mut self,
        doc: DocId,
        result: &Result<DocInfo, PdfError>,
        next_search: &mut u64,
        pdf: &mut PdfService,
    ) -> bool {
        if self.current.as_ref().map(|c| c.doc) != Some(doc) {
            return false;
        }
        match result {
            Ok(info) if !info.pages.is_empty() => {
                *next_search += 1;
                let kept = self.hits();
                if let Some(cur) = self.current.as_mut()
                    && let Some(matcher) = self.matcher.clone()
                {
                    cur.pages = info.pages.len();
                    cur.find = FindState::new(*next_search, matcher, 0, kept);
                    cur.find.fill_window(doc, cur.pages, pdf);
                }
            }
            Ok(_) => self.finish_file(None, pdf),
            Err(e) => self.finish_file(Some(skip_reason(e)), pdf),
        }
        true
    }

    /// The answer of a page job of the search; true when it belonged to the search.
    fn found(
        &mut self,
        doc: DocId,
        page: usize,
        search: u64,
        chars: usize,
        result: &Result<PageFound, PdfError>,
        pdf: &mut PdfService,
    ) -> bool {
        let Some(cur) = self.current.as_mut() else {
            return false;
        };
        if cur.doc != doc {
            return false;
        }
        if cur.find.search != search {
            return true; // an answer of a search that was stopped
        }
        // The engine was ended under the job: the rest of the file cannot be trusted to answer.
        if let Err(e @ PdfError::Stopped) = result {
            let reason = skip_reason(e);
            self.finish_file(Some(reason), pdf);
            return true;
        }
        cur.chars += chars;
        let found = result.as_ref().ok().cloned().unwrap_or_default();
        cur.find.answer(doc, cur.pages, page, found, pdf);
        if !cur.find.running {
            self.finish_file(None, pdf);
        }
        true
    }

    /// The current file is done (or skipped with a reason): close it, keep its hits, go on.
    /// A skipped file is listed with its reason only, so its hits are dropped (they would be
    /// counted and never shown).
    fn finish_file(&mut self, skipped: Option<String>, pdf: &mut PdfService) {
        let Some(mut cur) = self.current.take() else {
            return;
        };
        cur.find.cancel();
        // Also for a file that is still being opened or did not open. A call the engine hangs
        // on is ended by this (`Watch::close`).
        pdf.close(cur.doc);
        self.searched += 1;
        if skipped.is_some() {
            cur.find.hits.clear();
            cur.find.snippets.clear();
        } else {
            self.cut_pages += cur.find.cut_pages;
            if cur.find.limited {
                self.limited = true;
                self.todo.clear();
            }
        }
        if skipped.is_some() || cur.find.total() > 0 {
            self.results.push(FileResult {
                path: cur.path,
                hits: cur.find.hits,
                snippets: cur.find.snippets,
                skipped,
            });
        } else if cur.chars == 0 {
            self.no_text += 1;
        }
        self.next_file(pdf);
    }

    /// *Skip this file*: gives up the file of `doc` without waiting for an answer of the engine
    /// (its late answers belong to nobody). False when the search has gone on meanwhile.
    fn skip(&mut self, doc: DocId, pdf: &mut PdfService) -> bool {
        if self.current.as_ref().map(|c| c.doc) != Some(doc) {
            return false;
        }
        self.finish_file(Some(skip_reason(&PdfError::Stopped)), pdf);
        true
    }
}

impl App {
    /// Starts the search of the folder of the settings for the text of the find box. Needs the
    /// context so the walking thread can wake the UI.
    pub(in crate::app) fn start_folder_find(&mut self, ctx: &egui::Context) {
        self.stop_find();
        // Of another window: there is one search in a folder.
        self.reset_folder_find();
        if self.find_query().is_empty() {
            return;
        }
        let Ok(matcher) = self.find_matcher() else {
            return;
        };
        let root = PathBuf::from(self.cfg.find_folder.trim());
        if !root.is_dir() {
            self.info(t!("find.folder_missing"));
            return;
        }
        let (tx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let (flag, recursive, ctx) = (cancel.clone(), self.cfg.find_subfolders, ctx.clone());
        let walked = root.clone();
        std::thread::spawn(move || {
            let scan = folderscan::scan(&walked, recursive, folderscan::MAX_FILES, &flag);
            let _ = tx.send(scan);
            ctx.request_repaint();
        });
        self.folder_find = FolderFind {
            by: self.win.id,
            phase: Phase::Walking,
            root,
            matcher: Some(matcher),
            walk: Some(rx),
            cancel,
            ..FolderFind::default()
        };
        self.find_results.open_from(self.win.id, false);
    }

    /// Ends the folder search and forgets its results.
    pub(in crate::app) fn reset_folder_find(&mut self) {
        self.stop_folder_find();
        self.folder_find = FolderFind::default();
    }

    /// Ends the search; the results found so far stay.
    pub(in crate::app) fn stop_folder_find(&mut self) {
        let f = &mut self.folder_find;
        f.cancel.store(true, Ordering::Relaxed);
        f.walk = None;
        f.todo.clear();
        if let Some(mut cur) = f.current.take() {
            cur.find.cancel();
            self.pdf.close(cur.doc);
        }
        if f.active() {
            f.phase = Phase::Done;
        }
    }

    /// Each frame: takes the result of the walk and starts the search of the files.
    pub(in crate::app) fn poll_folder_find(&mut self) {
        let Some(rx) = &self.folder_find.walk else {
            return;
        };
        let Ok(scan) = rx.try_recv() else {
            return;
        };
        let f = &mut self.folder_find;
        f.walk = None;
        f.total = scan.files.len();
        f.truncated = scan.truncated;
        f.unreadable = scan.unreadable;
        f.todo = scan.files.into();
        f.phase = Phase::Searching;
        f.next_file(&mut self.pdf);
    }

    /// The answer to opening a file of the search; true when it was one.
    pub(in crate::app) fn folder_opened(
        &mut self,
        doc: DocId,
        result: &Result<DocInfo, PdfError>,
    ) -> bool {
        self.folder_find
            .opened(doc, result, &mut self.next_search, &mut self.pdf)
    }

    /// The answer of a page job of the search; true when it belonged to the search.
    pub(in crate::app) fn folder_found(
        &mut self,
        doc: DocId,
        page: usize,
        search: u64,
        chars: usize,
        result: &Result<PageFound, PdfError>,
    ) -> bool {
        self.folder_find
            .found(doc, page, search, chars, result, &mut self.pdf)
    }

    pub(in crate::app) fn skip_folder_file(&mut self, doc: DocId) {
        self.folder_find.skip(doc, &mut self.pdf);
    }

    /// The line about a file the engine has not answered on for long (#206), with the button that
    /// gives the file up; returns its document when the button was clicked. Also asks for the
    /// frames that show the line and count its seconds.
    pub(in crate::app) fn folder_slow_line(&self, ui: &mut egui::Ui) -> Option<DocId> {
        let find = &self.folder_find;
        let cur = find.current.as_ref().filter(|_| find.by == self.win.id)?;
        let busy = self.pdf.waiting(cur.doc)?;
        ui.ctx().request_repaint_after(look_again(busy));
        if busy < SLOW {
            return None;
        }
        let mut skip = None;
        egui::Frame::new()
            .fill(ui.visuals().faint_bg_color)
            .inner_margin(6.0)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let name = self.folder_find.relative(&cur.path).display().to_string();
                    let text = t!(
                        "results.not_answering",
                        path = name,
                        seconds = busy.as_secs()
                    );
                    ui.colored_label(ui.visuals().warn_fg_color, text)
                        .on_hover_text(cur.path.display().to_string());
                    if ui.button(t!("results.skip_file")).clicked() {
                        skip = Some(cur.doc);
                    }
                });
            });
        skip
    }

    /// One line for the find bar and the results window.
    pub(in crate::app) fn folder_summary(&self) -> String {
        let f = &self.folder_find;
        if f.phase == Phase::Walking {
            return t!("find.folder_scanning");
        }
        let mut text = t!(
            "find.folder_count",
            hits = f.hits(),
            files = f.results.len() - f.skipped()
        );
        // Right after the count: the end of this long line may not fit into the find bar.
        text += &limit_notes(f.limited, f.cut_pages);
        if f.phase == Phase::Searching {
            text += &format!(
                " ({})",
                t!("find.folder_progress", n = f.searched + 1, m = f.total)
            );
        } else if f.phase == Phase::Done {
            text += &format!(
                " ({})",
                t!(
                    "find.folder_done",
                    searched = f.searched,
                    total = f.total,
                    no_text = f.no_text,
                    skipped = f.skipped()
                )
            );
            if f.truncated {
                text += &format!(
                    " {}",
                    t!("find.folder_truncated", max = folderscan::MAX_FILES)
                );
            }
        }
        text
    }

    /// A click on a hit of the results: opens the file (or shows its tab) and goes to the hit.
    pub(in crate::app) fn open_folder_hit(&mut self, file: usize, page: usize, index: usize) {
        let Some(r) = self.folder_find.results.get(file) else {
            return;
        };
        let Some(hit) = r.hits.get(&page).and_then(|v| v.get(index)) else {
            return;
        };
        let (path, start) = (r.path.clone(), hit.start);
        self.folder_find.pending = Some(PendingHit {
            key: lexical_key(&path),
            page,
            start,
        });
        self.open_file_at(path, true, Some(page));
        self.apply_pending_hit();
    }

    /// Once the file of a clicked hit is open, searches it for the query and shows that hit.
    pub(in crate::app) fn apply_pending_hit(&mut self) {
        let Some(p) = &self.folder_find.pending else {
            return;
        };
        let Some(index) = self
            .tabs
            .iter()
            .position(|t| t.doc.is_some() && t.matches(&p.key))
        else {
            return;
        };
        let (page, start) = (p.page, p.start);
        self.folder_find.pending = None;
        let Some(matcher) = self.folder_find.matcher.clone() else {
            return;
        };
        // From the page of the hit, so that the hit limit cannot end the search before it.
        if self.begin_find(self.folder_find.by, index, matcher, Some(page), 0)
            && let Some(doc) = self.tabs[index].doc.as_mut()
        {
            doc.find.want = Some((page, start));
        }
    }
}

#[cfg(test)]
#[path = "folderfind_tests.rs"]
mod tests;
