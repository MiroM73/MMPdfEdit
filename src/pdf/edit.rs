//! The edit session of a document (#12): the file as it was read, the text annotations on it, and the
//! changes made to them.
//!
//! PDFium never edits a document. Every change is turned into **one incremental update** against the
//! file as it was read (the *tail*): the file followed by the tail is what PDFium then shows and
//! what gets saved. The tail is rebuilt from scratch every time, so going back to the old state
//! gives an empty tail again.
//!
//! An annotation is identified by an [`AnnotKey`] that stays the same for the life of the session.
//! A change sets the new value of one key ([`EditSession::apply`]) and returns the old one, so undo
//! is applying that. Nothing here needs PDFium; the session is built on its own thread.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use lopdf::{
    Dictionary, Document, IncrementalDocument, LoadOptions, Object, ObjectId, xref::XrefRecovery,
};

use crate::pdf::annot::{Access, Annot, LinkDest, PageGeometry, UserRect};
use crate::pdf::appearance::{EmbeddedFont, Font, FontError, FontUse, appearance};
use crate::pdf::attach::{self, AttachedFile};
use crate::pdf::edit_parse as parse;
use crate::pdf::form_ap;
use crate::pdf::marks::Mark;
use crate::pdf::markup;
use crate::pdf::shape_ap;
use crate::pdf::stamp::StampLook;
use crate::pdf::stamp_ap;
use crate::pdf::text::TextRect;

mod clean;
mod crop;
mod fields;
mod flatten_comments;
mod import;
mod info;
mod labels;
mod links;
mod marks;
mod merge;
mod ocrlayer;
pub mod outline;
mod outline_io;
mod outline_session;
mod pages;
mod scan;
mod scanpage;
mod security;
mod split;
mod write;
mod xfdf_import;
#[cfg(test)]
pub use clean::clean;
#[cfg(test)]
pub use clean::clean_with;
pub use clean::rewrite;
pub use crop::CropRect;
pub use import::{ImportSet, Source};
pub use info::decode_text as label_text;
use labels::LabelSet;
pub use merge::Merger;

/// The bytes of a label prefix as it is written into a file.
pub fn label_text_bytes(text: &str) -> Vec<u8> {
    match info::encode_text(text) {
        Object::String(bytes, _) => bytes,
        _ => Vec::new(),
    }
}
pub use info::{InfoChange, InfoFields};
pub use labels::{Range as LabelRange, Style as LabelStyle, format as format_label};
pub use outline::{OutlineChange, OutlineNode};
pub use pages::{PageId, PageState};
use pages::{inherited_raw, tree_root};
use scan::{Scanner, scan};
pub use security::{NewSecurity, Security, SecurityChange};
pub use split::{Part, PlanError, SplitBy, Splitter, every, part_names, ranges};
pub(crate) use write::utf16 as utf16_string;
use write::{
    SkipWriter, attachment_dictionary, comment_dictionary, dictionary_of, markup_dictionary,
    note_dictionary, pdf_date, shape_dictionary, stamp_dictionary,
};
pub use xfdf_import::{Imported, comments_of};

/// Identifies one annotation for the life of a session.
pub type AnnotKey = u64;

/// What a file says about an annotation besides its value.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Meta {
    pub author: String,
    /// `/M` as written: a PDF date.
    pub modified: String,
    /// The annotation this one replies to.
    pub parent: Option<AnnotKey>,
}

/// An annotation of the document, as the UI needs it.
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub key: AnnotKey,
    pub annot: Annot,
    pub access: Access,
    pub meta: Meta,
}

/// The result of [`EditSession::apply`].
#[derive(Clone, Debug, PartialEq)]
pub struct Applied {
    pub key: AnnotKey,
    /// What the annotation was: `None` if there was none. Applying it undoes the change.
    pub before: Option<Annot>,
    /// What it is now (the box may have grown to hold the text).
    pub after: Option<Annot>,
}

