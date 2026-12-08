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
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use lopdf::{
    Dictionary, Document, IncrementalDocument, LoadOptions, Object, ObjectId, StringFormat,
    dictionary, xref::XrefRecovery,
};

use crate::pdf::annot::{FreeText, PageGeometry, Rotation};
use crate::pdf::appearance::{EmbeddedFont, Font, FontError, FontUse, appearance};
use crate::pdf::edit_parse as parse;

/// Identifies one text annotation for the life of a session.
pub type AnnotKey = u64;

/// A text annotation of the document, as the UI needs it.
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub key: AnnotKey,
    pub note: FreeText,
    /// `false`: made by another program with features we cannot draw; it can only be deleted.
    pub editable: bool,
}

/// The result of [`EditSession::apply`].
#[derive(Clone, Debug, PartialEq)]
pub struct Applied {
    pub key: AnnotKey,
    /// What the annotation was: `None` if there was none. Applying it undoes the change.
    pub before: Option<FreeText>,
    /// What it is now (the box may have grown to hold the text).
    pub after: Option<FreeText>,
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
            Self::UnknownFont(name) => write!(f, "the font {name} is not available"),
            Self::Font(e) => write!(f, "the font cannot be embedded: {e:?}"),
            Self::NoSuchTarget => f.write_str("no such annotation or page"),
            Self::NotEditable => f.write_str("this annotation can only be deleted"),
            Self::Write(e) => write!(f, "the change cannot be written: {e}"),
            Self::Forbidden => f.write_str("the document does not allow annotations"),
            Self::Changed => f.write_str("the file was changed on disk"),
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

/// What the UI learns when a document is ready for editing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EditInfo {
    pub annots: Vec<Listed>,
    pub certified: bool,
    /// The file the session was read from.
    pub stamp: Stamp,
}

/// One change asked of the worker.
#[derive(Clone, Debug)]
pub enum EditOp {
    /// See [`EditSession::apply`]. `font` is the font of `after` (it may be the first use of it).
    /// An annotation hidden before is shown again.
    Apply {
        key: Option<AnnotKey>,
        after: Option<FreeText>,
        font: Option<Font>,
    },
    /// See [`EditSession::hide`].
    Hide(Option<AnnotKey>),
}

/// What a change did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edited {
    /// `None` for [`EditOp::Hide`].
    pub applied: Option<Applied>,
    /// The pages that look different now.
    pub pages: Vec<usize>,
}

/// The document with its changes: `base` followed by `tail` is the file to save.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub base: Arc<Vec<u8>>,
    pub tail: Arc<Vec<u8>>,
}

struct Page {
    id: ObjectId,
    geometry: PageGeometry,
    /// The entries of `/Annots` in the base.
    annots: Vec<Object>,
    /// The array is an object of its own.
    array: Option<ObjectId>,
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
    original: Option<FreeText>,
    current: Option<FreeText>,
    editable: bool,
    /// `/NM`, set when the annotation is made.
    name: String,
    /// `/M`, set by every change (building the update again keeps it).
    modified: String,
}

