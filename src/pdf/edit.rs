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

use lopdf::{Dictionary, Document, Object, ObjectId, xref::XrefRecovery};

use crate::pdf::annot::{Access, Annot, LinkDest, PageGeometry, UserRect};
use crate::pdf::appearance::{EmbeddedFont, Font, FontError, FontUse, appearance};
use crate::pdf::attach::{self, AttachedFile};
use crate::pdf::bounded_load;
use crate::pdf::edit_parse as parse;
use crate::pdf::form_ap;
use crate::pdf::marks::Mark;
use crate::pdf::markup;
use crate::pdf::redactmark;
use crate::pdf::shape_ap;
use crate::pdf::stamp::StampLook;
use crate::pdf::stamp_ap;
use crate::pdf::text::TextRect;

mod base;
mod clean;
mod crop;
mod design;
mod duplicate;
mod fields;
mod flatten_comments;
mod hidden;
mod import;
mod info;
mod labels;
mod links;
mod marks;
mod merge;
mod merge_files;
mod merge_form;
mod merge_layers;
mod merge_tags;
mod merge_tags_join;
mod ocrlayer;
mod optimise;
mod optimise_images;
pub mod outline;
mod outline_io;
mod outline_session;
mod pages;
mod pagestate;
mod redact;
mod redact_marks;
mod refresh_looks;
mod sanitize;
mod scan;
mod scanpage;
mod security;
mod sigfield;
pub mod sign;
pub mod sign_look;
pub mod sign_rights;
mod sign_source;
mod slim;
mod split;
mod taborder;
mod tail;
mod types;
mod write;
mod xfdf_import;
pub use base::Base;
#[cfg(test)]
pub use clean::clean;
#[cfg(test)]
pub use clean::clean_with;
#[cfg(test)]
pub use clean::rewrite_flattened;
pub use clean::{Flatten, rewrite, rewrite_flattened_with};
pub use crop::CropRect;
#[allow(unused_imports)] // the tools of step 2 of #122
pub use design::MIN_FIELD;
pub use hidden::{Blocked, Reason as HiddenReason};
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
pub use optimise::{
    Options as OptimiseOptions, Preset, Progress as OptimiseProgress, Space, optimise, space,
};
pub use outline::{OutlineChange, OutlineNode};
pub use pages::{PageId, PageState};
use pages::{inherited_raw, tree_root};
pub use redact::{
    Areas, Raster, RasterReason, Rasters, Removed, Survey, apply_forced, check, verify,
};
pub use redact_marks::{
    Marks, Place, content_only, has_marks, has_properties, marks_of, texts_of, without_properties,
};
#[cfg(test)]
pub use sanitize::survey;
pub use sanitize::{Found, Item, Items, sanitize, survey_until};
use scan::{Scanner, scan};
pub use security::{NewSecurity, Security, SecurityChange};
pub(in crate::pdf) use sigfield::has_signature;
pub use split::{
    Part, PlanError, SplitBy, Splitter, clean_stem, every, part_names, ranges, unique_pdf_names,
};
pub use types::*;
pub(crate) use write::utf16 as utf16_string;
use write::{
    SkipWriter, attachment_dictionary, comment_dictionary, dictionary_of, markup_dictionary,
    note_dictionary, pdf_date, redact_dictionary, shape_dictionary, stamp_dictionary,
};
pub use xfdf_import::{
    Imported, comments_of, comments_with_data, form_data_for_export, form_data_of,
};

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
    /// The viewports of `/VP` that have a scale (#125), in the user space of the page: they are
    /// shown in view points of the page as it is now (turned, cropped) when asked for.
    viewports: Vec<crate::pdf::measure::UserViewport>,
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
    /// The layers among the objects (#207), listed in the catalog while a page of the pool is shown.
    layers: merge_layers::LayerPart,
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
    /// Whether the entry differs from the base in what its own dictionary says. Another place in
    /// the tab order of the page is no such change (#122): the widget stays as it is and only
    /// `/Annots` is written in another order.
    fn rewritten(&self) -> bool {
        match (&self.current, &self.original) {
            (Some(Annot::Field(now)), Some(Annot::Field(was))) => {
                let mut like = now.clone();
                like.tab = was.tab;
                like != *was
            }
            (now, was) => now != was,
        }
    }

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
            // A field that was designed here may be read-only now, or no more.
            access: match (&self.current, &self.original) {
                (Some(Annot::Field(now)), before) if before.as_ref() != self.current.as_ref() => {
                    now.access()
                }
                _ => self.access,
            },
            meta: self.meta(),
        })
    }

    /// The popup window of an annotation goes where the annotation goes.
    fn popup(&self) -> Option<ObjectId> {
        // A widget has no popup: what the entry says is not another field's widget to remove.
        if matches!(
            self.original,
            Some(Annot::EmptySignature(_) | Annot::Field(_))
        ) {
            return None;
        }
        let dict = &self.slot.as_ref()?.dict;
        dict.get(b"Popup").ok()?.as_reference().ok()
    }
}