/// One incremental update.
#[derive(Debug, Default)]
pub struct Tail {
    /// Appended to the base; empty when nothing differs from it.
    pub bytes: Vec<u8>,
    /// The object of each annotation written in the update.
    #[cfg_attr(not(test), allow(dead_code))]
    pub ids: BTreeMap<AnnotKey, ObjectId>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditError {
    /// The file cannot be read well enough to be changed.
    Unreadable(String),
    /// The file is damaged: its cross-reference table had to be rebuilt.
    Damaged,
    /// The file is encrypted and could not be decrypted.
    Encrypted,
    /// The password given for an encrypted file is not one of its passwords.
    WrongPassword,
    /// A password or a restriction cannot be set without an owner password (#19).
    OwnerRequired,
    /// The permissions password given is not the owner password of the file (#19).
    OwnerPassword,
    /// The font of a changed annotation is not available.
    UnknownFont(String),
    Font(FontError),
    /// A change named an annotation or page that does not exist.
    NoSuchTarget,
    /// The annotation can only be deleted.
    NotEditable,
    /// The update could not be written.
    Write(String),
    /// The permissions of the encrypted file do not allow annotations.
    Forbidden,
    /// The file was changed on disk after the document was opened.
    Changed,
    /// The engine sees other pages or annotations than the session.
    Mismatch,
    /// The permissions of the encrypted file do not allow changing its pages.
    PagesForbidden,
    /// A page operation that would change nothing (a crop that is there already).
    Unchanged,
    /// A print job is using the document.
    #[cfg_attr(not(windows), allow(dead_code))] // printing is Windows only
    Printing,
    /// The PDF engine failed.
    Engine(String),
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(e) => write!(f, "the file cannot be read for editing: {e}"),
            Self::Damaged => f.write_str("the file is damaged (no usable cross-reference table)"),
            Self::Encrypted => f.write_str("the encrypted file cannot be edited"),
            Self::WrongPassword => f.write_str("the password does not open the file"),
            Self::OwnerRequired => f.write_str("an owner password is needed"),
            Self::OwnerPassword => f.write_str("the password is not the owner password"),
            Self::UnknownFont(name) => write!(f, "the font {name} is not available"),
            Self::Font(e) => write!(f, "the font cannot be embedded: {e:?}"),
            Self::NoSuchTarget => f.write_str("no such annotation or page"),
            Self::NotEditable => f.write_str("this annotation can only be deleted"),
            Self::Write(e) => write!(f, "the change cannot be written: {e}"),
            Self::Forbidden => f.write_str("the document does not allow annotations"),
            Self::PagesForbidden => f.write_str("the document does not allow changing its pages"),
            Self::Changed => f.write_str("the file was changed on disk"),
            Self::Unchanged => f.write_str("there is nothing to change"),
            Self::Mismatch => f.write_str("the page cannot be edited safely"),
            Self::Printing => f.write_str("the document is being printed"),
            Self::Engine(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for EditError {}

/// Size and time of a file: whether it is still the one that was opened.
pub type Stamp = Option<(u64, SystemTime)>;

pub fn file_stamp(path: &Path) -> Stamp {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

/// A session read from a file, on its way to the worker.
#[derive(Debug)]
pub struct Loaded {
    pub stamp: Stamp,
    pub session: Box<EditSession>,
}

/// Reads a file for editing. Slow for a large file or a slow drive: not for the UI thread, and not
/// for the worker (it needs no engine).
pub fn load_file(path: &Path, password: Option<&str>) -> Result<Loaded, EditError> {
    let stamp = file_stamp(path);
    let bytes = std::fs::read(path).map_err(|e| EditError::Unreadable(e.to_string()))?;
    let session = Box::new(EditSession::load(bytes, password)?);
    Ok(Loaded { stamp, session })
}

/// The comments of a file read without an edit session (#13): the Comments pane shows them without
/// the memory editing takes. The keys are those a session of the same file gives (both come from
/// `scan`), so a change asked on a listed key is sent when the stamps agree.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listing {
    pub annots: Vec<Listed>,
    pub pages: usize,
    /// The form of the file has scripts the program does not run (#76).
    pub scripts: bool,
    /// The file the list was read from.
    pub stamp: Stamp,
}

/// Reads the comments of a file. Like [`load_file`] slow and not for the UI or the worker; the
/// document is dropped at once. A damaged file is listed too, read only.
pub fn list_file(path: &Path, password: Option<&str>) -> Result<Listing, EditError> {
    let stamp = file_stamp(path);
    let bytes = std::fs::read(path).map_err(|e| EditError::Unreadable(e.to_string()))?;
    let (doc, damaged) = read_document(&bytes, password)?;
    drop(bytes);
    let (pages, entries) = scan(&doc)?;
    let mut annots: Vec<Listed> = entries
        .iter()
        .filter_map(|(&key, entry)| entry.listed(key))
        .collect();
    if damaged {
        for listed in &mut annots {
            listed.access = Access::View;
        }
    }
    Ok(Listing {
        annots,
        pages: pages.len(),
        scripts: crate::pdf::form::has_scripts(&doc),
        stamp,
    })
}

/// The bytes of an embedded file of a document on disk (#100). Reading is not editing: it works
/// whatever the document allows.
pub fn extract_file(
    path: &Path,
    password: Option<&str>,
    stream: (u32, u16),
) -> Result<Vec<u8>, EditError> {
    let bytes = std::fs::read(path).map_err(|e| EditError::Unreadable(e.to_string()))?;
    let (doc, _) = read_document(&bytes, password)?;
    attach::extract(&doc, stream).ok_or(EditError::NoSuchTarget)
}

/// Parses a whole file; `true` = it is damaged (its cross-reference table had to be rebuilt, so an
/// update cannot point back to it).
fn read_document(bytes: &[u8], password: Option<&str>) -> Result<(Document, bool), EditError> {
    // Junk before the header shifts every offset of the file.
    if !bytes.starts_with(b"%PDF") {
        return Err(EditError::Unreadable("no PDF header at the start".into()));
    }
    let options = match password {
        Some(p) => LoadOptions::with_password(p),
        None => LoadOptions::default(),
    };
    let doc = Document::load_mem_with_options(bytes, options).map_err(|e| match e {
        lopdf::Error::InvalidPassword => EditError::WrongPassword,
        e => EditError::Unreadable(e.to_string()),
    })?;
    // The strings of an encrypted file may not be readable.
    if doc.is_encrypted() {
        return Err(EditError::Encrypted);
    }
    let damaged = doc.xref_start == 0 || doc.xref_recovery == Some(XrefRecovery::Reconstructed);
    Ok((doc, damaged))
}

/// What the UI learns when a document is ready for editing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EditInfo {
    pub annots: Vec<Listed>,
    pub certified: bool,
    /// The permissions allow inserting, turning and deleting pages (#16).
    pub pages_allowed: bool,
    /// The pages as they are.
    pub pages: PageState,
    /// The file the session was read from.
    pub stamp: Stamp,
    /// The outline as the session has it (#94).
    pub outline: Vec<OutlineNode>,
    /// The ranges of the page labels (#107); empty: the document has none.
    pub label_ranges: Vec<LabelRange>,
}

/// One annotation gets a new value, see [`EditSession::apply`].
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    /// `None` adds an annotation.
    pub key: Option<AnnotKey>,
    pub after: Option<Annot>,
}

/// An operation on the pages (#16). The pages are **view indexes** (the position as shown).
#[derive(Clone, Debug, PartialEq)]
pub enum PageOp {
    /// Turns the pages by `quarters` quarter turns clockwise (negative: anticlockwise).
    Rotate {
        pages: Vec<usize>,
        quarters: i32,
    },
    Delete {
        pages: Vec<usize>,
    },
    /// Moves the pages, as a block, to stand before page `to` (`to` = the count: at the end).
    Move {
        pages: Vec<usize>,
        to: usize,
    },
    /// Puts the page `k` of `set` where the page with the slot id `slot` is, for each target
    /// `(slot, k)` (#90): the order, the labels and the other pages stay, and it is one step of
    /// the history. A target whose page was deleted meanwhile is skipped; the pages are named by
    /// slot so that reordering while the pictures are made does no harm. The annotations of the
    /// old page stay with it (they go away with it) and so does its turn: the picture is the
    /// page as it was shown.
    Replace {
        targets: Vec<(PageId, usize)>,
        set: Arc<ImportSet>,
    },
    /// Gives pages a crop box (#104), named by slot: the part to keep as a rectangle of the page
    /// as shown (view points), or `None` for the whole media box. Pages that are gone and boxes
    /// that change nothing are skipped; at least one page has to change.
    SetBox(Vec<(PageId, Option<TextRect>)>),
    /// Puts marks on pages (#106), named by slot. With `replace` the marks of the same kinds
    /// those pages have are taken off first.
    Mark {
        marks: Vec<(PageId, Mark)>,
        replace: bool,
    },
    /// Takes the marks of these kinds (bits) off the pages; at least one page has to have one.
    Unmark {
        pages: Vec<PageId>,
        kinds: u8,
    },
    /// Puts the pages of `set` before page `at` (`at` = the count: at the end).
    Insert {
        set: Arc<ImportSet>,
        at: usize,
    },
    /// Puts a page with nothing on it before page `at`, as large as the page it follows as it is
    /// shown (the first page for `at` = 0).
    Blank {
        at: usize,
    },
    /// Names the pages as they are now with these ranges (#107); none (or plain numbers from 1)
    /// takes the labels away.
    SetLabels(Vec<LabelRange>),
    /// Goes to a state the session had (undo and redo).
    Set(PageState),
}

/// What a page operation did: applying `before` undoes it.
#[derive(Clone, Debug, PartialEq)]
pub struct PageChange {
    pub before: PageState,
    pub after: PageState,
}

/// The pages after an operation, for a UI that keeps state per page.
#[derive(Clone, Debug, PartialEq)]
pub struct Reorganised {
    pub change: PageChange,
    /// Width and height of every page as shown.
    pub sizes: Vec<(f32, f32)>,
    /// For each page now: the page it was before (view index) when its picture is still right,
    /// `None` when it is new or looks different.
    pub from: Vec<Option<usize>>,
    /// All annotations, with the view indexes they have now.
    pub annots: Vec<Listed>,
    /// The labels of the pages now (#80); the engine fills them in, the session does not know.
    pub labels: Vec<String>,
    /// The ranges of those labels (#107), for Number Pages.
    pub label_ranges: Vec<LabelRange>,
}

/// What is asked of the worker.
#[derive(Clone, Debug)]
pub enum EditOp {
    /// See [`EditSession::apply_pages`].
    Pages(PageOp),
    /// See [`EditSession::apply_group`]. `fonts` are the fonts of the new values (it may be the
    /// first use of one), `author` the one of new annotations (`Config::comment_author`, see
    /// [`EditSession::set_author`]). An annotation hidden before is shown again.
    Apply {
        changes: Vec<Change>,
        fonts: Vec<Font>,
        author: String,
    },
    /// See [`EditSession::hide`].
    Hide(Option<AnnotKey>),
    /// See [`EditSession::apply_info`] (#91).
    Info(InfoFields),
    /// See [`EditSession::apply_outline`] (#94).
    Outline(Vec<OutlineNode>),
    /// See [`EditSession::import`] (#102). `fonts` and `author` as in `Apply`; text boxes of a
    /// font that is not among them get `fallback`.
    Import {
        items: Vec<crate::pdf::xfdf::Item>,
        fonts: Vec<Font>,
        fallback: String,
        author: String,
    },
}

/// What a request did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edited {
    /// In the order of the changes; empty for [`EditOp::Hide`] and [`EditOp::Pages`].
    pub applied: Vec<Applied>,
    /// Set by a page operation.
    pub reorganised: Option<Box<Reorganised>>,
    /// The pages that look different now.
    pub pages: Vec<usize>,
    /// Author and time of the annotations the changes left.
    pub meta: Vec<(AnnotKey, Meta)>,
    /// Set by [`EditOp::Import`].
    pub imported: Option<Imported>,
    /// Set by [`EditOp::Info`].
    pub info: Option<Box<InfoChange>>,
    /// Set by [`EditOp::Outline`].
    pub outline: Option<Box<OutlineChange>>,
}

