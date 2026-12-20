//! Apply Redactions (#108) from the document to the new file. The core (`pdf/edit/redact/`)
//! removes; this module decides what it is given and whether the result may be used:
//!
//! 1. [`plan`] reads the marks of the document as it is now, says what would happen and where the
//!    marked words occur elsewhere. Nothing is written.
//! 2. [`perform`] makes the pictures of the pages that need one, redacts, and looks at the result
//!    twice: with the core's own reader and with the text the engine finds in the areas. Something
//!    left: that page becomes a picture and everything is checked again; still something: an error.
//! 3. [`redact_to`] writes the checked bytes into a file that is not the original.
//!
//! Everything runs on one thread of the program on bytes that nobody changes meanwhile; the engine
//! is asked through [`Eyes`], which the tests replace.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use crate::export::{self, PageImage};
use crate::pdf::PdfError;
use crate::pdf::annot::{PageGeometry, UserRect};
use crate::pdf::edit::{
    self, Areas, EditError, Marks, Raster, Rasters, Removed, Secret, Snapshot, Survey,
};
use crate::pdf::inmemory::{Engine, InMemory};
use crate::pdf::protocol::CancelToken;
use crate::pdf::text::{MAX_PAGE_CHARS, PageText};
use crate::save::{self, Content, SaveError};

mod repeats;
#[cfg(test)]
mod tests;
pub use repeats::Repeats;

/// How much smaller the areas are (points) for the text the engine finds in the result: its cells
/// are not exactly those of the core.
const INSET: f32 = 0.3;
/// Two boxes that overlap by less (points) only touch.
const TOUCH: f32 = 0.05;
/// The engine keeps what it has read of a file; it is opened again after this many pages.
const REOPEN: usize = 64;
/// Up to this many marked pages are looked at one by one for pictures (each reads the file).
const ASKED: usize = 12;

/// What pictures of pages may take.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub dpi: f32,
    /// Pixels of one page; a larger one gets a lower resolution.
    pub pixels: f32,
    /// Bytes of uncompressed pictures held at once. When they are more, the pages are redacted in
    /// several rounds (the picture of a finished page is in the file, compressed).
    pub held: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            dpi: 300.0,
            pixels: 40_000_000.0,
            held: 256 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    #[default]
    Reading,
    Checking,
    /// Looking for the marked words elsewhere.
    Searching,
    Drawing,
    Removing,
    Verifying,
    Writing,
}

/// How far the thread is; the UI reads it and cancels with it.
pub struct Progress {
    pub cancel: CancelToken,
    at: Mutex<(Stage, usize, usize)>,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Progress {
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            cancel: CancelToken::default(),
            at: Mutex::default(),
            wake: Box::new(wake),
        }
    }

    /// The stage with the pages done and all of them (0: not counted).
    pub fn get(&self) -> (Stage, usize, usize) {
        *self.at.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set(&self, stage: Stage, done: usize, total: usize) -> Result<(), Failure> {
        let cancelled = {
            let mut at = self.at.lock().unwrap_or_else(PoisonError::into_inner);
            *at = (stage, done, total);
            self.cancel.is_cancelled()
        };
        (self.wake)();
        if cancelled {
            return Err(Failure::Cancelled);
        }
        Ok(())
    }

    /// Cancels; `false`: too late, the file is being written.
    pub fn try_cancel(&self) -> bool {
        // Under the lock: the thread either sees it before it writes, or has said that it does.
        let at = self.at.lock().unwrap_or_else(PoisonError::into_inner);
        let in_time = at.0 != Stage::Writing;
        if in_time {
            self.cancel.cancel();
        }
        in_time
    }
}

#[derive(Debug)]
pub enum Failure {
    Cancelled,
    Edit(EditError),
    Engine(PdfError),
    /// These pages (0-based) still had something in their areas, also as pictures. No file.
    Left(Vec<usize>),
    /// The new file would be the original one.
    SameFile,
    Write(SaveError),
}

impl Failure {
    /// For the log: nothing of the document, no path.
    pub fn kind(&self) -> String {
        match self {
            Self::Cancelled => "cancelled".into(),
            Self::Edit(_) => "failed: the document could not be rewritten".into(),
            Self::Engine(_) => "failed: the engine".into(),
            Self::Left(pages) => format!("refused: something left on {} page(s)", pages.len()),
            Self::SameFile => "refused: the original file".into(),
            Self::Write(_) => "failed: the file could not be written".into(),
        }
    }
}