pub struct EditSession {
    /// The file as it was parsed, without the data of its streams (`slim.rs`).
    doc: Document,
    base: Arc<Base>,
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
    /// `/Subj` of the annotations made from now on (empty: the name of their kind).
    subject: String,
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
    /// What the form of the file allows (#122), read when the first field is designed.
    form_index: std::cell::OnceCell<Result<design::FormIndex, FormLock>>,
    /// A page was turned in this session (it may be back by now).
    turned: bool,
    /// What the annotations of the last group of changes were before it, for [`Self::revert`].
    undone: Vec<(AnnotKey, Option<Annot>, String)>,
    /// Objects of an encrypted file that were not decrypted as it means them.
    wrongly_read: std::collections::BTreeSet<ObjectId>,
    /// An update appended to the file would leave protected text unencrypted.
    text_readable: bool,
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
        Self::load_from(bytes, None, password)
    }

    /// [`load`](Self::load); with the `file` the bytes were read from, the session reads them from
    /// there again instead of keeping them (`base.rs`).
    pub(super) fn load_from(
        bytes: Vec<u8>,
        file: Option<std::fs::File>,
        password: Option<&str>,
    ) -> Result<Self, EditError> {
        let (mut doc, damaged) = read_document(&bytes, password)?;
        // An update points back to the table before it.
        if damaged {
            return Err(EditError::Damaged);
        }
        let certified = parse::certified_against_annotations(&doc);
        let base_info = info::read(&doc);
        let (pages, entries) = scan(&doc, &bytes)?;
        let slot_of: HashMap<ObjectId, PageId> = pages
            .iter()
            .enumerate()
            .map(|(slot, p)| (p.id, slot))
            .collect();
        let (base_outline, base_items) = outline_io::read_with_base(&doc, &slot_of, pages.len());
        // New annotations are numbered after those of the file.
        let next_key = entries.keys().next_back().map_or(1, |key| key + 1);
        let base = Arc::new(Base::new(bytes, file));
        let wrongly_read = crate::pdf::stream_filters::wrongly_read(&doc);
        let text_readable = crate::pdf::stream_filters::strings_lose_protection(&doc);
        slim::drop_stream_data(&mut doc);
        let reserved = doc.max_id;
        let count = pages.len();
        Ok(Self {
            doc,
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
            wrongly_read,
            text_readable,
            author: String::new(),
            subject: String::new(),
            info: base_info.clone(),
            base_info,
            replaced: BTreeMap::new(),
            outline: base_outline.clone(),
            base_outline,
            base_items,
            form_index: std::cell::OnceCell::new(),
            turned: false,
            undone: Vec::new(),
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

    /// The document is certified against new annotations: warn the user.
    pub fn certified(&self) -> bool {
        self.certified
    }

    /// Whether the permissions of a protected file allow filling in its form: "fill in forms" (bit 9)
    /// or "add or modify annotations" (bit 6), which includes it. The same rule as `Rights::may_fill`
    /// of the window, for the command line.
    pub fn may_fill(&self) -> bool {
        self.doc.encryption_state.as_ref().is_none_or(|state| {
            state
                .permissions()
                .intersects(lopdf::Permissions::FILLABLE | lopdf::Permissions::ANNOTABLE)
        })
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
                if matches!(listed.annot, Annot::Field(_)) {
                    // A field is shown where the turned page has it (#77).
                    listed.annot = self.field_shown(e, listed.annot);
                    return Some(listed);
                }
                let (dx, dy) = self.crop_shift(e);
                listed.annot.translate(dx, dy);
                if self.state.turn_of(e.page) != e.turn
                    && !matches!(listed.annot, Annot::EmptySignature(_))
                {
                    // (An empty signature field is only taken out, its place is never written.)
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
        // The place in the file, unless the field was made or moved here (#122).
        let moved = !matches!(&entry.original, Some(Annot::Field(was)) if was.rect == field.rect);
        let rect = if moved {
            let page = &self.pages[entry.page].framed(entry.turn, entry.crop);
            Some(page.geometry.rect_to_user(field.rect))
        } else {
            entry
                .slot
                .as_ref()
                .and_then(|s| s.dict.get(b"Rect").ok())
                .and_then(|o| parse::rectangle(&self.doc, o))
        };
        let shown = self.shown_geometry(entry.page);
        let made = self.pages[entry.page].framed(entry.turn, entry.crop);
        // (In the frame it was made in its place needs no way there and back.)
        if let Some(rect) = rect
            && (!moved || shown != made.geometry)
        {
            field.rect = shown.rect_to_view(rect);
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

    /// The `/Subj` of the annotations added from now on, instead of the name of their kind (empty:
    /// the name of the kind). Annotations made before keep theirs.
    pub fn set_subject(&mut self, subject: &str) {
        subject.clone_into(&mut self.subject);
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

    /// Whether the annotation `key` is an empty signature field (taking it out changes the form).
    pub fn is_signature_field(&self, key: AnnotKey) -> bool {
        self.entries
            .get(&key)
            .is_some_and(|e| matches!(e.original, Some(Annot::EmptySignature(_))))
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
        // `/AA` is not written for a new widget, so it has no scripts (#78).
        if entry.is_none()
            && let Some(Annot::Field(field)) = after.as_mut()
            && field.design.scripts.is_some()
        {
            std::sync::Arc::make_mut(&mut field.design).scripts = None;
        }
        // The values of the entry count from the corner of the box it was made in (#104).
        let shift = entry.map_or((0.0, 0.0), |e| self.crop_shift(e));
        if let (Some(annot), Some(entry)) = (after.as_mut(), entry)
            && !matches!(annot, Annot::Field(_))
        {
            crop::unshift(annot, shift, [entry.current.as_ref(), original.as_ref()]);
        }
        // The UI knows a field where the shown page has it (#77, also an undo from before a turn);
        // the entry keeps the place of the file.
        if let Some(Annot::Field(now)) = after.as_mut() {
            self.settle_field(entry, now);
        }
        // Creating, changing or deleting a field (#122) has rules of its own.
        let designs = self.designs(entry.map(|_| key), after.as_ref());
        if designs {
            let field = match after.as_mut() {
                Some(Annot::Field(field)) => Some(field),
                Some(_) => return Err(EditError::NotEditable),
                None => None,
            };
            self.check_design(entry, key, field)?;
        }
        // A field that a signature locks keeps its value (#188), whoever asks.
        if after != original
            && let Some(Annot::Field(was)) = &original
            && let Some(why) = &was.design.locked
        {
            return Err(EditError::FormLocked(FormLock::Field(why.clone())));
        }
        // An undo comes back with the place of a shown page; the field is the one of the file.
        if let (Some(Annot::EmptySignature(now)), Some(Annot::EmptySignature(was))) =
            (after.as_ref(), original.as_ref())
            && (now.id, &now.name) == (was.id, &was.name)
        {
            after.clone_from(&original);
        }
        // The positions of an annotation are those of its page as it was turned when it was made:
        // on a page turned otherwise it can only be looked at. (An undo meets the page as it was
        // when the step was made.)
        // (A field is no such annotation: its place is never written, nor is that of an empty
        // signature field, which is only taken out.)
        if entry.is_some_and(|e| self.state.turn_of(slot) != e.turn)
            && !matches!(original, Some(Annot::EmptySignature(_)))
            && !matches!(after, Some(Annot::Field(_)))
            && !designs
            && entry.is_none_or(|e| e.current.as_ref() != after.as_ref())
        {
            return Err(EditError::NotEditable);
        }
        // A stamp that brings a form protected on its own would be added without that protection.
        if let Some(Annot::Stamp(stamp)) = after.as_ref()
            && let StampLook::Form(form) = &stamp.look
            && self.streams_are_open_by_default()
            && form.names_protection()
        {
            return Err(EditError::AddedReadable);
        }
        // Not even deleted. (Asking for what it is already changes nothing.)
        let access = entry.map(|e| match &e.current {
            Some(Annot::Field(field)) => field.access(),
            _ => e.access,
        });
        // A calculated field that is read-only takes a new value, and nothing else (#78).
        let calculated = matches!(
            (entry.and_then(|e| e.current.as_ref()), after.as_ref()),
            (Some(Annot::Field(have)), Some(Annot::Field(now)))
                if have.takes_calculated_value() && have.same_widget(now)
        );
        if access == Some(Access::View) && !designs && !calculated && after != original {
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
            let allowed = designs
                || calculated
                || match access {
                    None | Some(Access::Full) => true,
                    Some(Access::Comment) => comment_only,
                    Some(Access::Delete | Access::View) => false,
                };
            // One kind does not become another one.
            let same_kind = original
                .as_ref()
                .is_none_or(|o| std::mem::discriminant(o) == std::mem::discriminant(&*annot));
            if !allowed || !same_kind {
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
                Annot::Redact(mark) if mark.is_empty() => return Err(EditError::NoSuchTarget),
                Annot::Redact(_) => {}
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
                    // (A value of the file that does not fit may stay.)
                    let held = entry.and_then(|e| e.current.as_ref()).or(original.as_ref());
                    let same_value = matches!(held, Some(Annot::Field(have))
                        if have.kind == field.kind
                            && have.value == field.value
                            && have.selected == field.selected);
                    if !same_value && !field_value_fits(field) {
                        return Err(EditError::NotEditable);
                    }
                    let was = match &original {
                        Some(Annot::Field(was)) => Some(was),
                        _ => None,
                    };
                    let needs_font = form_ap::is_drawn(field)
                        && was.is_none_or(|w| !field.same_picture(w))
                        && (designs || !form_ap::drawn_text(field).is_empty());
                    if needs_font && !self.fonts.contains_key(&field.font) {
                        return Err(EditError::UnknownFont(field.font.clone()));
                    }
                }
                // Only ever taken out (`after: None`), never written.
                Annot::EmptySignature(_) => return Err(EditError::NotEditable),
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
                            subject: self.subject.clone(),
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
                let Some(e) = self.entries.get(&key) else {
                    return a;
                };
                if matches!(a, Annot::Field(_)) {
                    return self.field_shown(e, a);
                }
                let (dx, dy) = self.crop_shift(e);
                a.translate(dx, dy);
                a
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
            let found = self.doc.get_object(id);
            found.and_then(Object::as_stream).is_ok()
        })
    }

    /// Whether the file has this embedded file (a copy shares it).
    fn has_file(&self, id: (u32, u16)) -> bool {
        let doc = &self.doc;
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
        let designs = changes
            .iter()
            .any(|c| self.designs(c.key, c.after.as_ref()));
        self.undone.clear();
        for key in changes.iter().filter_map(|c| c.key) {
            if let Some(e) = self.entries.get(&key) {
                self.undone
                    .push((key, e.current.clone(), e.modified.clone()));
            }
        }
        let mut applied: Vec<Applied> = Vec::with_capacity(changes.len());
        for change in changes {
            match self.apply(change.key, change.after.clone()) {
                Ok(done) => applied.push(done),
                Err(error) => {
                    self.revert(&applied);
                    return Err(error);
                }
            }
        }
        // One change after the other may break the rules about several fields, all together not.
        if designs && let Err(error) = self.check_groups(&applied) {
            self.revert(&applied);
            return Err(error);
        }
        Ok(applied)
    }

    /// Takes changes back, the last one first.
    pub fn revert(&mut self, applied: &[Applied]) {
        for done in applied.iter().rev() {
            // The very value the session had: `apply` could refuse what a file has.
            if let Some(at) = self.undone.iter().position(|(key, ..)| *key == done.key) {
                let (key, before, modified) = self.undone.swap_remove(at);
                if let Some(entry) = self.entries.get_mut(&key) {
                    entry.current = before;
                    entry.modified = modified;
                }
                continue;
            }
            // Made by the change: it goes.
            let _ = self.apply(Some(done.key), done.before.clone());
        }
    }
}

/// Whether the value of a field is one the field can hold.
pub(crate) fn field_value_fits(field: &crate::pdf::annot::Field) -> bool {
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
        FieldKind::Check { .. } | FieldKind::Radio { .. } | FieldKind::Button => true,
    }
}

#[cfg(test)]
#[path = "edit_tests.rs"]
pub(crate) mod tests;

#[cfg(test)]
#[path = "edit_formscript_tests.rs"]
mod formscript_tests;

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
#[path = "edit_insert_layers_tests.rs"]
mod insert_layers_tests;

#[cfg(test)]
#[path = "edit_copy_tests.rs"]
mod copy_tests;

#[cfg(test)]
#[path = "edit_duplicate_tests.rs"]
mod duplicate_tests;

#[cfg(test)]
#[path = "edit_duplicate_saved_tests.rs"]
mod duplicate_saved_tests;

#[cfg(test)]
#[path = "edit_scanpage_tests.rs"]
mod scanpage_tests;

#[cfg(test)]
#[path = "edit_clean_tests.rs"]
mod clean_tests;

#[cfg(test)]
#[path = "edit_optimise_tests.rs"]
mod optimise_tests;

#[cfg(test)]
#[path = "edit_sanitize_tests.rs"]
mod sanitize_tests;

#[cfg(test)]
#[path = "edit_hidden_tests.rs"]
mod hidden_tests;

#[cfg(test)]
#[path = "edit_hidden_more_tests.rs"]
mod hidden_more_tests;

#[cfg(test)]
#[path = "edit_hidden_around_tests.rs"]
mod hidden_around_tests;

#[cfg(test)]
#[path = "edit_hidden_fuzz_tests.rs"]
mod hidden_fuzz_tests;

#[cfg(test)]
#[path = "edit_hidden_frames_tests.rs"]
mod hidden_frames_tests;

#[cfg(test)]
#[path = "edit_hidden_leak_tests.rs"]
mod hidden_leak_tests;

#[cfg(test)]
#[path = "edit_sign_tests.rs"]
mod sign_tests;

#[cfg(test)]
#[path = "edit_sign_encrypted_tests.rs"]
pub(crate) mod sign_encrypted_tests;

#[cfg(test)]
#[path = "edit_sign_encrypted_review_tests.rs"]
mod sign_encrypted_review_tests;

#[cfg(test)]
#[path = "edit_lock_tests.rs"]
mod lock_tests;

#[cfg(test)]
#[path = "edit_sigfield_tests.rs"]
mod sigfield_tests;

#[cfg(test)]
#[path = "edit_security_tests.rs"]
mod security_tests;

#[cfg(test)]
#[path = "edit_encrypted_kinds_tests.rs"]
mod encrypted_kinds_tests;

#[cfg(test)]
#[path = "edit_recovery_tests.rs"]
mod recovery_tests;

#[cfg(test)]
#[path = "edit_form_tests.rs"]
mod form_tests;

#[cfg(test)]
#[path = "edit_design_tests.rs"]
mod design_tests;

#[cfg(test)]
#[path = "edit_taborder_tests.rs"]
mod taborder_tests;

#[cfg(test)]
#[path = "edit_design_review_tests.rs"]
mod design_review_tests;

#[cfg(test)]
#[path = "edit_formdata_tests.rs"]
mod formdata_tests;

#[cfg(test)]
#[path = "edit_formgesture_tests.rs"]
mod formgesture_tests;

#[cfg(test)]
#[path = "edit_formflat_tests.rs"]
mod formflat_tests;

#[cfg(test)]
#[path = "edit_formexport_tests.rs"]
mod formexport_tests;

#[cfg(test)]
#[path = "../fillform_tests.rs"]
mod fillform_tests;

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
#[path = "edit_merge_carry_tests.rs"]
mod merge_carry_tests;
#[cfg(test)]
#[path = "edit_merge_tags_tests.rs"]
mod merge_tags_tests;
#[cfg(test)]
#[path = "edit_merge_tests.rs"]
mod merge_tests;
#[cfg(test)]
#[path = "edit_split_tests.rs"]
mod split_tests;

#[cfg(test)]
#[path = "edit_marks_tests.rs"]
mod marks_tests;

#[cfg(test)]
#[path = "edit_redact_tests.rs"]
mod redact_tests;

#[cfg(test)]
#[path = "edit_redact_more_tests.rs"]
mod redact_more_tests;

#[cfg(test)]
#[path = "edit_redact_leak_tests.rs"]
mod redact_leak_tests;

#[cfg(test)]
#[path = "edit_redact_damage_tests.rs"]
mod redact_damage_tests;

#[cfg(test)]
#[path = "edit_redact_limits_tests.rs"]
mod redact_limits_tests;

#[cfg(test)]
#[path = "edit_redact_fuzz_tests.rs"]
mod redact_fuzz_tests;

#[cfg(test)]
#[path = "edit_redact_pages_tests.rs"]
mod redact_pages_tests;

#[cfg(test)]
#[path = "edit_redact_marks_tests.rs"]
pub(crate) mod redact_marks_tests;

#[cfg(test)]
#[path = "edit_base_tests.rs"]
mod base_tests;