/// A password on its way from the worker to the thread that reads the file again; it is never
/// shown in a log.
#[derive(Clone, Default)]
pub struct Secret(pub String);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// The document with its changes: `base` followed by `tail` is the file to save.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// Opens the file when it is encrypted (a cleaned copy reads it again).
    pub password: Option<Secret>,
    /// A document that was never edited has no bytes here: its file (read by whoever needs it, on
    /// a thread of its own) and the stamp it had when it was opened.
    pub file: Option<(std::path::PathBuf, Stamp)>,
    pub base: Arc<Vec<u8>>,
    pub tail: Arc<Vec<u8>>,
}

impl Snapshot {
    /// The whole document as it is now. Reads the file of a document that was never edited, so
    /// never call it on the UI thread or the PDF worker.
    pub fn bytes(&self) -> Result<Vec<u8>, EditError> {
        if let Some((path, stamp)) = &self.file {
            if file_stamp(path) != *stamp {
                return Err(EditError::Changed);
            }
            return std::fs::read(path).map_err(|e| EditError::Unreadable(e.to_string()));
        }
        let mut bytes = Vec::with_capacity(self.base.len() + self.tail.len());
        bytes.extend_from_slice(&self.base);
        bytes.extend_from_slice(&self.tail);
        Ok(bytes)
    }
}

/// What writing an annotation needs to know of its page.
#[derive(Clone, Copy)]
struct PageRef {
    id: ObjectId,
    geometry: PageGeometry,
}

struct Page {
    id: ObjectId,
    geometry: PageGeometry,
    /// The whole page, which the crop box is a part of.
    media: UserRect,
    /// The entries of `/Annots` in the base.
    annots: Vec<Object>,
    /// The array is an object of its own.
    array: Option<ObjectId>,
}

impl Page {
    /// The page as shown when turned by `turn` degrees in addition to the file's `/Rotate` and
    /// cropped to `crop` (`None`: as the file has it).
    fn framed(&self, turn: u16, crop: Option<CropRect>) -> PageRef {
        PageRef {
            id: self.id,
            geometry: PageGeometry {
                visible: crop.map_or(self.geometry.visible, CropRect::rect),
                rotate: self.geometry.rotate.plus(turn),
            },
        }
    }
}

/// What came with the pages of one insertion.
struct Pool {
    slots: Vec<PageId>,
    objects: BTreeMap<ObjectId, Object>,
}

/// Where an annotation of the base is.
struct Slot {
    /// Index in `/Annots`.
    index: usize,
    /// `None`: the dictionary is written directly into the array.
    id: Option<ObjectId>,
    dict: Dictionary,
}

struct Entry {
    page: usize,
    /// `None` for an annotation made in this session.
    slot: Option<Slot>,
    /// The value in the base.
    original: Option<Annot>,
    current: Option<Annot>,
    access: Access,
    meta: Meta,
    /// `/NM`, set when the annotation is made.
    name: String,
    /// `/M`, set by every change (building the update again keeps it).
    modified: String,
    /// How far its page was turned (here) when the annotation was made: its values are positions
    /// on the page in that turn. 0 for those of the file. Editable while the page is still turned
    /// so.
    turn: u16,
    /// Likewise the crop box of its page when it was made (`None`: the file's): its positions
    /// count from the top left corner of that box. They are moved when it is listed or changed
    /// with another box in force, so it stays on the same content (#104).
    crop: Option<CropRect>,
}

impl Entry {
    /// What the update has to show: `None` = the annotation is not there.
    fn shown(&self, hidden: bool) -> Option<&Annot> {
        self.current.as_ref().filter(|_| !hidden)
    }

    /// `/M` is the time of the last change made in the session, unless it is as the file has it
    /// (then the file's dictionary is not written again).
    fn meta(&self) -> Meta {
        let mut meta = self.meta.clone();
        if !self.modified.is_empty() && self.current != self.original {
            meta.modified.clone_from(&self.modified);
        }
        meta
    }

    fn listed(&self, key: AnnotKey) -> Option<Listed> {
        Some(Listed {
            key,
            annot: self.current.clone()?,
            access: self.access,
            meta: self.meta(),
        })
    }

    /// The popup window of an annotation goes where the annotation goes.
    fn popup(&self) -> Option<ObjectId> {
        let dict = &self.slot.as_ref()?.dict;
        dict.get(b"Popup").ok()?.as_reference().ok()
    }
}

pub struct EditSession {
    inc: IncrementalDocument,
    base: Arc<Vec<u8>>,
    /// The pages by slot: those of the file, in the order of the file.
    pages: Vec<Page>,
    /// How many of them the file has.
    base_pages: usize,
    /// The dictionaries of the pages that were inserted (their slots follow those of the file).
    inserted: BTreeMap<PageId, Dictionary>,
    /// The objects that came with them; a set is written while one of its pages is shown.
    pools: Vec<Pool>,
    /// The highest object number taken by the file or by a set, so a number is never used twice.
    reserved: u32,
    /// The pages as shown (#16) and where each slot is in them.
    state: PageState,
    view: Vec<Option<usize>>,
    entries: BTreeMap<AnnotKey, Entry>,
    fonts: HashMap<String, Font>,
    hidden: Option<AnnotKey>,
    next_key: AnnotKey,
    certified: bool,
    /// `/T` of the annotations made from now on.
    author: String,
    /// The document information as the file has it, and as it is now (#91).
    base_info: InfoFields,
    info: InfoFields,
    /// The slot of a page that replaced another (#90) → the slot of the page of the file it
    /// stands for, so that it keeps the label.
    replaced: BTreeMap<PageId, PageId>,
    /// The outline as the file has it, and as it is now (#94).
    base_outline: Vec<OutlineNode>,
    outline: Vec<OutlineNode>,
    /// What the file has for each outline item by object: an item whose target did not change
    /// keeps its own `/Dest` / `/A`, an unchanged title its own bytes.
    base_items: HashMap<ObjectId, outline_io::BaseItem>,
}

impl fmt::Debug for EditSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "EditSession({} pages)", self.pages.len())
    }
}

/// The session is built on one thread and used on the worker.
const _: fn() = || {
    fn send<T: Send>() {}
    send::<EditSession>();
};

impl EditSession {
    /// Reads `bytes`, the whole file. `password` opens an encrypted one.
    pub fn load(bytes: Vec<u8>, password: Option<&str>) -> Result<Self, EditError> {
        let (doc, damaged) = read_document(&bytes, password)?;
        // An update points back to the table before it.
        if damaged {
            return Err(EditError::Damaged);
        }
        let certified = parse::certified_against_annotations(&doc);
        let base_info = info::read(&doc);
        let (pages, entries) = scan(&doc)?;
        let slot_of: HashMap<ObjectId, PageId> = pages
            .iter()
            .enumerate()
            .map(|(slot, p)| (p.id, slot))
            .collect();
        let (base_outline, base_items) = outline_io::read_with_base(&doc, &slot_of, pages.len());
        // New annotations are numbered after those of the file.
        let next_key = entries.keys().next_back().map_or(1, |key| key + 1);
        let base = Arc::new(bytes);
        let reserved = doc.max_id;
        let inc = IncrementalDocument::create_from(base.to_vec(), doc);
        let count = pages.len();
        Ok(Self {
            inc,
            base,
            base_pages: count,
            inserted: BTreeMap::new(),
            pools: Vec::new(),
            reserved,
            state: PageState::identity(count),
            view: (0..count).map(Some).collect(),
            pages,
            entries,
            fonts: HashMap::new(),
            hidden: None,
            next_key,
            certified,
            author: String::new(),
            info: base_info.clone(),
            base_info,
            replaced: BTreeMap::new(),
            outline: base_outline.clone(),
            base_outline,
            base_items,
        })
    }

    /// Changes the document information (#91). Applying `before` of the answer undoes it.
    pub fn apply_info(&mut self, new: &InfoFields) -> InfoChange {
        let after = new.cleaned();
        let before = std::mem::replace(&mut self.info, after.clone());
        InfoChange {
            base: self.base_info.clone(),
            before,
            after,
        }
    }