impl From<EditError> for Failure {
    fn from(e: EditError) -> Self {
        Self::Edit(e)
    }
}

impl From<PdfError> for Failure {
    fn from(e: PdfError) -> Self {
        match e {
            PdfError::Cancelled => Self::Cancelled,
            e => Self::Engine(e),
        }
    }
}

/// What the PDF engine sees of a file in memory.
pub trait Eyes {
    fn text(&mut self, file: &Arc<Vec<u8>>, page: usize) -> Result<PageText, Failure>;

    /// The page as it is shown, at this size.
    fn picture(
        &mut self,
        file: &Arc<Vec<u8>>,
        page: usize,
        size: (u32, u32),
    ) -> Result<Raster, Failure>;
}

/// The real one: asks the worker and waits.
pub struct EngineEyes {
    engine: Engine,
    password: Option<Secret>,
    cancel: CancelToken,
    /// The file that is open and how many pages of it were read.
    open: Option<(Arc<Vec<u8>>, InMemory, usize)>,
}

impl EngineEyes {
    pub fn new(engine: Engine, password: Option<Secret>, cancel: CancelToken) -> Self {
        Self {
            engine,
            password,
            cancel,
            open: None,
        }
    }

    fn file(&mut self, file: &Arc<Vec<u8>>) -> Result<&InMemory, Failure> {
        let same = |(bytes, _, read): &(Arc<Vec<u8>>, InMemory, usize)| {
            Arc::ptr_eq(bytes, file) && *read < REOPEN
        };
        let open = match self.open.take() {
            Some(open) if same(&open) => open,
            old => {
                drop(old);
                let password = self.password.as_ref().map(|p| p.0.as_str());
                let opened = self.engine.open(file.clone(), password, &self.cancel)?;
                (file.clone(), opened, 0)
            }
        };
        let (_, opened, read) = self.open.insert(open);
        *read += 1;
        Ok(opened)
    }
}

impl Eyes for EngineEyes {
    fn text(&mut self, file: &Arc<Vec<u8>>, page: usize) -> Result<PageText, Failure> {
        let cancel = self.cancel.clone();
        Ok(self.file(file)?.text(page, &cancel)?)
    }

    fn picture(
        &mut self,
        file: &Arc<Vec<u8>>,
        page: usize,
        (width, height): (u32, u32),
    ) -> Result<Raster, Failure> {
        let cancel = self.cancel.clone();
        let opened = self.file(file)?;
        let mut image = PageImage::new(width, height);
        for tile in export::strips(width, height) {
            let strip = opened.render(page, (width, height), tile, &cancel)?;
            image.put(tile, &strip);
        }
        Ok(Raster {
            width,
            height,
            rgb: image.into_rgb(),
        })
    }
}

/// What applying the marks of a document would do. The file it was made for is in it, so that
/// nothing that happens in the program meanwhile changes what is redacted.
pub struct Plan {
    file: Arc<Vec<u8>>,
    password: Option<Secret>,
    pages: BTreeMap<usize, PageGeometry>,
    /// What is removed: the marks, and around text in pictures a little more ([`covering`]).
    areas: Areas,
    /// How many marks there are, on how many pages.
    pub marks: usize,
    pub marked_pages: usize,
    pub survey: Survey,
    pub repeats: Repeats,
    /// The document has properties that can be cleared.
    pub properties: bool,
}

impl Plan {
    pub fn password(&self) -> Option<Secret> {
        self.password.clone()
    }
}

/// The box of a character in the user space of its page.
fn cell(geometry: &PageGeometry, text: &PageText, index: usize) -> Option<UserRect> {
    let c = text.chars.get(index)?;
    let says = c.ch == HYPHEN || !(c.ch.is_whitespace() || c.ch.is_control());
    (says && !c.rect.is_empty()).then(|| geometry.rect_to_user(c.rect))
}

/// What the engine says for a hyphen at the end of a line.
const HYPHEN: char = crate::pdf::text::LINE_HYPHEN;

fn meets(a: &UserRect, b: &UserRect, touch: f32) -> bool {
    let over = |a0: f32, a1: f32, b0: f32, b1: f32| a1.min(b1) - a0.max(b0) > touch;
    over(a.x0, a.x1, b.x0, b.x1) && over(a.y0, a.y1, b.y0, b.y1)
}