impl Entry {
    /// What the update has to show: `None` = the annotation is not there.
    fn shown(&self, hidden: bool) -> Option<&FreeText> {
        self.current.as_ref().filter(|_| !hidden)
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
    pages: Vec<Page>,
    entries: BTreeMap<AnnotKey, Entry>,
    fonts: HashMap<String, Font>,
    hidden: Option<AnnotKey>,
    next_key: AnnotKey,
    certified: bool,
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
        // Junk before the header shifts every offset of the file.
        if !bytes.starts_with(b"%PDF") {
            return Err(EditError::Unreadable("no PDF header at the start".into()));
        }
        let options = match password {
            Some(p) => LoadOptions::with_password(p),
            None => LoadOptions::default(),
        };
        let doc = Document::load_mem_with_options(&bytes, options)
            .map_err(|e| EditError::Unreadable(e.to_string()))?;
        // An update points back to the table before it.
        if doc.xref_start == 0 || doc.xref_recovery == Some(XrefRecovery::Reconstructed) {
            return Err(EditError::Damaged);
        }
        if doc.is_encrypted() {
            return Err(EditError::Encrypted);
        }
        let certified = parse::certified_against_annotations(&doc);
        let mut pages = Vec::new();
        let mut entries = BTreeMap::new();
        let mut next_key = 1;
        for (index, id) in doc.get_pages().into_values().enumerate() {
            let dict = doc
                .get_dictionary(id)
                .map_err(|e| EditError::Unreadable(e.to_string()))?;
            let geometry = parse::page_geometry(&doc, dict);
            let array = dict.get(b"Annots").ok().and_then(|o| o.as_reference().ok());
            let annots = dict
                .get(b"Annots")
                .ok()
                .and_then(|o| parse::resolve(&doc, o))
                .and_then(|o| o.as_array().ok())
                .cloned()
                .unwrap_or_default();
            for (at, object) in annots.iter().enumerate() {
                let Some(dict) = parse::resolve(&doc, object).and_then(|o| o.as_dict().ok()) else {
                    continue;
                };
                let Some(parsed) = parse::free_text(&doc, dict, index, geometry) else {
                    continue;
                };
                entries.insert(
                    next_key,
                    Entry {
                        page: index,
                        slot: Some(Slot {
                            index: at,
                            id: object.as_reference().ok(),
                            dict: dict.clone(),
                        }),
                        original: Some(parsed.note.clone()),
                        current: Some(parsed.note),
                        editable: parsed.editable,
                        name: String::new(),
                        modified: String::new(),
                    },
                );
                next_key += 1;
            }
            pages.push(Page {
                id,
                geometry,
                annots,
                array,
            });
        }
        let base = Arc::new(bytes);
        let inc = IncrementalDocument::create_from(base.to_vec(), doc);
        Ok(Self {
            inc,
            base,
            pages,
            entries,
            fonts: HashMap::new(),
            hidden: None,
            next_key,
            certified,
        })
    }

    /// The file as it was read.
    pub fn base(&self) -> Arc<Vec<u8>> {
        self.base.clone()
    }

    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// Width and height of a page as shown; must agree with the engine for the page to be edited.
    pub fn view_size(&self, page: usize) -> Option<(f32, f32)> {
        Some(self.pages.get(page)?.geometry.view_size())
    }

    /// The document is certified against new annotations: warn the user.
    pub fn certified(&self) -> bool {
        self.certified
    }

    /// The text annotations the document has now.
    pub fn annotations(&self) -> Vec<Listed> {
        self.entries
            .iter()
            .filter_map(|(&key, e)| {
                Some(Listed {
                    key,
                    note: e.current.clone()?,
                    editable: e.editable,
                })
            })
            .collect()
    }

    /// Makes a font available to the annotations that name it.
    pub fn add_font(&mut self, font: Font) {
        self.fonts.insert(font.name().to_owned(), font);
    }

    /// Whether anything differs from the base.
    #[cfg(test)] // the UI compares with what was saved last (`editing.rs`)
    pub fn is_dirty(&self) -> bool {
        self.entries.values().any(|e| e.current != e.original)
    }

    /// Leaves one annotation out of the updates (its text is being edited on screen), or none.
    /// Returns the one that was left out before.
    pub fn hide(&mut self, key: Option<AnnotKey>) -> Option<AnnotKey> {
        std::mem::replace(&mut self.hidden, key)
    }

    /// The page of an annotation.
    pub fn page_of(&self, key: AnnotKey) -> Option<usize> {
        self.entries.get(&key).map(|e| e.page)
    }

    /// How many entries `/Annots` of a page has with the current changes.
    pub fn annot_count(&self, page: usize) -> usize {
        self.annots_of(page, &BTreeMap::new())
            .map_or(0, |(list, _)| list.len())
    }

