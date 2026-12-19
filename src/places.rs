//! The remembered positions of the documents (#175): for every document the places Previous View /
//! Next View lead to, the place it was left at and its zoom, kept in `places.json` next to the
//! settings, also after the document is closed and the program is restarted.
//!
//! Modelled on `session.rs` (written through a temporary file, a missing or broken file is an empty
//! store), but it holds documents that are not open, so it has a limit (`MAX_DOCUMENTS`, the longest
//! unused are dropped first) and a writer thread of its own: the UI thread never waits for the disk,
//! and a single thread writes, so an older content can never overwrite a newer one.
//!
//! The key of a document is the lexical key of its path (`app::document::lexical_key`): text only,
//! no file system access on the UI thread, so a path on a network share that does not answer holds
//! nothing up.

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::pageview::Turn;
use crate::pdf::links::{History, ViewPlace};
use crate::view::ZoomMode;

/// How many documents are kept.
pub const MAX_DOCUMENTS: usize = 200;

/// A `ViewPlace` as it is stored (the turn as degrees, like the session).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    pub page: usize,
    pub y: f32,
    pub exact: Option<(f32, f32)>,
    pub turn: u16,
    pub centre_page: usize,
    pub centre: (f32, f32),
}

impl Default for Place {
    fn default() -> Self {
        Self {
            page: 0,
            y: 0.0,
            exact: None,
            turn: 0,
            centre_page: 0,
            centre: (0.0, 0.0),
        }
    }
}

impl From<&ViewPlace> for Place {
    fn from(p: &ViewPlace) -> Self {
        Self {
            page: p.page,
            y: p.y,
            exact: p.exact,
            turn: p.turn.to_config(),
            centre_page: p.centre_page,
            centre: p.centre,
        }
    }
}

impl Place {
    /// The place for a document of `pages` pages; `None` when it is not on it or holds a number
    /// that is not a number (a hand-edited or damaged file).
    fn usable(&self, pages: usize) -> Option<ViewPlace> {
        let finite = |(a, b): (f32, f32)| a.is_finite() && b.is_finite();
        if self.page >= pages
            || self.centre_page >= pages
            || !self.y.is_finite()
            || !finite(self.centre)
            || self.exact.is_some_and(|e| !finite(e))
        {
            return None;
        }
        Some(ViewPlace {
            page: self.page,
            y: self.y,
            exact: self.exact,
            turn: Turn::from_config(self.turn),
            centre_page: self.centre_page,
            centre: self.centre,
        })
    }
}

/// What is remembered of one document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    /// `lexical_key` of the path.
    pub key: String,
    /// Previous View places, oldest first.
    pub back: Vec<Place>,
    /// Where the document was left (the top of the view); `None` = not known.
    pub left: Option<Place>,
    /// Next View places, the nearest last.
    pub forward: Vec<Place>,
    /// Zoom as `ZoomMode::to_config`.
    pub zoom_mode: String,
    pub zoom_percent: f32,
    /// When the document was last used (unix seconds).
    pub used: u64,
}

impl Default for Entry {
    fn default() -> Self {
        Self {
            key: String::new(),
            back: Vec::new(),
            left: None,
            forward: Vec::new(),
            zoom_mode: "fit_width".into(),
            zoom_percent: 100.0,
            used: 0,
        }
    }
}

impl Entry {
    pub fn new(
        key: String,
        history: &History,
        left: &ViewPlace,
        zoom: ZoomMode,
        used: u64,
    ) -> Self {
        let (back, forward) = history.places();
        let (zoom_mode, zoom_percent) = zoom.to_config();
        Self {
            key,
            back: back.iter().map(Place::from).collect(),
            left: Some(Place::from(left)),
            forward: forward.iter().map(Place::from).collect(),
            zoom_mode: zoom_mode.to_owned(),
            zoom_percent,
            used,
        }
    }

    pub fn zoom(&self) -> ZoomMode {
        ZoomMode::from_config(&self.zoom_mode, self.zoom_percent)
    }

    /// The same except for the time of use (what decides whether the entry changed).
    pub fn same_as(&self, other: &Entry) -> bool {
        Entry {
            used: other.used,
            ..self.clone()
        } == *other
    }

    /// The history a document of `pages` pages opens with; places on pages it does not have are
    /// dropped, the lists are cut to `limit`.
    ///
    /// A document the user opens starts at its first (or the requested) page, so Previous View
    /// has to lead to where the reader stopped: its back list is the stored one plus the place it
    /// was left at (not when that is on the page it opens at, there is nothing to go back to), and
    /// no forward list. A tab restored from the session opens where it was: both lists as stored.
    pub fn history(
        &self,
        pages: usize,
        limit: usize,
        from_session: bool,
        start_page: usize,
    ) -> History {
        let keep = |list: &[Place]| -> Vec<ViewPlace> {
            list.iter().filter_map(|p| p.usable(pages)).collect()
        };
        if from_session {
            return History::with_places(limit, keep(&self.back), keep(&self.forward));
        }
        let mut history = History::with_places(limit, keep(&self.back), Vec::new());
        if let Some(left) = self.left.as_ref().and_then(|p| p.usable(pages))
            && left.page != start_page
        {
            history.jumped(left);
        }
        history
    }