/// The characters that meet one of the areas.
fn under(geometry: &PageGeometry, text: &PageText, areas: &[UserRect]) -> Vec<usize> {
    (0..text.chars.len())
        .filter(|&i| {
            cell(geometry, text, i).is_some_and(|c| areas.iter().any(|a| meets(&c, a, TOUCH)))
        })
        .collect()
}

/// The areas of a page grown to all of the characters they meet. The core removes a character
/// whole, but of a picture only what is in the area: without this the upper ends of scanned letters
/// would stay above a mark that is lower than its line.
fn covering(geometry: &PageGeometry, text: &PageText, areas: &[UserRect]) -> Vec<UserRect> {
    let mut all = areas.to_vec();
    let met = under(geometry, text, areas);
    // A space has no box of its own. A gap there would show how long the words were.
    let beside = |a: usize, b: usize| {
        a + 1 == b || (a + 2 == b && matches!(text.chars[a + 1].ch, ' ' | '\u{a0}'))
    };
    for run in met.chunk_by(|&a, &b| beside(a, b)) {
        let (Some(&first), Some(&last)) = (run.first(), run.last()) else {
            continue;
        };
        for line in text.line_rects(first, last) {
            let r = geometry.rect_to_user(line);
            // Not to the edge, where the next character begins.
            let grown = UserRect {
                x0: r.x0 + TOUCH,
                y0: r.y0 + TOUCH,
                x1: r.x1 - TOUCH,
                y1: r.y1 - TOUCH,
            };
            if grown.width() > TOUCH && grown.height() > TOUCH {
                all.push(grown);
            }
        }
    }
    all
}

/// Reads the marks of a document and says what applying them would do; `None`: there are none.
pub fn plan(
    snapshot: &Snapshot,
    eyes: &mut impl Eyes,
    progress: &Progress,
) -> Result<Option<Plan>, Failure> {
    progress.set(Stage::Reading, 0, 0)?;
    let file = Arc::new(snapshot.bytes()?);
    let password = snapshot.password.clone();
    let word = password.as_ref().map(|p| p.0.as_str());
    let marks: Marks = edit::marks_of(&file, word)?;
    if marks.pages.is_empty() {
        return Ok(None);
    }
    let mut texts = BTreeMap::new();
    for (done, &page) in marks.pages.keys().enumerate() {
        progress.set(Stage::Reading, done, marks.pages.len())?;
        texts.insert(page, eyes.text(&file, page)?);
    }
    progress.set(Stage::Checking, 0, 0)?;
    let mut areas = marks.areas();
    let mut survey = edit::check(&file, word, &areas)?;
    let mut seen: BTreeSet<usize> = survey.rasters.keys().copied().collect();
    if survey.removed.pictures > 0 {
        seen.extend(with_pictures(&file, word, &areas, progress)?);
    }
    let mut grown = false;
    for (page, list) in &mut areas {
        if seen.contains(page) {
            let all = covering(&marks.pages[page].geometry, &texts[page], list);
            grown |= all.len() != list.len();
            *list = all;
        }
    }
    if grown {
        progress.set(Stage::Checking, 0, 0)?;
        survey = edit::check(&file, word, &areas)?;
    }
    let needles = repeats::needles(&marks, &texts);
    let repeats = repeats::find(&file, word, &marks, &areas, needles, eyes, progress)?;
    let properties = edit::has_properties(&file, word)?;
    Ok(Some(Plan {
        pages: marks.pages.iter().map(|(&n, p)| (n, p.geometry)).collect(),
        marks: marks.total(),
        marked_pages: marks.pages.len(),
        areas,
        survey,
        repeats,
        properties,
        file,
        password,
    }))
}

/// The pages where a picture is in an area. The core counts over all pages, so a few are asked one
/// by one; of many each is taken for one of them.
fn with_pictures(
    file: &[u8],
    password: Option<&str>,
    areas: &Areas,
    progress: &Progress,
) -> Result<Vec<usize>, Failure> {
    let mut pages: Vec<usize> = areas.keys().copied().collect();
    if (2..=ASKED).contains(&pages.len()) {
        pages.clear();
        for (done, (page, list)) in areas.iter().enumerate() {
            progress.set(Stage::Checking, done, areas.len())?;
            let one = Areas::from([(*page, list.clone())]);
            if edit::check(file, password, &one)?.removed.pictures > 0 {
                pages.push(*page);
            }
        }
    }
    Ok(pages)
}