    /// The file as it was read.
    pub fn base(&self) -> Arc<Vec<u8>> {
        self.base.clone()
    }

    /// The pages the document has now.
    pub fn page_count(&self) -> usize {
        self.state.len()
    }

    /// The page structure now.
    pub fn page_state(&self) -> &PageState {
        &self.state
    }

    fn set_state(&mut self, state: PageState) {
        self.view = vec![None; self.pages.len()];
        for (at, &slot) in state.order.iter().enumerate() {
            self.view[slot] = Some(at);
        }
        self.state = state;
    }

    /// The position in the document of a page of the session, `None` when it was deleted.
    fn view_of(&self, slot: PageId) -> Option<usize> {
        self.view.get(slot).copied().flatten()
    }

    fn slot_at(&self, page: usize) -> Option<PageId> {
        self.state.order.get(page).copied()
    }

    /// The geometry of a page as shown: the file's, cropped and turned further.
    fn shown_geometry(&self, slot: PageId) -> PageGeometry {
        let crop = self.state.crop.get(&slot).copied();
        self.pages[slot]
            .framed(self.state.turn_of(slot), crop)
            .geometry
    }

    /// Width and height of a page as shown; must agree with the engine for the page to be edited.
    pub fn view_size(&self, page: usize) -> Option<(f32, f32)> {
        Some(self.shown_geometry(self.slot_at(page)?).view_size())
    }

    /// Width and height of every page as shown.
    pub fn view_sizes(&self) -> Vec<(f32, f32)> {
        (0..self.state.len())
            .filter_map(|page| self.view_size(page))
            .collect()
    }

    /// Whether the pages differ from those of the file.
    #[cfg(test)] // the UI compares with what was saved last (`editing.rs`)
    pub fn pages_changed(&self) -> bool {
        self.state != PageState::identity(self.base_pages)
    }

    /// Changes the pages: the operation is checked first and nothing happens when it is refused.
    /// Applying `before` of the answer undoes it.
    pub fn apply_pages(&mut self, op: &PageOp) -> Result<PageChange, EditError> {
        if let PageOp::SetBox(boxes) = op
            && self.cropped_state(boxes).is_none()
        {
            return Err(EditError::Unchanged);
        }
        if let PageOp::Unmark { pages, kinds } = op
            && self.unmarked_state(pages, *kinds).is_none()
        {
            return Err(EditError::Unchanged);
        }
        let next = match op {
            PageOp::Rotate { pages, quarters } => self.state.rotated(pages, *quarters),
            PageOp::Delete { pages } => self.state.deleted(pages),
            PageOp::Move { pages, to } => self.state.moved(pages, *to),
            PageOp::Insert { set, at } => self.inserted_state(set, *at),
            PageOp::Replace { targets, set } => self.replaced_state(targets, set),
            PageOp::Blank { at } => {
                let from = self.state.order.get(at.saturating_sub(1)).copied();
                let (width, height) = from
                    .and_then(|slot| self.view_size(self.view_of(slot)?))
                    .unwrap_or((595.0, 842.0));
                self.inserted_state(&ImportSet::blank(width, height), *at)
            }
            PageOp::SetLabels(ranges) => self.labelled_state(ranges),
            PageOp::SetBox(boxes) => self.cropped_state(boxes),
            PageOp::Mark { marks, replace } => self.marked_state(marks, *replace),
            PageOp::Unmark { pages, kinds } => self.unmarked_state(pages, *kinds),
            PageOp::Set(state) => self.is_valid(state).then(|| state.clone()),
        }
        .ok_or(EditError::NoSuchTarget)?;
        let before = std::mem::replace(&mut self.state, next.clone());
        self.set_state(next.clone());
        Ok(PageChange {
            before,
            after: next,
        })
    }

    /// The state of a [`PageOp::SetLabels`].
    fn labelled_state(&self, ranges: &[LabelRange]) -> Option<PageState> {
        if !labels::is_sane(ranges, self.state.len()) {
            return None;
        }
        let mut next = self.state.clone();
        next.labels = Some(Arc::new(LabelSet {
            order: self.state.order.clone(),
            ranges: if labels::is_plain(ranges) {
                Vec::new()
            } else {
                ranges.to_vec()
            },
        }));
        Some(next)
    }

    /// The state of a [`PageOp::Replace`]: the new pages take the places of the old ones.
    fn replaced_state(
        &mut self,
        targets: &[(PageId, usize)],
        set: &ImportSet,
    ) -> Option<PageState> {
        let shown = self.state.len();
        let target_of = |slot: PageId| targets.iter().find(|t| t.0 == slot).map(|t| t.1);
        // Nothing to do (every page is gone) or a page of the set that does not exist.
        if !targets.iter().any(|t| self.state.order.contains(&t.0))
            || targets.iter().any(|t| t.1 >= set.pages.len())
        {
            return None;
        }
        let mut next = self.inserted_state(set, shown)?;
        let fresh: Vec<PageId> = next.order.split_off(shown);
        for place in &mut next.order {
            if let Some(k) = target_of(*place) {
                let old = *place;
                *place = fresh[k];
                next.turn.remove(&old);
                next.crop.remove(&old);
                next.marks.remove(&old);
                next.stripped.remove(&old);
                // A page that stands for a page of the file has its label; a replaced
                // replacement stands for the same one.
                let origin = self.replaced.get(&old).copied().unwrap_or(old);
                self.replaced.insert(*place, origin);
            }
        }
        Some(next)
    }

    /// The state with the pages of `set` before page `at`; the set is taken into the session.
    fn inserted_state(&mut self, set: &ImportSet, at: usize) -> Option<PageState> {
        if at > self.state.len() || set.is_empty() {
            return None;
        }
        let offset = self.reserved;
        self.reserved += set.size;
        let mut slots = Vec::new();
        let mut objects = BTreeMap::new();
        for (&(number, generation), object) in &set.objects {
            objects.insert(
                (number + offset, generation),
                import::shifted(object.clone(), offset),
            );
        }
        // The annotations that came with the pages are numbered like those of a file (#72): the
        // walk reads them from a little document of the set's own objects.
        let mut reading = Document::new();
        reading.objects = std::mem::take(&mut objects);
        let mut scanner = Scanner::new(self.next_key);
        for page in &set.pages {
            let slot = self.pages.len();
            let dict = import::shifted_dict(page.dict.clone(), offset);
            let annots: Vec<Object> = dict
                .get(b"Annots")
                .ok()
                .and_then(|o| o.as_array().ok())
                .cloned()
                .unwrap_or_default();
            scanner.page(&reading, slot, page.geometry, &annots);
            let media = parse::media_box(&reading, &dict);
            self.pages.push(Page {
                id: (page.id.0 + offset, page.id.1),
                geometry: page.geometry,
                media,
                annots,
                array: None,
            });
            self.inserted.insert(slot, dict);
            slots.push(slot);
        }
        objects = std::mem::take(&mut reading.objects);
        self.next_key = scanner.next_key;
        self.entries.extend(scanner.finish());
        let mut next = self.state.clone();
        next.order.splice(at..at, slots.iter().copied());
        self.pools.push(Pool { slots, objects });
        Some(next)
    }

    /// Whether `state` names pages of this session only, each once.
    fn is_valid(&self, state: &PageState) -> bool {
        let mut seen = HashSet::new();
        !state.order.is_empty()
            && state
                .order
                .iter()
                .all(|&slot| slot < self.pages.len() && seen.insert(slot))
            && state
                .turn
                .iter()
                .all(|(slot, turn)| seen.contains(slot) && matches!(turn, 90 | 180 | 270))
            && state.crop.keys().all(|slot| seen.contains(slot))
            && state.marks.keys().all(|slot| seen.contains(slot))
            && state.stripped.keys().all(|slot| seen.contains(slot))
            && state.labels.as_ref().is_none_or(|set| {
                set.order.iter().all(|&slot| slot < self.pages.len())
                    && labels::is_sane(&set.ranges, set.order.len())
            })
    }

    /// What the UI needs after the pages changed from `before`.
    pub fn reorganised(&self, change: PageChange) -> Reorganised {
        Reorganised {
            sizes: self.view_sizes(),
            from: change.after.same_pictures(&change.before),
            annots: self.annotations(),
            labels: Vec::new(),
            label_ranges: self.label_ranges(),
            change,
        }
    }