    /// Gives the annotation `key` the value `after` (`None` = there is none). Without a key a new
    /// annotation is added.
    pub fn apply(
        &mut self,
        key: Option<AnnotKey>,
        after: Option<FreeText>,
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
        // Going back to the base needs no font and changes nothing.
        if let Some(note) = after.as_mut().filter(|n| original.as_ref() != Some(*n)) {
            if note.page >= self.pages.len() || entry.is_some_and(|e| e.page != note.page) {
                return Err(EditError::NoSuchTarget);
            }
            if entry.is_some_and(|e| !e.editable) {
                return Err(EditError::NotEditable);
            }
            let font = self
                .fonts
                .get(&note.font)
                .ok_or_else(|| EditError::UnknownFont(note.font.clone()))?;
            let lines = font.layout(&note.text, note.size, note.text_width()).len();
            note.rect = note.grown_to(lines, font.line_height(note.size));
        }
        let now = SystemTime::now();
        let before = match self.entries.get_mut(&key) {
            Some(entry) => {
                entry.modified = pdf_date(now);
                std::mem::replace(&mut entry.current, after.clone())
            }
            None => {
                let page = after.as_ref().ok_or(EditError::NoSuchTarget)?.page;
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
                        editable: true,
                        name: format!("mm-{nanos:x}-{key}"),
                        modified: pdf_date(now),
                    },
                );
                self.next_key += 1;
                None
            }
        };
        Ok(Applied { key, before, after })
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

    /// Builds the update that turns the base into the current state.
    pub fn tail(&mut self) -> Result<Tail, EditError> {
        // The annotations that are written: new ones and changed ones.
        let written: Vec<AnnotKey> = self
            .entries
            .iter()
            .filter(|&(&key, e)| {
                let shown = e.shown(self.hidden == Some(key));
                shown.is_some() && e.current != e.original
            })
            .map(|(&key, _)| key)
            .collect();
        let touched: Vec<usize> = (0..self.pages.len())
            .filter(|&p| {
                self.annots_of(p, &BTreeMap::new())
                    .is_some_and(|(_, changed)| changed)
            })
            .collect();
        if written.is_empty() && touched.is_empty() {
            return Ok(Tail::default());
        }

        let mut update = Document::new_from_prev(self.inc.get_prev_documents());
        // A hybrid file's extra table belongs to its own section only.
        update.trailer.remove(b"XRefStm");
        let fonts = self.embed_fonts(&mut update, &written)?;
        let mut ids = BTreeMap::new();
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
            let note = entry.current.as_ref().ok_or(EditError::NoSuchTarget)?;
            let page = &self.pages[entry.page];
            let font = &self.fonts[&note.font];
            let rotate = page.geometry.rotate;
            let ap = appearance(&mut update, note, font, &fonts[&note.font], rotate);
            let dict = dictionary_of(entry, note, page, ap);
            update.set_object(ids[&key], dict);
        }

        for page in touched {
            let (list, _) = self.annots_of(page, &ids).ok_or(EditError::NoSuchTarget)?;
            let page = &self.pages[page];
            match page.array {
                Some(array) => update.set_object(array, Object::Array(list)),
                None => {
                    let mut dict = self
                        .inc
                        .get_prev_documents()
                        .get_dictionary(page.id)
                        .map_err(|e| EditError::Write(e.to_string()))?
                        .clone();
                    dict.set("Annots", list);
                    update.set_object(page.id, dict);
                }
            }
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

    /// One subset per font, shared by the annotations that use it.
    fn embed_fonts(
        &self,
        update: &mut Document,
        written: &[AnnotKey],
    ) -> Result<HashMap<String, EmbeddedFont>, EditError> {
        let mut uses: BTreeMap<&str, FontUse> = BTreeMap::new();
        for key in written {
            let Some(note) = &self.entries[key].current else {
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

/// The dictionary of a written annotation. Keys of the original one that we do not set are kept.
fn dictionary_of(entry: &Entry, note: &FreeText, page: &Page, ap: ObjectId) -> Dictionary {
    let mut dict = match &entry.slot {
        Some(slot) => slot.dict.clone(),
        None => dictionary! {
            "NM" => Object::string_literal(entry.name.as_str()),
            "P" => page.id,
        },
    };
    // Everything that would describe the old look.
    for key in ["RC", "AS", "BE", "CL", "IT", "RD", "LE", "Rotate", "C", "Q"] {
        dict.remove(key.as_bytes());
    }
    dict.set("Type", "Annot");
    dict.set("Subtype", "FreeText");
    let flags = dict.get(b"F").and_then(Object::as_i64).unwrap_or(0);
    dict.set("F", flags | 4); // printed
    let r = page.geometry.rect_to_user(note.rect);
    dict.set("Rect", [r.x0, r.y0, r.x1, r.y1].map(Object::from).to_vec());
    // A PDF line break is a carriage return.
    dict.set("Contents", utf16(&note.text.replace('\n', "\r")));
    let [red, green, blue] = note.color.map(|v| f32::from(v) / 255.0);
    // A standard font name: readers that rebuild the appearance know it, ours is private.
    let border = note
        .border
        .map(|b| {
            let [r, g, b] = b.color.map(|v| f32::from(v) / 255.0);
            format!(" {r:.3} {g:.3} {b:.3} RG")
        })
        .unwrap_or_default();
    let da = format!(
        "/Helv {} Tf {red:.3} {green:.3} {blue:.3} rg{border}",
        note.size
    );
    dict.set("DA", Object::string_literal(da));
    let [red, green, blue] = note.color;
    let ds = format!(
        "font: '{}' {}pt; color:#{red:02X}{green:02X}{blue:02X}",
        note.font, note.size
    );
    dict.set("DS", utf16(&ds));
    dict.set("MMFont", Object::Name(note.font.clone().into_bytes()));
    dict.set("M", Object::string_literal(entry.modified.as_str()));
    if let Some(fill) = note.fill {
        let parts = fill.map(|v| Object::Real(f64::from(v) / 255.0));
        dict.set("C", parts.to_vec());
    }
    let width = note.border.map_or(0.0, |b| b.width);
    dict.set("BS", dictionary! { "W" => width, "S" => "S" });
    dict.set("Border", vec![0.into(), 0.into(), width.into()]);
    if note.border.is_none() && note.fill.is_none() {
        dict.set("IT", "FreeTextTypeWriter");
    }
    if page.geometry.rotate != Rotation::None {
        let degrees: i64 = match page.geometry.rotate {
            Rotation::None => 0,
            Rotation::Quarter => 90,
            Rotation::Half => 180,
            Rotation::ThreeQuarters => 270,
        };
        dict.set("Rotate", degrees);
    }
    dict.set("AP", dictionary! { "N" => ap });
    dict
}

/// A text string as UTF-16 with a byte order mark.
fn utf16(text: &str) -> Object {
    let bytes = std::iter::once(0xFEFF)
        .chain(text.encode_utf16())
        .flat_map(u16::to_be_bytes)
        .collect();
    Object::String(bytes, StringFormat::Hexadecimal)
}

/// A PDF date string in universal time.
fn pdf_date(time: SystemTime) -> String {
    let seconds = time
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let (days, rest) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    // Days since 1970-01-01 to a civil date (H. Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "D:{year:04}{month:02}{day:02}{:02}{:02}{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// Keeps what is written after the first `skip` bytes: lopdf writes the whole base again.
struct SkipWriter {
    skip: usize,
    out: Vec<u8>,
}

impl Write for SkipWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let skipped = self.skip.min(bytes.len());
        self.skip -= skipped;
        self.out.extend_from_slice(&bytes[skipped..]);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
#[path = "edit_tests.rs"]
mod tests;