/// A redacted file that was checked.
#[derive(Debug, Default)]
pub struct Done {
    /// Empty once they are written.
    pub bytes: Vec<u8>,
    /// The pages that became pictures.
    pub pictures: BTreeSet<usize>,
    /// With the marks, which are counted as comments.
    pub removed: Removed,
    pub marks: usize,
    pub signatures: usize,
}

/// The size of the picture of a page in pixels.
fn picture_size(geometry: &PageGeometry, limits: &Limits) -> (u32, u32) {
    let (w, h) = geometry.view_size();
    let (w, h) = (w.max(1.0), h.max(1.0));
    let wanted = limits.dpi / 72.0;
    let most = (limits.pixels / (w * h)).sqrt();
    // The most a JPEG can have on a side.
    let scale = wanted.min(most).min(65_000.0 / w.max(h));
    let side = |v: f32| (v * scale).round().max(1.0) as u32;
    (side(w), side(h))
}

struct Work<'a, E> {
    plan: &'a Plan,
    eyes: &'a mut E,
    progress: &'a Progress,
    limits: &'a Limits,
    areas: Areas,
    /// The document with the content of its pages alone, made when a picture is needed.
    content: Option<Arc<Vec<u8>>>,
    /// The result so far.
    file: Arc<Vec<u8>>,
    removed: Removed,
    pictures: BTreeSet<usize>,
}

impl<E: Eyes> Work<'_, E> {
    fn password(&self) -> Option<&str> {
        self.plan.password.as_ref().map(|p| p.0.as_str())
    }

    /// Redacts `direct` as they are and `pages` as pictures, as many at once as may be held.
    fn redact(&mut self, direct: &[usize], pages: &[usize]) -> Result<(), Failure> {
        let mut batch: Vec<usize> = direct.to_vec();
        let mut rasters = Rasters::new();
        let mut held = 0;
        for (done, &page) in pages.iter().enumerate() {
            self.progress.set(Stage::Drawing, done, pages.len())?;
            let size = picture_size(&self.plan.pages[&page], self.limits);
            let bytes = size.0 as usize * size.1 as usize * 3;
            if held > 0 && held + bytes > self.limits.held {
                self.apply(&std::mem::take(&mut batch), &std::mem::take(&mut rasters))?;
                held = 0;
            }
            if self.content.is_none() {
                let content = edit::content_only(&self.plan.file, self.password())?;
                self.content = Some(Arc::new(content));
            }
            let content = self.content.clone().unwrap_or_default();
            rasters.insert(page, self.eyes.picture(&content, page, size)?);
            held += bytes;
            batch.push(page);
        }
        if !batch.is_empty() {
            self.apply(&batch, &rasters)?;
        }
        self.pictures.extend(pages);
        Ok(())
    }

    fn apply(&mut self, pages: &[usize], rasters: &Rasters) -> Result<(), Failure> {
        self.progress.set(Stage::Removing, 0, 0)?;
        let areas: Areas = pages
            .iter()
            .map(|page| (*page, self.areas[page].clone()))
            .collect();
        // Every page that was drawn becomes its picture, also one only the engine objects to.
        let forced = rasters.keys().copied().collect();
        let done = edit::apply_forced(&self.file, self.password(), &areas, rasters, &forced)?;
        self.removed = sum(self.removed, done.removed);
        self.file = Arc::new(done.bytes);
        Ok(())
    }

    /// The pages of the result with something left in their areas.
    fn left(&mut self) -> Result<Vec<usize>, Failure> {
        self.progress.set(Stage::Verifying, 0, self.areas.len())?;
        let left = edit::verify(&self.file, self.password(), &self.areas)?;
        let mut pages: BTreeSet<usize> = left.iter().map(|l| l.page).collect();
        for (done, (&page, areas)) in self.areas.iter().enumerate() {
            self.progress
                .set(Stage::Verifying, done, self.areas.len())?;
            let text = self.eyes.text(&self.file, page)?;
            if seen_in(&self.plan.pages[&page], &text, areas) {
                pages.insert(page);
            }
        }
        Ok(pages.into_iter().collect())
    }
}

