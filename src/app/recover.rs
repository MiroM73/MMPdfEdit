//! Recovery copies of unsaved changes in the program (#62): the delayed writing of the record of
//! every changed document, deleting it again, and opening the recovered documents at start. The
//! format and the files are in `recovery.rs`, the design in `docs/architecture.md`.

use std::collections::HashMap;
use std::io;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use crate::app::document::{file_name, lexical_key};
use crate::app::*;
use crate::editing::Phase;
use crate::pdf::edit::{EditError, Snapshot, Stamp};
use crate::recovery::{self, Found, Header, Problem};
use crate::view::ZoomMode;

/// How long a document must be quiet before its record is written.
const WRITE_DELAY: Duration = Duration::from_secs(4);
/// A change that keeps being followed by others is written after this long anyway.
const MAX_STALE: Duration = Duration::from_secs(30);

/// What a tab of a recovered document needs to know: the file it was recovered from is a copy
/// made for the program (`temp`), its own path is the original.
pub(in crate::app) struct Restored {
    /// The stamp of the original file: what a save checks.
    pub stamp: Stamp,
    /// The bytes at the start of the original file that are the start of the base.
    pub prefix_len: usize,
    pub temp: PathBuf,
}

enum Stage {
    Idle,
    /// A snapshot was asked for; the revision it was asked at.
    Asked(u64),
    Writing(Receiver<io::Result<()>>, u64, String),
}

/// What is known of the record of one document.
struct Tracked {
    /// The revision the last request for a record came from.
    seen: u64,
    changed: Instant,
    /// Since when a change is not in the record.
    dirty_since: Option<Instant>,
    /// The revision of the record (or of the request that found nothing to write).
    written: Option<u64>,
    stage: Stage,
    /// The name of the record that exists for this document.
    record: Option<String>,
}

/// A record found at start.
pub(in crate::app) struct Offered {
    pub found: Found,
    pub problem: Option<Problem>,
    pub selected: bool,
}

enum Failure {
    Problem(Problem),
    Io(io::Error),
}

type Restoring = Receiver<Result<(Header, PathBuf), Failure>>;

#[derive(Default)]
pub(in crate::app) struct RecoverState {
    docs: HashMap<DocId, Tracked>,
    scan: Option<Receiver<Vec<Offered>>>,
    pub offer: Vec<Offered>,
    restoring: Vec<Restoring>,
    /// Records of closed documents whose writing was still going on: removed when it ends.
    leftovers: Vec<(Receiver<io::Result<()>>, String)>,
    next_open: u32,
    /// Since when Windows is waiting for the records (ndsession.rs).
    block_since: Option<Instant>,
    /// When `recovery_tick` next has something to do (a record to write, an answer to take).
    due: Option<Instant>,
}

/// The folder of the records and the one of the files that recovered documents are read from.
fn folders() -> Option<(PathBuf, PathBuf)> {
    let dir = Config::dir()?;
    Some((dir.join("recovery"), dir.join("recovery-open")))
}

impl RecoverState {
    /// A snapshot for this document is on its way: Save has to wait for it.
    pub fn asking(&self, doc: DocId) -> bool {
        self.docs
            .get(&doc)
            .is_some_and(|t| matches!(t.stage, Stage::Asked(_)))
    }
}

impl App {
    /// Looks for records left by a program that did not end (a thread: the folder is read and the
    /// files of the documents are asked about).
    pub(in crate::app) fn recovery_start(&mut self, ctx: &egui::Context) {
        let Some((records, opened)) = folders() else {
            return;
        };
        if !self.cfg.recovery || !(self.owns_session || !self.cfg.single_instance) {
            return;
        }
        let (tx, rx) = channel();
        let repaint = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("recovery-scan".into())
            .spawn(move || {
                let mine = std::process::id();
                let found = recovery::tidy(&records, &opened)
                    .into_iter()
                    // A document that another window of a running program is editing.
                    .filter(|f| f.header.pid == mine || !recovery::pid_alive(f.header.pid))
                    .map(|found| {
                        let problem = recovery::check(&found.header).err();
                        Offered {
                            selected: problem.is_none(),
                            found,
                            problem,
                        }
                    })
                    .collect::<Vec<_>>();
                let _ = tx.send(found);
                repaint.request_repaint();
            });
        if spawned.is_ok() {
            self.recovery.scan = Some(rx);
        }
    }

