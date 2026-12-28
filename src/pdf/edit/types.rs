//! The data types and the file-level functions of the edit session (moved out of `edit.rs`, #171).
use super::*;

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
    /// `/Subj` set for the annotations made in the session (empty: the name of their kind).
    pub subject: String,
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
    /// Appended to the base, the update would leave protected text of the file unencrypted.
    pub text_readable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditError {
    /// The file cannot be read well enough to be changed.
    Unreadable(String),
    /// The file is damaged: its cross-reference table had to be rebuilt.
    Damaged,
    /// The file is encrypted and could not be decrypted.
    Encrypted,
    /// Other programs would decrypt the file with another key, or although this one takes it for a plain one: what
    /// is added would be garbled there.
    Undecrypted,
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
    /// These pages (0-based) cannot be redacted as they are: a picture of each is needed (#108).
    NeedsPicture(Vec<usize>),
    /// What is hidden in the file cannot be taken out of it for certain (#184).
    Hidden(super::hidden::Blocked),
    /// A mark for redaction on this page (0-based) has no area (#108).
    EmptyMark(usize),
    /// The document is a signed version, which is only looked at (#173).
    SignedVersion,
    /// A print job is using the document.
    #[cfg_attr(not(windows), allow(dead_code))] // printing is Windows only
    Printing,
    /// A copy with the form drawn into its pages cannot be made: this many fields have a value
    /// and no appearance to draw it with (#123).
    NoLook(usize),
    /// The form asks for new appearances (`/NeedAppearances true`) and this many fields cannot get
    /// one: there is no font, or it has no glyph for the value (#198).
    NoRefresh(usize),
    /// The PDF engine failed.
    Engine(String),
    /// The form cannot be changed, only filled (#122).
    FormLocked(FormLock),
    /// The name of a field is taken, empty or not allowed (#122).
    FieldName(String),
    /// What would be added could be read in this encrypted file without its password.
    AddedReadable,
    /// The encrypted file treats attached files on its own, which is not supported.
    AttachmentReadable,
    /// Appending to the encrypted file would leave protected text unencrypted.
    TextReadable,
}

/// Why the fields of a document cannot be created, changed or deleted (#122), or filled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormLock {
    /// A signature or a certification, which such a change would break.
    Signed,
    /// An XFA form: the program that made it would ignore the change.
    Xfa,
    /// The tree of the fields is not understood.
    Damaged,
    /// The signatures of the document do not let the field be filled either (#188).
    Field(crate::pdf::field_lock::Blocked),
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(e) => write!(f, "the file cannot be read for editing: {e}"),
            Self::Damaged => f.write_str("the file is damaged (no usable cross-reference table)"),
            Self::Encrypted => f.write_str("the encrypted file cannot be edited"),
            Self::Undecrypted => f.write_str("programs decrypt the file in different ways"),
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
            Self::SignedVersion => f.write_str("the document is a signed version"),
            Self::Unchanged => f.write_str("there is nothing to change"),
            Self::Mismatch => f.write_str("the page cannot be edited safely"),
            Self::NeedsPicture(pages) => {
                let pages: Vec<String> = pages.iter().map(|p| (p + 1).to_string()).collect();
                write!(f, "a picture is needed of page {}", pages.join(", "))
            }
            Self::Hidden(blocked) => {
                f.write_str("the hidden content cannot be removed for certain")?;
                if !blocked.pages.is_empty() {
                    write!(f, " (page {})", blocked.page_list())?;
                }
                write!(f, ": {:?}", blocked.reasons)
            }
            Self::EmptyMark(page) => {
                write!(f, "a redaction mark on page {} has no area", page + 1)
            }
            Self::Printing => f.write_str("the document is being printed"),
            Self::NoLook(count) => {
                write!(f, "{count} form fields have a value but no appearance")
            }
            Self::NoRefresh(count) => {
                write!(
                    f,
                    "{count} form fields cannot be drawn again from their value"
                )
            }
            Self::Engine(e) => f.write_str(e),
            Self::FormLocked(FormLock::Signed) => f.write_str("the document is signed"),
            Self::FormLocked(FormLock::Xfa) => f.write_str("the document has an XFA form"),
            Self::FormLocked(FormLock::Damaged) => f.write_str("the form is damaged"),
            Self::FormLocked(FormLock::Field(why)) => {
                use crate::pdf::field_lock::Blocked as Why;
                f.write_str(match why {
                    Why::Field { .. } | Why::NewField { .. } => "a signature locks the field",
                    Why::NoChanges { .. } => "a signature allows no changes of the document",
                    Why::Unclear => "it is not clear which fields the signatures lock",
                })
            }
            Self::FieldName(name) => write!(f, "the field name \"{name}\" cannot be used"),
            Self::AddedReadable => f.write_str("what is added would not be encrypted"),
            Self::AttachmentReadable => {
                f.write_str("attached files of this file are encrypted on their own")
            }
            Self::TextReadable => f.write_str("the changed text would not be encrypted"),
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
    load_file_from(path, password, base::MIN_ON_DISK)
}