    /// Cleans up what was read from a file.
    fn sanitize(&mut self) {
        if !self.zoom_percent.is_finite() {
            self.zoom_percent = 100.0;
        }
    }
}

/// The remembered documents.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Places {
    pub documents: Vec<Entry>,
}

impl Places {
    pub fn path() -> Option<PathBuf> {
        Config::dir().map(|d| d.join("places.json"))
    }

    /// Reads the store; a missing or broken file gives an empty one.
    pub fn load() -> Self {
        Self::path()
            .map(|p| Self::load_from(&p))
            .unwrap_or_default()
    }

    pub fn load_from(path: &Path) -> Self {
        let mut places: Places = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        places.documents.retain(|e| !e.key.is_empty());
        places.documents.iter_mut().for_each(Entry::sanitize);
        places.trim();
        places
    }

    /// Writes through a temporary file, so a crash never leaves half a file.
    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string(self)?)?;
        std::fs::rename(&tmp, path)
    }

    pub fn get(&self, key: &str) -> Option<&Entry> {
        self.documents.iter().find(|e| e.key == key)
    }

    /// Stores the entry of a document (replacing the old one); the longest unused document goes
    /// when there are too many.
    pub fn put(&mut self, entry: Entry) {
        match self.documents.iter_mut().find(|e| e.key == entry.key) {
            Some(old) => *old = entry,
            None => self.documents.push(entry),
        }
        self.trim();
    }

    fn trim(&mut self) {
        while self.documents.len() > MAX_DOCUMENTS {
            let oldest = self
                .documents
                .iter()
                .enumerate()
                .min_by_key(|(_, e)| e.used)
                .map(|(i, _)| i);
            match oldest {
                Some(i) => {
                    self.documents.remove(i);
                }
                None => break,
            }
        }
    }

    pub fn clear(&mut self) {
        self.documents.clear();
    }
}

/// Seconds since 1970.
pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

enum Message {
    Write(Box<Places>),
    /// Answered when everything sent before is written.
    Flush(mpsc::Sender<()>),
}

/// The one thread that writes the store. Only the newest of the contents waiting is written.
pub struct Writer {
    tx: mpsc::Sender<Message>,
}

impl Writer {
    /// Starts the thread; `path` `None` = nothing is written (no settings folder).
    pub fn start(path: Option<PathBuf>) -> Self {
        let (tx, rx) = mpsc::channel::<Message>();
        let spawned = std::thread::Builder::new()
            .name("places-writer".into())
            .spawn(move || {
                while let Ok(first) = rx.recv() {
                    let mut latest = None;
                    let mut acks = Vec::new();
                    let mut message = Some(first);
                    while let Some(m) = message.take() {
                        match m {
                            Message::Write(p) => latest = Some(p),
                            Message::Flush(ack) => acks.push(ack),
                        }
                        message = rx.try_recv().ok();
                    }
                    if let (Some(p), Some(path)) = (latest, &path)
                        && let Err(e) = p.save_to(path)
                    {
                        crate::diag::warn("places", format!("places.json not written: {e}"));
                    }
                    for ack in acks {
                        let _ = ack.send(());
                    }
                }
            });
        if spawned.is_err() {
            crate::diag::warn("places", "the writer thread did not start");
        }
        Self { tx }
    }

    /// Queues `places` to be written.
    pub fn write(&self, places: Places) {
        let _ = self.tx.send(Message::Write(Box::new(places)));
    }

    /// Waits (at most `wait`) until everything queued is written: at exit.
    pub fn flush(&self, wait: Duration) {
        let (ack, done) = mpsc::channel();
        if self.tx.send(Message::Flush(ack)).is_ok() {
            let _ = done.recv_timeout(wait);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(page: usize) -> ViewPlace {
        ViewPlace {
            page,
            y: 10.0,
            exact: None,
            turn: Turn::R90,
            centre_page: page,
            centre: (5.0, 6.0),
        }
    }

    fn entry(key: &str, used: u64) -> Entry {
        Entry {
            key: key.into(),
            used,
            ..Default::default()
        }
    }

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("mmpdfedit-places-{name}-{}", std::process::id()))
    }