    /// Called every frame: takes the answers of the threads and keeps the records of the changed
    /// documents up to date.
    pub(in crate::app) fn recovery_tick(&mut self, ctx: &egui::Context) {
        self.recovery_poll(ctx);
        let Some((records, _)) = folders() else {
            return;
        };
        if !self.cfg.recovery {
            self.recovery.due = None;
            crate::endsession::set_stale(false);
            return;
        }
        let ending = crate::endsession::ending();
        if ending {
            // A box that is being typed goes to the worker, and so into the record.
            for doc in self.tabs.iter_mut().filter_map(|t| t.doc.as_mut()) {
                doc.edit.finish_all();
            }
        }
        let mut any_stale = false;
        let mut ask = Vec::new();
        let mut wake: Option<Duration> = None;
        let mut failed = None;
        for tab in &self.tabs {
            let Some(doc) = tab.doc.as_ref().filter(|d| d.edit.phase == Phase::Ready) else {
                continue;
            };
            let id = doc.id;
            let (rev, unsaved) = (doc.edit.revision, doc.edit.unsaved());
            let discarded = self
                .saving
                .closing
                .as_ref()
                .is_some_and(|c| c.discarded.contains(&id));
            let name = recovery::file_name(&tab.lexical);
            let t = self.recovery.docs.entry(id).or_insert_with(|| Tracked {
                seen: rev,
                changed: Instant::now(),
                dirty_since: None,
                written: None,
                stage: Stage::Idle,
                record: None,
            });
            if t.seen != rev {
                t.seen = rev;
                t.changed = Instant::now();
            }
            if let Stage::Writing(rx, wrote, _) = &t.stage {
                let wrote = *wrote;
                match rx.try_recv() {
                    Ok(result) => {
                        t.written = Some(wrote);
                        match result {
                            Ok(()) => t.record = Some(name.clone()),
                            Err(e) => failed = Some(e),
                        }
                        t.stage = Stage::Idle;
                    }
                    Err(TryRecvError::Empty) => wake = Some(Duration::from_millis(200)),
                    Err(TryRecvError::Disconnected) => t.stage = Stage::Idle,
                }
            }
            any_stale |= unsaved
                && !discarded
                && (!matches!(t.stage, Stage::Idle) || t.written != Some(rev));
            if !matches!(t.stage, Stage::Idle) {
                continue;
            }
            // The document is clean again (saved, or everything undone): no record.
            if !unsaved {
                if let Some(old) = t.record.take() {
                    recovery::remove(&records, &old);
                }
                t.written = None;
                t.dirty_since = None;
                continue;
            }
            if discarded {
                continue;
            }
            // Saved under another name: the old record is not for this file.
            if let Some(old) = t.record.take_if(|old| *old != name) {
                recovery::remove(&records, &old);
                t.written = None;
            }
            if self.saving.busy(id) || !doc.edit.settled() || t.written == Some(rev) {
                continue;
            }
            let quiet = t.changed.elapsed();
            let stale = t.dirty_since.get_or_insert_with(Instant::now).elapsed();
            if ending
                || quiet >= WRITE_DELAY
                || stale >= MAX_STALE
                || (doc.edit.restored && t.record.is_none())
            {
                ask.push(id);
                t.stage = Stage::Asked(rev);
                t.dirty_since = None;
            } else {
                let left = (WRITE_DELAY - quiet).min(MAX_STALE.saturating_sub(stale));
                wake = Some(wake.map_or(left, |w| w.min(left)));
            }
        }
        for id in ask {
            self.pdf.snapshot(id);
        }
        crate::endsession::set_stale(any_stale);
        if ending {
            let since = *self.recovery.block_since.get_or_insert_with(Instant::now);
            if !any_stale || since.elapsed() >= crate::endsession::BLOCK_LIMIT {
                crate::endsession::finished();
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        } else {
            self.recovery.block_since = None;
        }
        if let Some(e) = failed {
            self.info(t!("recovery.error.write", error = e));
        }
        self.recovery.due = wake.map(|after| Instant::now() + after);
        if let Some(after) = wake {
            ctx.request_repaint_after(after);
        }
    }

    /// A record is being made: the worker or the writing thread has not answered yet.
    pub(in crate::app) fn recovery_busy(&self) -> bool {
        // Only the documents `recovery_tick` looks at: the stage of another one never moves.
        let busy = |d: &document::DocView| {
            d.edit.phase == Phase::Ready
                && (self.recovery.docs.get(&d.id)).is_some_and(|t| !matches!(t.stage, Stage::Idle))
        };
        self.tabs.iter().filter_map(|t| t.doc.as_ref()).any(busy)
            || !self.recovery.leftovers.is_empty()
    }

    /// How long until the next record is to be written (zero: now).
    pub(in crate::app) fn recovery_due_in(&self) -> Option<Duration> {
        let due = self.recovery.due?;
        Some(due.saturating_duration_since(Instant::now()))
    }

    /// The bytes of a changed document arrived (the answer to the request of `recovery_tick`).
    /// Returns whether the snapshot was ours; Save asks for its own.
    pub(in crate::app) fn recovery_snapshot(
        &mut self,
        ctx: &egui::Context,
        id: DocId,
        result: &Result<Snapshot, EditError>,
    ) -> bool {
        let Some(t) = self.recovery.docs.get_mut(&id) else {
            return false;
        };
        let Stage::Asked(rev) = t.stage else {
            return false;
        };
        t.stage = Stage::Idle;
        t.written = Some(rev);
        let Some((records, _)) = folders() else {
            return true;
        };
        let Ok(snapshot) = result else {
            return true;
        };
        let Some(tab) = self
            .tabs
            .iter()
            .find(|t| t.doc.as_ref().is_some_and(|d| d.id == id))
        else {
            return true;
        };
        let Some(doc) = tab.doc.as_ref() else {
            return true;
        };
        let restored = tab.restored.as_ref().map(|r| r.prefix_len);
        // Nothing but a box that is still being typed: there is nothing to keep.
        // A record holds the changes as an update; none is written where that would leave text of
        // an encrypted document unencrypted.
        if snapshot.file.is_some()
            || snapshot.text_readable
            || (snapshot.tail.is_empty() && restored.is_none())
        {
            return true;
        }
        let prefix = restored.unwrap_or(snapshot.base.len());
        let Some(header) = Header::new(&tab.path, doc.edit.stamp, prefix, doc.pages.len()) else {
            return true;
        };
        let name = recovery::file_name(&tab.lexical);
        let written_as = name.clone();
        let (base, tail) = (snapshot.base.clone(), snapshot.tail.clone());
        let (tx, rx) = channel();
        let repaint = ctx.clone();
        let writer = crate::endsession::Writer::new();
        let spawned = std::thread::Builder::new()
            .name("recovery-write".into())
            .spawn(move || {
                let _writer = writer;
                let _ = tx.send(recovery::write(&records, &name, &header, &base, &tail));
                repaint.request_repaint();
            });
        if spawned.is_ok()
            && let Some(t) = self.recovery.docs.get_mut(&id)
        {
            t.stage = Stage::Writing(rx, rev, written_as);
        }
        true
    }

    /// The tab of a document is closed: its record goes.
    pub(in crate::app) fn recovery_closed(&mut self, id: DocId) {
        let Some(t) = self.recovery.docs.remove(&id) else {
            return;
        };
        self.drop_record(t);
    }

    /// The user chose Don't Save: the record goes, and is not written again while the question
    /// is open.
    pub(in crate::app) fn recovery_discarded(&mut self, id: DocId) {
        let Some(t) = self.recovery.docs.get_mut(&id) else {
            return;
        };
        let gone = std::mem::replace(
            t,
            Tracked {
                seen: t.seen,
                changed: Instant::now(),
                dirty_since: None,
                written: None,
                stage: Stage::Idle,
                record: None,
            },
        );
        self.drop_record(gone);
    }

    fn drop_record(&mut self, t: Tracked) {
        let Some((records, _)) = folders() else {
            return;
        };
        if let Some(name) = t.record {
            recovery::remove(&records, &name);
        }
        // A write that is still going on: the record it makes is removed when it ends.
        if let Stage::Writing(rx, _, name) = t.stage {
            self.recovery.leftovers.push((rx, name));
        }
    }

    /// The program ends normally: every document was saved or given up, so the records of this
    /// run are of no use (a discarded one whose write was still going on included). Not when
    /// Windows ends the session: then they are what is left.
    pub(in crate::app) fn recovery_exit(&mut self) {
        for tab in &mut self.tabs {
            Self::forget_restored(tab.restored.take());
        }
        let Some((records, _)) = folders() else {
            return;
        };
        if crate::endsession::ending() {
            return;
        }
        for _ in 0..100 {
            if crate::endsession::writers() == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let mine = std::process::id();
        for found in recovery::list(&records) {
            if found.header.pid == mine {
                let _ = std::fs::remove_file(&found.file);
            }
        }
    }

    /// The setting was turned off: nothing is kept any more.
    pub(in crate::app) fn recovery_turned_off(&mut self) {
        self.recovery.docs.clear();
        self.recovery.offer.clear();
        if let Some((records, _)) = folders() {
            recovery::remove_all(&records);
        }
    }

    /// The file made for a recovered document is no use any more.
    pub(in crate::app) fn forget_restored(restored: Option<Restored>) {
        if let Some(r) = restored {
            let _ = std::fs::remove_file(r.temp);
        }
    }

    fn recovery_poll(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.recovery.scan {
            match rx.try_recv() {
                Ok(found) => {
                    self.recovery.scan = None;
                    if !found.is_empty() {
                        self.recovery.offer = found;
                        self.recovery_win.open();
                    }
                }
                Err(TryRecvError::Disconnected) => self.recovery.scan = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        let mut arrived = Vec::new();
        self.recovery.restoring.retain(|rx| match rx.try_recv() {
            Ok(result) => {
                arrived.push(result);
                false
            }
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) => false,
        });
        for result in arrived {
            match result {
                Ok((header, temp)) => self.recovered_tab(ctx, &header, temp),
                Err(Failure::Problem(p)) => self.info(problem_text(&p)),
                Err(Failure::Io(e)) => self.info(t!("recovery.error.read", error = e)),
            }
        }
        let leftovers = std::mem::take(&mut self.recovery.leftovers);
        if let Some((records, _)) = folders() {
            for (rx, name) in leftovers {
                match rx.try_recv() {
                    Err(TryRecvError::Empty) => self.recovery.leftovers.push((rx, name)),
                    _ => recovery::remove(&records, &name),
                }
            }
        }
        if self.recovery.scan.is_some()
            || !self.recovery.restoring.is_empty()
            || !self.recovery.leftovers.is_empty()
        {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }

    /// Starts making the documents of the chosen records (the window's Recover).
    pub(in crate::app) fn recover_chosen(&mut self, ctx: &egui::Context) {
        let Some((_, opened)) = folders() else {
            return;
        };
        let chosen: Vec<Offered> = std::mem::take(&mut self.recovery.offer)
            .into_iter()
            .filter(|o| o.selected && o.problem.is_none())
            .collect();
        for item in chosen {
            self.recovery.next_open += 1;
            let temp = recovery::opened_file(&opened, self.recovery.next_open);
            let (tx, rx) = channel();
            let repaint = ctx.clone();
            let opened = opened.clone();
            let spawned = std::thread::Builder::new()
                .name("recovery-read".into())
                .spawn(move || {
                    let made = || {
                        std::fs::create_dir_all(&opened).map_err(Failure::Io)?;
                        let (header, bytes) =
                            recovery::bytes_of(&item.found.file).map_err(Failure::Problem)?;
                        std::fs::write(&temp, bytes).map_err(Failure::Io)?;
                        Ok((header, temp))
                    };
                    let _ = tx.send(made());
                    repaint.request_repaint();
                });
            if spawned.is_ok() {
                self.recovery.restoring.push(rx);
            }
        }
    }

    /// Removes the chosen records (the window's Discard).
    pub(in crate::app) fn discard_chosen(&mut self) {
        for item in std::mem::take(&mut self.recovery.offer) {
            if item.selected {
                let _ = std::fs::remove_file(&item.found.file);
            }
        }
    }

    /// Opens the recovered document in a tab of its original file.
    fn recovered_tab(&mut self, ctx: &egui::Context, header: &Header, temp: PathBuf) {
        let path = header.path();
        let key = lexical_key(&path);
        let name = file_name(&path);
        if let Some(index) = self.tabs.iter().position(|t| t.matches(&key)) {
            let has_changes = self.tabs[index]
                .doc
                .as_ref()
                .is_some_and(|d| self.would_lose(d.id));
            if has_changes {
                let _ = std::fs::remove_file(&temp);
                self.info(t!("recovery.error.open", file = name));
                return;
            }
            self.close_tab(index);
        }
        let zoom = ZoomMode::from_config(&self.cfg.zoom_mode, self.cfg.zoom_percent);
        let mut tab = DocTab::new(path, zoom, self.default_view_mode(), 0);
        tab.dark = Dark::new(self.cfg.dark_start, self.cfg.dark_keep_images);
        tab.read_from = Some(temp.clone());
        tab.restored = Some(Restored {
            stamp: header.stamp(),
            prefix_len: usize::try_from(header.prefix_len).unwrap_or(usize::MAX),
            temp,
        });
        self.tabs.push(tab);
        let index = self.tabs.len() - 1;
        self.activate_tab(index);
        self.start_opening(index);
        self.session_structure_changed = true;
        self.info(t!("recovery.recovered", file = name));
        ctx.request_repaint();
    }
}

pub(in crate::app) fn problem_text(problem: &Problem) -> String {
    match problem {
        Problem::Gone => t!("recovery.problem.gone"),
        Problem::Changed => t!("recovery.problem.changed"),
        Problem::Damaged => t!("recovery.problem.damaged"),
    }
}