    /// The document is certified against new annotations: warn the user.
    pub fn certified(&self) -> bool {
        self.certified
    }

    /// The annotations the document has now, on the pages as shown. Those of a page that is turned
    /// (here) can only be looked at: their positions are those of the file's page.
    pub fn annotations(&self) -> Vec<Listed> {
        self.entries
            .iter()
            .filter_map(|(&key, e)| {
                let page = self.view_of(e.page)?;
                let mut listed = e.listed(key)?;
                listed.annot.set_page(page);
                let (dx, dy) = self.crop_shift(e);
                listed.annot.translate(dx, dy);
                if matches!(listed.annot, Annot::Field(_)) {
                    // A field is only filled, its place is never written: it is shown where the
                    // turned page has it (#77).
                    listed.annot = self.field_shown(e, listed.annot);
                } else if self.state.turn_of(e.page) != e.turn {
                    listed.access = Access::View;
                }
                Some(listed)
            })
            .collect()
    }

    /// A field of the file where the page as shown has it: its `/Rect` in the geometry of the page
    /// turned in this session (an entry keeps the place on the page of the file).
    fn field_shown(&self, entry: &Entry, annot: Annot) -> Annot {
        let Annot::Field(mut field) = annot else {
            return annot;
        };
        let rect = entry
            .slot
            .as_ref()
            .and_then(|s| s.dict.get(b"Rect").ok())
            .and_then(|o| parse::rectangle(self.inc.get_prev_documents(), o));
        if let Some(rect) = rect {
            field.rect = self.shown_geometry(entry.page).rect_to_view(rect);
        }
        Annot::Field(field)
    }

    /// Who made an annotation and when it was changed last, as the update writes it.
    pub fn meta_of(&self, key: AnnotKey) -> Option<Meta> {
        Some(self.entries.get(&key)?.meta())
    }

    /// Who makes the annotations added from now on (empty: nobody is named). Annotations of the
    /// file and those made before keep their author.
    pub fn set_author(&mut self, author: &str) {
        author.clone_into(&mut self.author);
    }

    /// Makes a font available to the annotations that name it.
    pub fn add_font(&mut self, font: Font) {
        self.fonts.insert(font.name().to_owned(), font);
    }

    /// Whether anything differs from the base.
    #[cfg(test)] // the UI compares with what was saved last (`editing.rs`)
    pub fn is_dirty(&self) -> bool {
        self.pages_changed()
            || self.info != self.base_info
            || self.outline != self.base_outline
            || self.entries.values().any(|e| e.current != e.original)
    }

    /// Leaves one annotation out of the updates (its text is being edited on screen), or none.
    /// Returns the one that was left out before.
    pub fn hide(&mut self, key: Option<AnnotKey>) -> Option<AnnotKey> {
        std::mem::replace(&mut self.hidden, key)
    }

    /// The page of an annotation (as shown), `None` when its page was deleted.
    pub fn page_of(&self, key: AnnotKey) -> Option<usize> {
        self.view_of(self.entries.get(&key)?.page)
    }

    /// How many entries `/Annots` of a page (as shown) has with the current changes.
    pub fn annot_count(&self, page: usize) -> usize {
        self.slot_at(page)
            .and_then(|slot| self.annots_of(slot, &BTreeMap::new()))
            .map_or(0, |(list, _)| list.len())
    }

    /// Gives the annotation `key` the value `after` (`None` = there is none). Without a key a new
    /// annotation is added.
    pub fn apply(
        &mut self,
        key: Option<AnnotKey>,
        after: Option<Annot>,
    ) -> Result<Applied, EditError> {
        let (key, entry) = match key {
            Some(key) => (
                key,
                Some(self.entries.get(&key).ok_or(EditError::NoSuchTarget)?),
            ),
            None => (self.next_key, None),
        };
        let original = entry.and_then(|e| e.original.clone());
        let mut after = after;
        // The UI names the pages as shown, the session its slots: an annotation stays on its page
        // (a stale page of an old value is ignored), a new one goes to the page it names.
        let slot = match (entry, after.as_ref()) {
            (Some(entry), _) => entry.page,
            (None, Some(annot)) => self.slot_at(annot.page()).ok_or(EditError::NoSuchTarget)?,
            (None, None) => return Err(EditError::NoSuchTarget),
        };
        if self.view_of(slot).is_none() {
            return Err(EditError::NoSuchTarget);
        }
        if let Some(annot) = after.as_mut() {
            annot.set_page(slot);
        }
        // The values of the entry count from the corner of the box it was made in (#104).
        let shift = entry.map_or((0.0, 0.0), |e| self.crop_shift(e));
        if let (Some(annot), Some(entry)) = (after.as_mut(), entry) {
            crop::unshift(annot, shift, [entry.current.as_ref(), original.as_ref()]);
        }
        // The UI knows a field where the shown page has it (#77, also an undo from before a turn);
        // the entry keeps the place of the file.
        if let (Some(Annot::Field(now)), Some(Annot::Field(have))) =
            (after.as_mut(), entry.and_then(|e| e.current.as_ref()))
        {
            now.rect = have.rect;
        }
        // The positions of an annotation are those of its page as it was turned when it was made:
        // on a page turned otherwise it can only be looked at. (An undo meets the page as it was
        // when the step was made.)
        // (A field is no such annotation: its place is never written.)
        if entry.is_some_and(|e| self.state.turn_of(slot) != e.turn)
            && !matches!(original, Some(Annot::Field(_)))
            && entry.is_none_or(|e| e.current.as_ref() != after.as_ref())
        {
            return Err(EditError::NotEditable);
        }
        // Not even deleted. (Asking for what it is already changes nothing.)
        if entry.is_some_and(|e| e.access == Access::View) && after != original {
            return Err(EditError::NotEditable);
        }
        // A form field is filled, never deleted.
        if after.is_none() && matches!(original, Some(Annot::Field(_))) {
            return Err(EditError::NotEditable);
        }
        // Going back to the base needs no font and changes nothing.
        if let Some(annot) = after.as_mut().filter(|a| original.as_ref() != Some(*a)) {
            let page = annot.page();
            if page >= self.pages.len() || entry.is_some_and(|e| e.page != page) {
                return Err(EditError::NoSuchTarget);
            }
            // Only the comment changes: the look of the file stays as it is.
            let comment_only = original.as_ref().is_some_and(|o| o.same_look(annot));
            let allowed = match entry.map(|e| e.access) {
                None | Some(Access::Full) => true,
                Some(Access::Comment) => comment_only,
                Some(Access::Delete | Access::View) => false,
            };
            // One kind does not become another one.
            let same_kind = original
                .as_ref()
                .is_none_or(|o| std::mem::discriminant(o) == std::mem::discriminant(&*annot));
            // A field keeps its place and kind: only its value changes.
            let field_ok = match (&*annot, original.as_ref()) {
                (Annot::Field(now), Some(Annot::Field(was))) => now.same_widget(was),
                (Annot::Field(_), _) => false,
                _ => true,
            };
            if !allowed || !same_kind || !field_ok {
                return Err(EditError::NotEditable);
            }
            match annot {
                Annot::Text(note) => {
                    let font = self
                        .fonts
                        .get(&note.font)
                        .ok_or_else(|| EditError::UnknownFont(note.font.clone()))?;
                    let lines = font.layout(&note.text, note.size, note.text_width()).len();
                    note.rect = note.grown_to(lines, font.line_height(note.size));
                }
                // Nothing to draw.
                Annot::Markup(markup)
                    if markup.quads.is_empty()
                        || markup.quads.iter().any(|q| q.rect.is_empty()) =>
                {
                    return Err(EditError::NoSuchTarget);
                }
                Annot::Note(note) if note.rect.is_empty() => return Err(EditError::NoSuchTarget),
                Annot::Shape(shape) if shape.is_empty() => return Err(EditError::NoSuchTarget),
                // A kept appearance is one the file has: a new stamp has to name it.
                Annot::Stamp(stamp)
                    if stamp.rect.is_empty()
                        || matches!(stamp.look, StampLook::Kept(id)
                            if entry.is_none() && !self.has_form(id)) =>
                {
                    return Err(EditError::NoSuchTarget);
                }
                Annot::Stamp(stamp) => {
                    if let StampLook::Text { font, .. } = &stamp.look
                        && !self.fonts.contains_key(font)
                    {
                        return Err(EditError::UnknownFont(font.clone()));
                    }
                }
                Annot::Attachment(file)
                    if file.rect.is_empty()
                        || matches!(file.file, AttachedFile::Kept { stream, .. }
                            if entry.is_none() && !self.has_file(stream)) =>
                {
                    return Err(EditError::NoSuchTarget);
                }
                Annot::Attachment(_) => {}
                Annot::Markup(_) | Annot::Note(_) | Annot::Shape(_) => {}
                Annot::Field(field) => {
                    if !field_value_fits(field) {
                        return Err(EditError::NotEditable);
                    }
                    let needs_font =
                        form_ap::is_drawn(field) && !form_ap::drawn_text(field).is_empty();
                    if needs_font && !self.fonts.contains_key(&field.font) {
                        return Err(EditError::UnknownFont(field.font.clone()));
                    }
                }
                // Never drawn by us.
                Annot::Other(_) if !comment_only => return Err(EditError::NotEditable),
                Annot::Other(_) => {}
                Annot::Link(link) => {
                    if link.rect.is_empty() {
                        return Err(EditError::NoSuchTarget);
                    }
                    match link.target {
                        LinkDest::At { slot, y } => {
                            let view = self.settle_at(slot, y)?;
                            link.target = LinkDest::Page { slot, view };
                        }
                        LinkDest::Page { slot, .. } if slot >= self.pages.len() => {
                            return Err(EditError::NoSuchTarget);
                        }
                        _ => {}
                    }
                }
            }
        }
        let now = SystemTime::now();
        let turn = self.state.turn_of(slot);
        let crop = self.state.crop.get(&slot).copied();
        let before = match self.entries.get_mut(&key) {
            Some(entry) => {
                entry.modified = pdf_date(now);
                std::mem::replace(&mut entry.current, after.clone())
            }
            None => {
                let page = after.as_ref().ok_or(EditError::NoSuchTarget)?.page();
                let nanos = now
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos();
                self.entries.insert(
                    key,
                    Entry {
                        page,
                        slot: None,
                        original: None,
                        current: after.clone(),
                        access: Access::Full,
                        meta: Meta {
                            author: self.author.clone(),
                            parent: match after.as_ref() {
                                Some(Annot::Note(note)) => {
                                    note.parent.filter(|p| self.entries.contains_key(p))
                                }
                                _ => None,
                            },
                            ..Meta::default()
                        },
                        name: format!("mm-{nanos:x}-{key}"),
                        modified: pdf_date(now),
                        turn,
                        crop,
                    },
                );
                self.next_key += 1;
                None
            }
        };
        // Back to the page as shown.
        let page = self.view_of(slot).unwrap_or(slot);
        let shown = |annot: Option<Annot>| {
            annot.map(|mut a| {
                a.set_page(page);
                if let Some(e) = self.entries.get(&key) {
                    let (dx, dy) = self.crop_shift(e);
                    a.translate(dx, dy);
                }
                match self.entries.get(&key) {
                    Some(e) => self.field_shown(e, a),
                    None => a,
                }
            })
        };
        Ok(Applied {
            key,
            before: shown(before),
            after: shown(after),
        })
    }