/// [`load_file`]; a file of at least `on_disk` bytes is not kept in memory (`base.rs`).
pub(in crate::pdf) fn load_file_from(
    path: &Path,
    password: Option<&str>,
    on_disk: u64,
) -> Result<Loaded, EditError> {
    let stamp = file_stamp(path);
    let (bytes, file) =
        base::read(path, on_disk).map_err(|e| EditError::Unreadable(e.to_string()))?;
    let session = Box::new(EditSession::load_from(bytes, file, password)?);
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
    let (pages, entries) = scan(&doc, &bytes)?;
    drop(bytes);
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
    if !crate::pdf::stream_filters::attachment_read_right(&doc, stream) {
        return Err(EditError::Unreadable(
            "the attached file could not be decrypted".into(),
        ));
    }
    attach::extract(&doc, stream).ok_or(EditError::NoSuchTarget)
}

/// Parses a whole file; `true` = it is damaged (its cross-reference table had to be rebuilt, so an
/// update cannot point back to it).
pub(super) fn read_document(
    bytes: &[u8],
    password: Option<&str>,
) -> Result<(Document, bool), EditError> {
    // Junk before the header shifts every offset of the file.
    if !bytes.starts_with(b"%PDF") {
        return Err(EditError::Unreadable("no PDF header at the start".into()));
    }
    let doc = bounded_load::load(bytes, password).map_err(|e| match e {
        lopdf::Error::InvalidPassword => EditError::WrongPassword,
        e => EditError::Unreadable(e.to_string()),
    })?;
    // The strings of an encrypted file may not be readable.
    if doc.is_encrypted() {
        return Err(EditError::Encrypted);
    }
    if crate::pdf::signature_diff::is_left_encrypted(&doc, bytes)
        || crate::pdf::signature_diff::is_decrypted_otherwise(&doc, bytes)
    {
        return Err(EditError::Undecrypted);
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
    /// The viewports of the pages that have a scale (#125), by page slot.
    pub viewports: BTreeMap<PageId, Vec<crate::pdf::measure::Viewport>>,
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
    /// Makes a copy of each of the pages `pages` (slots; those that are gone are skipped, at least
    /// one has to be there) and puts the copies, in the order the pages are shown, as one block
    /// before page `at` (#143). A copy shares the content and the resources of its page (no byte
    /// of them is written again) and has the turn, the crop box and the marks the page has now
    /// and the comments it shows now; the comments are its own. `prefix` starts the `/NM` of the
    /// copied comments (made by the caller from the time, so the operation is deterministic).
    Duplicate {
        pages: Vec<PageId>,
        at: usize,
        prefix: String,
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
    /// The `/VP` scales of the pages as they are shown now (#200), by page slot.
    pub viewports: BTreeMap<PageId, Vec<crate::pdf::measure::Viewport>>,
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
    pub base: Arc<Base>,
    pub tail: Arc<Vec<u8>>,
    /// `base` followed by `tail` would leave protected text unencrypted: it is not to be saved as
    /// it is (a rewritten copy encrypts it).
    pub text_readable: bool,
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
        let mut bytes = self
            .base
            .read_all(self.tail.len())
            .map_err(|e| EditError::Unreadable(e.to_string()))?;
        bytes.extend_from_slice(&self.tail);
        Ok(bytes)
    }
}