    #[test]
    fn roundtrip_and_a_broken_file() {
        let dir = temp("round");
        let file = dir.join("places.json");
        let mut history = History::new(20);
        history.jumped(place(2));
        history.jumped(place(7));
        let mut places = Places::default();
        places.put(Entry::new(
            "a.pdf".into(),
            &history,
            &place(9),
            ZoomMode::Percent(150.0),
            5,
        ));
        places.save_to(&file).unwrap();
        let loaded = Places::load_from(&file);
        assert_eq!(loaded, places);
        let e = loaded.get("a.pdf").unwrap();
        assert_eq!(e.zoom(), ZoomMode::Percent(150.0));
        assert_eq!(e.back.len(), 2);
        // Missing fields get defaults; a broken file is an empty store.
        std::fs::write(
            &file,
            r#"{ "documents": [ { "key": "b.pdf" }, { "back": [] } ] }"#,
        )
        .unwrap();
        let loaded = Places::load_from(&file);
        assert_eq!(
            loaded.documents.len(),
            1,
            "an entry without a key is dropped"
        );
        assert_eq!(loaded.documents[0].zoom(), ZoomMode::FitWidth);
        std::fs::write(&file, "{ not json").unwrap();
        assert_eq!(Places::load_from(&file), Places::default());
        assert_eq!(Places::load_from(&dir.join("none.json")), Places::default());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_longest_unused_documents_go_first() {
        let mut places = Places::default();
        for i in 0..MAX_DOCUMENTS + 5 {
            places.put(entry(&format!("{i}.pdf"), 1000 + i as u64));
        }
        assert_eq!(places.documents.len(), MAX_DOCUMENTS);
        assert!(places.get("0.pdf").is_none() && places.get("4.pdf").is_none());
        assert!(places.get("5.pdf").is_some());
        // An entry of a document already there is replaced, not added.
        places.put(entry("5.pdf", 1));
        assert_eq!(places.documents.len(), MAX_DOCUMENTS);
        assert_eq!(places.get("5.pdf").unwrap().used, 1);
        // The oldest of all is now that one.
        places.put(entry("new.pdf", 99_999));
        assert!(places.get("5.pdf").is_none());
        places.clear();
        assert!(places.documents.is_empty());
    }

    #[test]
    fn places_the_document_does_not_have_are_dropped() {
        let mut history = History::new(20);
        for page in [1, 4, 8] {
            history.jumped(place(page));
        }
        let mut e = Entry::new("a.pdf".into(), &history, &place(9), ZoomMode::FitPage, 1);
        e.back[0].y = f32::NAN;
        // A document that became shorter (5 pages): only page 4 is left; the one with a number that
        // is not a number goes too.
        let h = e.history(5, 20, true, 0);
        assert_eq!(h.places().0, [place(4)]);
        let h = e.history(100, 20, true, 0);
        assert_eq!(h.places().0, [place(4), place(8)]);
        assert!(h.places().1.is_empty());
    }

    #[test]
    fn a_document_opened_by_the_user_goes_back_to_where_it_was_left() {
        let mut history = History::new(20);
        history.jumped(place(1));
        history.jumped(place(3));
        history.back(place(12)); // 12 is now the forward place
        let e = Entry::new("a.pdf".into(), &history, &place(12), ZoomMode::FitWidth, 1);
        let h = e.history(50, 20, false, 0);
        assert_eq!(h.places().0, [place(1), place(12)]);
        assert!(h.places().1.is_empty(), "no forward list");
        // At the page it was left on: nothing to go back to there.
        let h = e.history(50, 20, false, 12);
        assert_eq!(h.places().0, [place(1)]);
        // Restored from the session: as stored, without the place it was left at.
        let h = e.history(50, 20, true, 0);
        assert_eq!(h.places().0, [place(1)]);
        assert_eq!(h.places().1, [place(12)]);
        // The limit applies.
        let h = e.history(50, 1, false, 0);
        assert_eq!(h.places().0, [place(12)]);
    }

    #[test]
    fn a_change_is_seen_except_for_the_time_of_use() {
        let a = entry("a.pdf", 1);
        let mut b = entry("a.pdf", 99);
        assert!(a.same_as(&b));
        b.zoom_percent = 50.0;
        assert!(!a.same_as(&b));
    }

    #[test]
    fn the_writer_writes_the_newest_and_flush_waits_for_it() {
        let dir = temp("writer");
        let file = dir.join("places.json");
        let writer = Writer::start(Some(file.clone()));
        for i in 0..20 {
            let mut p = Places::default();
            p.put(entry("a.pdf", i));
            writer.write(p);
        }
        writer.flush(Duration::from_secs(10));
        assert_eq!(Places::load_from(&file).get("a.pdf").unwrap().used, 19);
        writer.write(Places::default());
        writer.flush(Duration::from_secs(10));
        assert!(Places::load_from(&file).documents.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