    /// Whether the file has this object and it is a stream (an appearance to share).
    fn has_form(&self, id: Option<(u32, u16)>) -> bool {
        id.is_some_and(|id| {
            let found = self.inc.get_prev_documents().get_object(id);
            found.and_then(Object::as_stream).is_ok()
        })
    }

    /// Whether the file has this embedded file (a copy shares it).
    fn has_file(&self, id: (u32, u16)) -> bool {
        let doc = self.inc.get_prev_documents();
        doc.get_object(id).is_ok_and(|o| o.as_stream().is_ok())
    }

    /// Several changes as one: all of them, or none when one is refused. An annotation may be
    /// named only once.
    pub fn apply_group(&mut self, changes: &[Change]) -> Result<Vec<Applied>, EditError> {
        let mut named = HashSet::new();
        if !changes
            .iter()
            .filter_map(|c| c.key)
            .all(|k| named.insert(k))
        {
            return Err(EditError::NoSuchTarget);
        }
        let mut applied = Vec::with_capacity(changes.len());
        for change in changes {
            match self.apply(change.key, change.after.clone()) {
                Ok(done) => applied.push(done),
                Err(error) => {
                    self.revert(&applied);
                    return Err(error);
                }
            }
        }
        Ok(applied)
    }

    /// Takes changes back, the last one first.
    pub fn revert(&mut self, applied: &[Applied]) {
        for done in applied.iter().rev() {
            // Going back to a value the session had cannot fail.
            let _ = self.apply(Some(done.key), done.before.clone());
        }
    }

    /// The new `/Annots` of a page and whether it differs from the base. `ids` are the objects of
    /// the annotations that are written in the update.
    fn annots_of(
        &self,
        page: usize,
        ids: &BTreeMap<AnnotKey, ObjectId>,
    ) -> Option<(Vec<Object>, bool)> {
        let base = &self.pages.get(page)?.annots;
        let here = || self.entries.iter().filter(|(_, e)| e.page == page);
        let mut removed = HashSet::new();
        let mut popups = HashSet::new();
        let mut replaced = BTreeMap::new();
        let mut promoted = false;
        for (&key, entry) in here() {
            let Some(slot) = &entry.slot else {
                continue;
            };
            if entry.shown(self.hidden == Some(key)).is_none() {
                removed.insert(slot.index);
                popups.extend(entry.popup());
            } else if slot.id.is_none() && entry.current != entry.original {
                // A changed dictionary inside the array becomes an object of its own.
                promoted = true;
                if let Some(&id) = ids.get(&key) {
                    replaced.insert(slot.index, id);
                }
            }
        }
        let mut changed = !removed.is_empty() || promoted;
        let mut list: Vec<Object> = base
            .iter()
            .enumerate()
            .filter(|(index, object)| {
                !removed.contains(index)
                    && !object.as_reference().is_ok_and(|id| popups.contains(&id))
            })
            .map(|(index, object)| match replaced.get(&index) {
                Some(&id) => Object::Reference(id),
                None => object.clone(),
            })
            .collect();
        for (&key, entry) in here() {
            if entry.slot.is_none() && entry.shown(self.hidden == Some(key)).is_some() {
                changed = true;
                let id = ids.get(&key).copied().unwrap_or_default();
                list.push(Object::Reference(id));
            }
        }
        Some((list, changed))
    }