/// Whether the engine finds text in the areas of a page that was redacted. A page with more text
/// than is read counts as such: what was not read is not known.
fn seen_in(geometry: &PageGeometry, text: &PageText, areas: &[UserRect]) -> bool {
    let smaller: Vec<UserRect> = areas
        .iter()
        .map(|a| {
            let by = INSET.min(a.width().min(a.height()) / 4.0);
            UserRect {
                x0: a.x0 + by,
                y0: a.y0 + by,
                x1: a.x1 - by,
                y1: a.y1 - by,
            }
        })
        .collect();
    text.chars.len() >= MAX_PAGE_CHARS || !under(geometry, text, &smaller).is_empty()
}

fn sum(a: Removed, b: Removed) -> Removed {
    Removed {
        characters: a.characters + b.characters,
        pictures: a.pictures + b.pictures,
        drawings: a.drawings + b.drawings,
        comments: a.comments + b.comments,
        fields: a.fields + b.fields,
        links: a.links + b.links,
    }
}

/// Makes the redacted file in memory; only a checked one is returned. `clear`: without the
/// document properties.
fn perform(
    plan: &Plan,
    clear: bool,
    eyes: &mut impl Eyes,
    progress: &Progress,
    limits: &Limits,
) -> Result<Done, Failure> {
    progress.set(Stage::Removing, 0, 0)?;
    let password = plan.password.as_ref().map(|p| p.0.as_str());
    let file = if clear {
        Arc::new(edit::without_properties(&plan.file, password)?)
    } else {
        plan.file.clone()
    };
    let mut work = Work {
        plan,
        eyes,
        progress,
        limits,
        areas: plan.areas.clone(),
        content: None,
        file,
        removed: Removed::default(),
        pictures: BTreeSet::new(),
    };
    let pictures: Vec<usize> = plan.survey.rasters.keys().copied().collect();
    let direct: Vec<usize> = plan
        .areas
        .keys()
        .copied()
        .filter(|page| !plan.survey.rasters.contains_key(page))
        .collect();
    work.redact(&direct, &pictures)?;

    let left = work.left()?;
    if !left.is_empty() {
        // A picture of the page that shows something is of no more use a second time.
        let again: Vec<usize> = left
            .iter()
            .copied()
            .filter(|page| work.pictures.contains(page))
            .collect();
        if !again.is_empty() {
            return Err(Failure::Left(again));
        }
        for page in &left {
            let text = work.eyes.text(&plan.file, *page)?;
            let list = covering(&plan.pages[page], &text, &work.areas[page]);
            work.areas.insert(*page, list);
        }
        work.redact(&[], &left)?;
        let left = work.left()?;
        if !left.is_empty() {
            return Err(Failure::Left(left));
        }
    }
    let (file, pictures, removed) = (work.file, work.pictures, work.removed);
    // The marks went with their areas; one that did not was not applied.
    if edit::has_marks(&file, password)? {
        return Err(Failure::Left(plan.pages.keys().copied().collect()));
    }
    progress.set(Stage::Verifying, 0, 0)?;
    Ok(Done {
        bytes: Arc::try_unwrap(file).unwrap_or_else(|file| file.to_vec()),
        pictures,
        removed,
        marks: plan.marks,
        signatures: plan.survey.signatures,
    })
}

/// Whether two paths name the same file, as far as the file system can tell.
fn same_file(a: &Path, b: &Path) -> bool {
    let real = |p: &Path| std::fs::canonicalize(p).ok();
    a == b || real(a).is_some_and(|a| Some(a) == real(b))
}

/// Where the new file goes.
#[derive(Clone, Debug)]
pub struct Target {
    pub path: PathBuf,
    /// The file of the document, which is never written to.
    pub original: PathBuf,
}

/// [`perform`], and the checked bytes into the new file. Whatever fails or is cancelled before:
/// nothing is written.
pub fn redact_to(
    target: &Target,
    plan: &Plan,
    clear: bool,
    eyes: &mut impl Eyes,
    progress: &Progress,
    limits: &Limits,
) -> Result<Done, Failure> {
    if same_file(&target.path, &target.original) {
        return Err(Failure::SameFile);
    }
    let mut done = perform(plan, clear, eyes, progress, limits)?;
    progress.set(Stage::Writing, 0, 0)?;
    let bytes = Content::Bytes(std::mem::take(&mut done.bytes));
    save::write(&target.path, &bytes, None).map_err(Failure::Write)?;
    Ok(done)
}