    /// The dictionary of a page of the file, to be rewritten in the update.
    fn page_dict<'a>(
        &self,
        dicts: &'a mut BTreeMap<PageId, Dictionary>,
        slot: PageId,
    ) -> Result<&'a mut Dictionary, EditError> {
        use std::collections::btree_map::Entry as Map;
        match dicts.entry(slot) {
            Map::Occupied(found) => Ok(found.into_mut()),
            Map::Vacant(empty) if slot >= self.base_pages => {
                let dict = self.inserted.get(&slot).ok_or(EditError::NoSuchTarget)?;
                Ok(empty.insert(dict.clone()))
            }
            Map::Vacant(empty) => {
                let dict = self
                    .inc
                    .get_prev_documents()
                    .get_dictionary(self.pages[slot].id)
                    .map_err(|e| EditError::Write(e.to_string()))?;
                Ok(empty.insert(dict.clone()))
            }
        }
    }

    /// Builds the update that turns the base into the current state.
    pub fn tail(&mut self) -> Result<Tail, EditError> {
        // The annotations that are written: new ones and changed ones, on pages that are there.
        let written: Vec<AnnotKey> = self
            .entries
            .iter()
            .filter(|&(&key, e)| {
                let shown = e.shown(self.hidden == Some(key));
                shown.is_some() && e.current != e.original && self.view_of(e.page).is_some()
            })
            .map(|(&key, _)| key)
            .collect();
        let touched: Vec<PageId> = self
            .state
            .order
            .iter()
            .copied()
            .filter(|&slot| {
                self.annots_of(slot, &BTreeMap::new())
                    .is_some_and(|(_, changed)| changed)
            })
            .collect();
        // The pages differ from the file: another set or order needs a new tree, a turn only the
        // page.
        let rebuilt_tree = !self.state.order.iter().copied().eq(0..self.base_pages);
        let info_changed = self.info != self.base_info;
        // A bookmark of a page that was deleted or replaced needs the outline written again.
        let outline_changed = self.outline != self.base_outline || {
            let mut slots = Vec::new();
            outline::slots(&self.outline, &mut slots);
            // A destination that names its page by number names another page once they move.
            let numbered = self.base_items.values().any(|b| b.numbered);
            rebuilt_tree && (numbered || slots.iter().any(|&s| self.view_of(s).is_none()))
        };
        if written.is_empty()
            && touched.is_empty()
            && !rebuilt_tree
            && self.state.turn.is_empty()
            && self.state.crop.is_empty()
            && !info_changed
            && !outline_changed
            && self.state.labels.is_none()
            && self.state.marks.is_empty()
            && self.state.stripped.is_empty()
        {
            return Ok(Tail::default());
        }

        let mut update = Document::new_from_prev(self.inc.get_prev_documents());
        // The numbers of the inserted pages are taken; what is made now comes after them.
        update.max_id = update.max_id.max(self.reserved);
        // A hybrid file's extra table belongs to its own section only.
        update.trailer.remove(b"XRefStm");
        // What the inserted pages need (a set whose pages are all away is not written). First: a
        // comment of theirs that was changed is written over its object from here on.
        for pool in &self.pools {
            if pool.slots.iter().any(|&slot| self.view_of(slot).is_some()) {
                for (&id, object) in &pool.objects {
                    update.set_object(id, object.clone());
                }
            }
        }
        let fonts = self.embed_fonts(&mut update, &written)?;
        let mut ids = BTreeMap::new();
        let mut images = stamp_ap::Images::new();
        let mut files = attach::Files::new();
        // The field nodes a widget's `/V` is written to.
        let mut nodes: BTreeMap<ObjectId, Dictionary> = BTreeMap::new();
        for &key in &written {
            let entry = &self.entries[&key];
            let id = match entry.slot.as_ref().and_then(|s| s.id) {
                Some(id) => id,
                None => update.new_object_id(),
            };
            ids.insert(key, id);
        }
        for &key in &written {
            let entry = &self.entries[&key];
            let annot = entry.current.as_ref().ok_or(EditError::NoSuchTarget)?;
            let page = &self.pages[entry.page].framed(entry.turn, entry.crop);
            // Compared with the base: the update is built against it.
            let redraw = entry.original.as_ref().is_none_or(|o| !o.same_look(annot));
            let dict = match annot {
                Annot::Field(field) => {
                    self.field_dictionary(&mut update, entry, field, &fonts, &mut nodes)?
                }
                Annot::Text(note) => {
                    let font = &self.fonts[&note.font];
                    let rotate = page.geometry.rotate;
                    let ap = appearance(&mut update, note, font, &fonts[&note.font], rotate);
                    dictionary_of(entry, note, page, ap)
                }
                _ if !redraw => comment_dictionary(entry, page, annot.comment()),
                Annot::Markup(markup) => {
                    let rect = markup::markup_rect(page.geometry, &markup.quads);
                    let ap = markup::markup_appearance(&mut update, markup, page.geometry, rect);
                    markup_dictionary(entry, markup, page, ap, rect)
                }
                Annot::Note(note) => {
                    // A reply is not drawn (readers list it); its parent is named by object.
                    let parent = entry
                        .meta
                        .parent
                        .filter(|_| entry.slot.is_none())
                        .and_then(|p| {
                            ids.get(&p)
                                .copied()
                                .or_else(|| self.entries.get(&p)?.slot.as_ref()?.id)
                        });
                    let ap = if parent.is_some() {
                        markup::empty_appearance(&mut update)
                    } else {
                        markup::note_appearance(&mut update, note)
                    };
                    note_dictionary(entry, note, page, ap, parent)
                }
                Annot::Shape(shape) => {
                    let rect = shape_ap::rect(page.geometry, shape);
                    let ap = shape_ap::appearance(&mut update, shape, page.geometry, rect);
                    shape_dictionary(entry, shape, page, ap, rect)
                }
                Annot::Stamp(stamp) => {
                    let rect = page.geometry.rect_to_user(stamp.rect);
                    let font = match &stamp.look {
                        StampLook::Text { font, .. } => Some((&self.fonts[font], &fonts[font])),
                        _ => None,
                    };
                    let ap =
                        stamp_ap::appearance(&mut update, stamp, page.geometry, font, &mut images);
                    stamp_dictionary(entry, stamp, page, ap, rect)
                }
                Annot::Attachment(file) => {
                    attachment_dictionary(&mut update, entry, file, page, &mut files)
                }
                // `apply` lets only its comment change.
                Annot::Other(_) => return Err(EditError::NotEditable),
                Annot::Link(link) => self.link_dictionary(entry, link, page),
            };
            update.set_object(ids[&key], dict);
        }
        for (id, node) in nodes {
            update.set_object(id, node);
        }

        // The page dictionaries that change, by slot.
        let mut dicts: BTreeMap<PageId, Dictionary> = BTreeMap::new();
        for slot in touched {
            let (list, _) = self.annots_of(slot, &ids).ok_or(EditError::NoSuchTarget)?;
            match self.pages[slot].array {
                Some(array) => update.set_object(array, Object::Array(list)),
                None => {
                    self.page_dict(&mut dicts, slot)?.set("Annots", list);
                }
            }
        }
        if rebuilt_tree {
            self.write_tree(&mut update, &mut dicts)?;
        }
        let layers = self.write_marks(&mut update, &mut dicts)?;
        let relabelled = rebuilt_tree || self.state.labels.is_some();
        if relabelled || outline_changed || !layers.is_empty() {
            self.write_catalog(&mut update, relabelled, outline_changed, &layers);
        }
        for (&slot, &turn) in &self.state.turn {
            let degrees = self.pages[slot].geometry.rotate.plus(turn).degrees();
            self.page_dict(&mut dicts, slot)?.set("Rotate", degrees);
        }
        for (&slot, &crop) in &self.state.crop {
            self.page_dict(&mut dicts, slot)?
                .set("CropBox", crop.object());
        }
        for (slot, dict) in dicts {
            update.set_object(self.pages[slot].id, dict);
        }
        if info_changed {
            info::write(&mut update, self.inc.get_prev_documents(), &self.info);
        }

        self.inc.new_document = update;
        let mut out = SkipWriter {
            skip: self.base.len(),
            out: Vec::new(),
        };
        self.inc
            .save_to(&mut out)
            .map_err(|e| EditError::Write(e.to_string()))?;
        Ok(Tail {
            bytes: out.out,
            ids,
        })
    }

    /// Writes the page tree for the pages as they are now: the root takes every page as its child
    /// (same object, so the catalog stays), a page that hung from another node gets what it
    /// inherited from the nodes it leaves.
    fn write_tree(
        &self,
        update: &mut Document,
        dicts: &mut BTreeMap<PageId, Dictionary>,
    ) -> Result<(), EditError> {
        let prev = self.inc.get_prev_documents();
        fn damaged<E>(_: E) -> EditError {
            EditError::Unreadable("the page tree cannot be read".into())
        }
        let root = tree_root(prev).ok_or_else(|| damaged(()))?;
        let mut kids = Vec::with_capacity(self.state.order.len());
        for &slot in &self.state.order {
            let id = self.pages[slot].id;
            kids.push(Object::Reference(id));
            if slot >= self.base_pages {
                self.page_dict(dicts, slot)?.set("Parent", root);
                continue;
            }
            let old = prev.get_dictionary(id).map_err(damaged)?;
            if old.get(b"Parent").and_then(Object::as_reference).ok() == Some(root) {
                continue;
            }
            let dict = self.page_dict(dicts, slot)?;
            for key in [&b"Resources"[..], b"MediaBox", b"CropBox", b"Rotate"] {
                if !dict.has(key)
                    && let Some(value) = inherited_raw(prev, old, key)
                {
                    dict.set(key, value);
                }
            }
            dict.set("Parent", root);
        }
        let mut dict = prev.get_dictionary(root).map_err(damaged)?.clone();
        dict.set("Kids", kids);
        dict.set("Count", self.state.order.len() as i64);
        update.set_object(root, dict);
        Ok(())
    }

    /// Writes the catalog once with what changed in it: the page labels of a new page order,
    /// the outline (#94).
    fn write_catalog(
        &self,
        update: &mut Document,
        labels: bool,
        outline: bool,
        layers: &[ObjectId],
    ) {
        let prev = self.inc.get_prev_documents();
        let Some(root) = prev
            .trailer
            .get(b"Root")
            .ok()
            .and_then(|root| root.as_reference().ok())
        else {
            return;
        };
        let Ok(mut catalog) = prev.get_dictionary(root).cloned() else {
            return;
        };
        if labels {
            self.write_labels(&mut catalog);
        }
        marks::add_layers(prev, &mut catalog, layers);
        if outline {
            let page_ref = |slot: PageId| self.slot_shown(slot).map(|s| self.pages[s].id);
            let unchanged = |slot: PageId| self.view_of(slot).is_some();
            let same_place = |slot: PageId| self.view_of(slot) == Some(slot);
            let pages = outline_io::Pages {
                page_ref: &page_ref,
                unchanged: &unchanged,
                same_place: &same_place,
            };
            outline_io::write(
                update,
                prev,
                &self.outline,
                &self.base_items,
                &pages,
                &mut catalog,
            );
        }
        update.set_object(root, catalog);
    }

    /// Writes the page labels for the pages as they are now (#71): every page keeps the label it
    /// had (the one the user gave it, #107, else the file's), a page that is new since then
    /// continues the one before it. A file without labels stays without; a tree that cannot be
    /// read is dropped (labels that are wrong are worse than none).
    fn write_labels(&self, catalog: &mut Dictionary) {
        match self.ranges_now() {
            Ok(None) => {}
            Ok(Some(ranges)) if !ranges.is_empty() => {
                catalog.set("PageLabels", labels::write(&ranges));
            }
            _ => {
                catalog.remove(b"PageLabels");
            }
        }
    }

    /// The ranges of the page labels for the pages as they are now: `Ok(None)` when the document
    /// never had any, an empty list when the user took them away.
    fn ranges_now(&self) -> Result<Option<Vec<LabelRange>>, ()> {
        // A page that replaced another stands for it.
        let origin = |slot: PageId| self.replaced.get(&slot).copied().unwrap_or(slot);
        let (old, order): (_, Vec<Option<usize>>) = match &self.state.labels {
            Some(set) if set.ranges.is_empty() => return Ok(Some(Vec::new())),
            Some(set) => {
                let at: HashMap<PageId, usize> = set
                    .order
                    .iter()
                    .enumerate()
                    .map(|(at, &slot)| (origin(slot), at))
                    .collect();
                let order = self.state.order.iter();
                let order = order.map(|&slot| at.get(&origin(slot)).copied());
                (set.ranges.clone(), order.collect())
            }
            None => {
                let Some(old) = labels::read(self.inc.get_prev_documents())? else {
                    return Ok(None);
                };
                let order = self.state.order.iter();
                let order = order.map(|&slot| Some(origin(slot)).filter(|&s| s < self.base_pages));
                (old, order.collect())
            }
        };
        Ok(Some(labels::relabel(&old, &order)))
    }

    /// The ranges of the labels now (#107), for Number Pages.
    pub fn label_ranges(&self) -> Vec<LabelRange> {
        self.ranges_now().ok().flatten().unwrap_or_default()
    }

    /// One subset per font, shared by the annotations that use it.
    fn embed_fonts(
        &self,
        update: &mut Document,
        written: &[AnnotKey],
    ) -> Result<HashMap<String, EmbeddedFont>, EditError> {
        let mut uses: BTreeMap<&str, FontUse> = BTreeMap::new();
        for key in written {
            if let Some(Annot::Field(field)) = &self.entries[key].current
                && form_ap::is_drawn(field)
            {
                let font = self
                    .fonts
                    .get(&field.font)
                    .ok_or_else(|| EditError::UnknownFont(field.font.clone()))?;
                uses.entry(&field.font)
                    .or_insert_with(|| FontUse::new(font))
                    .add(&form_ap::drawn_text(field));
                continue;
            }
            if let Some(Annot::Stamp(stamp)) = &self.entries[key].current
                && let StampLook::Text {
                    font: name,
                    label,
                    line,
                    ..
                } = &stamp.look
            {
                let font = self
                    .fonts
                    .get(name)
                    .ok_or_else(|| EditError::UnknownFont(name.clone()))?;
                let used = uses.entry(name).or_insert_with(|| FontUse::new(font));
                used.add(label);
                used.add(line);
                continue;
            }
            let Some(Annot::Text(note)) = &self.entries[key].current else {
                continue;
            };
            let font = self
                .fonts
                .get(&note.font)
                .ok_or_else(|| EditError::UnknownFont(note.font.clone()))?;
            uses.entry(&note.font)
                .or_insert_with(|| FontUse::new(font))
                .add(&note.text);
        }
        uses.into_iter()
            .map(|(name, used)| {
                let embedded = used.embed(update).map_err(EditError::Font)?;
                Ok((name.to_owned(), embedded))
            })
            .collect()
    }
}

/// Whether the value of a field is one the field can hold.
fn field_value_fits(field: &crate::pdf::annot::Field) -> bool {
    use crate::pdf::annot::FieldKind;
    match &field.kind {
        FieldKind::Text { max_len, .. } => {
            max_len.is_none_or(|max| field.value.chars().count() <= max)
        }
        FieldKind::Combo { choices, editable } => {
            *editable || field.value.is_empty() || choices.iter().any(|c| c.export == field.value)
        }
        FieldKind::List {
            choices,
            multi: true,
        } => {
            field.selected.windows(2).all(|w| w[0] < w[1])
                && field.selected.iter().all(|&i| i < choices.len())
        }
        FieldKind::List { choices, .. } => {
            field.selected.is_empty()
                && (field.value.is_empty() || choices.iter().any(|c| c.export == field.value))
        }
        FieldKind::Check { .. } | FieldKind::Radio { .. } => true,
    }
}

#[cfg(test)]
#[path = "edit_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "edit_info_tests.rs"]
mod info_tests;

#[cfg(test)]
#[path = "edit_crop_tests.rs"]
mod crop_tests;
#[cfg(test)]
#[path = "edit_page_tests.rs"]
mod page_tests;

#[cfg(test)]
#[path = "edit_insert_tests.rs"]
mod insert_tests;

#[cfg(test)]
#[path = "edit_copy_tests.rs"]
mod copy_tests;

#[cfg(test)]
#[path = "edit_scanpage_tests.rs"]
mod scanpage_tests;

#[cfg(test)]
#[path = "edit_clean_tests.rs"]
mod clean_tests;

#[cfg(test)]
#[path = "edit_security_tests.rs"]
mod security_tests;

#[cfg(test)]
#[path = "edit_recovery_tests.rs"]
mod recovery_tests;

#[cfg(test)]
#[path = "edit_form_tests.rs"]
mod form_tests;

#[cfg(test)]
#[path = "edit_label_tests.rs"]
pub(crate) mod label_tests;

#[cfg(test)]
#[path = "edit_list_tests.rs"]
mod list_tests;

#[cfg(test)]
#[path = "edit_outline_tests.rs"]
mod outline_tests;

#[cfg(test)]
#[path = "edit_link_tests.rs"]
mod link_tests;
#[cfg(test)]
#[path = "edit_split_tests.rs"]
mod split_tests;

#[cfg(test)]
#[path = "edit_marks_tests.rs"]
mod marks_tests;
