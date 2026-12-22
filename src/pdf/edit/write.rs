//! What an edit session writes: the dictionary of an annotation, its strings, and the filter that
//! keeps only the incremental update.

use std::io::Write;
use std::time::{SystemTime, UNIX_EPOCH};

use lopdf::{Dictionary, Document, Object, ObjectId, StringFormat, dictionary};

use super::{Entry, PageRef};
use crate::pdf::annot::{FreeText, Markup, MarkupKind, Rotation, StickyNote, UserRect};
use crate::pdf::attach::{self, AttachedFile, Attachment};
use crate::pdf::markup::{NOTE_FLAGS, note_rect, quad_points};
use crate::pdf::redactmark::{self, RedactMark};
use crate::pdf::shape::Shape;
use crate::pdf::shape_ap;
use crate::pdf::stamp::{Stamp, StampLook};
use crate::pdf::stamp_ap;

/// The dictionary to start from: the original one (keys we do not set are kept) or a new one.
pub(super) fn start(entry: &Entry, page: &PageRef) -> Dictionary {
    match &entry.slot {
        Some(slot) => slot.dict.clone(),
        None => dictionary! {
            "NM" => Object::string_literal(entry.name.as_str()),
            "P" => page.id,
        },
    }
}

/// Sets the comment, the time and the author. The rich text of another program is dropped when the
/// comment changes, as readers show it in place of `/Contents`.
fn set_comment(dict: &mut Dictionary, entry: &Entry, comment: &str) {
    let before = entry.original.as_ref().map(|a| a.comment());
    if before != Some(comment) {
        dict.remove(b"RC");
    }
    // A PDF line break is a carriage return.
    dict.set("Contents", utf16(&comment.replace('\n', "\r")));
    dict.set("M", Object::string_literal(entry.modified.as_str()));
    if !entry.meta.author.is_empty() && !dict.has(b"T") {
        dict.set("T", utf16(&entry.meta.author));
    }
}

/// `/Subj` of an annotation made here: other programs show it as its kind (PDF-XChange Editor says
/// "Untitled" without it). One of the file keeps its own.
fn set_subject(dict: &mut Dictionary, entry: &Entry, subject: &str) {
    if entry.slot.is_none() {
        let own = &entry.meta.subject;
        dict.set("Subj", utf16(if own.is_empty() { subject } else { own }));
    }
}

fn colour_array(color: [u8; 3]) -> Vec<Object> {
    color.map(|v| Object::Real(f64::from(v) / 255.0)).to_vec()
}

pub(super) fn rect_array(r: UserRect) -> Vec<Object> {
    [r.x0, r.y0, r.x1, r.y1].map(Object::from).to_vec()
}

/// An annotation whose comment alone changed: its look, appearance included, stays as it is.
pub(super) fn comment_dictionary(entry: &Entry, page: &PageRef, comment: &str) -> Dictionary {
    let mut dict = start(entry, page);
    set_comment(&mut dict, entry, comment);
    dict
}

/// The dictionary of marked text drawn by `ap`; `rect` is its `markup_rect`.
pub(super) fn markup_dictionary(
    entry: &Entry,
    markup: &Markup,
    page: &PageRef,
    ap: ObjectId,
    rect: UserRect,
) -> Dictionary {
    let mut dict = start(entry, page);
    dict.remove(b"AS");
    dict.set("Type", "Annot");
    let subtype = match markup.kind {
        MarkupKind::Highlight => "Highlight",
        MarkupKind::Underline => "Underline",
        MarkupKind::StrikeOut => "StrikeOut",
    };
    dict.set("Subtype", subtype);
    let subject = match markup.kind {
        MarkupKind::StrikeOut => "Strikeout",
        _ => subtype,
    };
    set_subject(&mut dict, entry, subject);
    let flags = dict.get(b"F").and_then(Object::as_i64).unwrap_or(0);
    dict.set("F", flags | 4); // printed
    dict.set("Rect", rect_array(rect));
    dict.set("QuadPoints", quad_points(page.geometry, &markup.quads));
    dict.set("C", colour_array(markup.color));
    set_comment(&mut dict, entry, &markup.comment);
    dict.set("AP", dictionary! { "N" => ap });
    dict
}

/// The dictionary of a shape drawn by `ap`; `rect` is its `shape_ap::rect`.
pub(super) fn shape_dictionary(
    entry: &Entry,
    shape: &Shape,
    page: &PageRef,
    ap: ObjectId,
    rect: UserRect,
) -> Dictionary {
    let mut dict = start(entry, page);
    shape_ap::set_entries(&mut dict, page.geometry, shape, rect);
    set_subject(&mut dict, entry, shape_ap::subject(shape));
    let flags = dict.get(b"F").and_then(Object::as_i64).unwrap_or(0);
    dict.set("F", flags | 4); // printed
    set_comment(&mut dict, entry, &shape.comment);
    dict.set("AP", dictionary! { "N" => ap });
    dict
}

/// The dictionary of a mark for redaction drawn by `ap`; `rect` is the `markup_rect` of its areas.
pub(super) fn redact_dictionary(
    entry: &Entry,
    mark: &RedactMark,
    page: &PageRef,
    ap: ObjectId,
    rect: UserRect,
) -> Dictionary {
    let mut dict = start(entry, page);
    redactmark::set_entries(&mut dict, page.geometry, mark, rect, entry.slot.is_none());
    set_subject(&mut dict, entry, "Redaction");
    let flags = dict.get(b"F").and_then(Object::as_i64).unwrap_or(0);
    dict.set("F", flags | 4); // printed
    set_comment(&mut dict, entry, &mark.comment);
    dict.set("AP", dictionary! { "N" => ap });
    dict
}

/// The dictionary of an attached file: a new one gets the file and the icon drawn; one of the
/// document keeps what it has and only moves. A copy of one of the document names its file.
pub(super) fn attachment_dictionary(
    doc: &mut Document,
    entry: &Entry,
    file: &Attachment,
    page: &PageRef,
    files: &mut attach::Files,
) -> Dictionary {
    let mut dict = start(entry, page);
    dict.set("Rect", rect_array(note_rect(page.geometry, file.rect)));
    set_comment(&mut dict, entry, &file.comment);
    if entry.slot.is_some() {
        return dict;
    }
    dict.set("Type", "Annot");
    dict.set("Subtype", "FileAttachment");
    set_subject(&mut dict, entry, "File Attachment");
    let flags = dict.get(b"F").and_then(Object::as_i64).unwrap_or(0);
    dict.set("F", flags | NOTE_FLAGS);
    dict.set("Name", file.icon.name());
    dict.set("C", colour_array(file.color));
    let spec = match &file.file {
        AttachedFile::New { name, data } => attach::add_file(doc, name, data, files),
        AttachedFile::Kept { name, stream, .. } => attach::add_spec(doc, name, *stream),
    };
    dict.set("FS", spec);
    let ap = attach::appearance(doc, file.icon, file.color);
    dict.set("AP", dictionary! { "N" => ap });
    dict
}

/// The dictionary of a stamp at `rect`; `ap` is `None` when the appearance of the file stays.
pub(super) fn stamp_dictionary(
    entry: &Entry,
    stamp: &Stamp,
    page: &PageRef,
    ap: Option<ObjectId>,
    rect: UserRect,
) -> Dictionary {
    let mut dict = start(entry, page);
    stamp_ap::set_entries(&mut dict, stamp, rect);
    set_subject(&mut dict, entry, stamp_ap::subject(stamp));
    set_comment(&mut dict, entry, &stamp.comment);
    // A copy of a stamp of the file is drawn by the same appearance.
    let shared = match stamp.look {
        StampLook::Kept(id) if entry.slot.is_none() => id,
        _ => None,
    };
    if let Some(ap) = ap.or(shared) {
        let flags = dict.get(b"F").and_then(Object::as_i64).unwrap_or(0);
        dict.set("F", flags | 4); // printed
        dict.set("AP", dictionary! { "N" => ap });
    }
    dict
}

/// The dictionary of a note drawn by `ap`. It is always written upright (NoRotate), the way the
/// note is shown.
pub(super) fn note_dictionary(
    entry: &Entry,
    note: &StickyNote,
    page: &PageRef,
    ap: ObjectId,
    parent: Option<ObjectId>,
) -> Dictionary {
    let mut dict = start(entry, page);
    // A review state or another icon would not match the appearance.
    dict.remove(b"AS");
    dict.set("Type", "Annot");
    dict.set("Subtype", "Text");
    set_subject(&mut dict, entry, "Sticky Note");
    let flags = dict.get(b"F").and_then(Object::as_i64).unwrap_or(0);
    dict.set("F", flags | NOTE_FLAGS);
    if let Some(parent) = parent {
        // A reply of a new annotation: `/RT /R` is a reply (not a group member).
        dict.set("IRT", parent);
        dict.set("RT", "R");
        if !note.state.is_empty() {
            dict.set("StateModel", Object::string_literal("Review"));
            dict.set("State", Object::string_literal(note.state.as_str()));
        }
    }
    dict.set("Rect", rect_array(note_rect(page.geometry, note.rect)));
    dict.set("Name", "Comment");
    dict.set("C", colour_array(note.color));
    set_comment(&mut dict, entry, &note.comment);
    dict.set("AP", dictionary! { "N" => ap });
    dict
}

/// The dictionary of a written text box. Keys of the original one that we do not set are kept.
pub(super) fn dictionary_of(
    entry: &Entry,
    note: &FreeText,
    page: &PageRef,
    ap: ObjectId,
) -> Dictionary {
    let mut dict = start(entry, page);
    // Everything that would describe the old look.
    for key in ["RC", "AS", "BE", "CL", "IT", "RD", "LE", "Rotate", "C", "Q"] {
        dict.remove(key.as_bytes());
    }
    dict.set("Type", "Annot");
    dict.set("Subtype", "FreeText");
    let flags = dict.get(b"F").and_then(Object::as_i64).unwrap_or(0);
    dict.set("F", flags | 4); // printed
    let inner = page.geometry.rect_to_user(note.rect);
    let r = match note.callout {
        Some(callout) => page.geometry.rect_to_user(callout.bounds(note.rect)),
        None => inner,
    };
    dict.set("Rect", [r.x0, r.y0, r.x1, r.y1].map(Object::from).to_vec());
    if let Some(callout) = note.callout {
        let points: Vec<Object> = [callout.end, callout.knee, callout.start(note.rect)]
            .into_iter()
            .map(|(x, y)| page.geometry.to_user(x, y))
            .flat_map(|(x, y)| [Object::from(x), Object::from(y)])
            .collect();
        dict.set("CL", points);
        // How far the box is inside `/Rect`: left, top, right, bottom.
        let inset = [
            inner.x0 - r.x0,
            r.y1 - inner.y1,
            r.x1 - inner.x1,
            inner.y0 - r.y0,
        ];
        dict.set("RD", inset.map(Object::from).to_vec());
        dict.set("IT", "FreeTextCallout");
        dict.set("LE", "OpenArrow");
    }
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
    // Only a box made here has an author of ours (one of the file has its `/T`, if any).
    if !entry.meta.author.is_empty() && !dict.has(b"T") {
        dict.set("T", utf16(&entry.meta.author));
    }
    if let Some(fill) = note.fill {
        let parts = fill.map(|v| Object::Real(f64::from(v) / 255.0));
        dict.set("C", parts.to_vec());
    }
    let width = note.border.map_or(0.0, |b| b.width);
    dict.set("BS", dictionary! { "W" => width, "S" => "S" });
    dict.set("Border", vec![0.into(), 0.into(), width.into()]);
    if note.border.is_none() && note.fill.is_none() && note.callout.is_none() {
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
pub(crate) fn utf16(text: &str) -> Object {
    let bytes = std::iter::once(0xFEFF)
        .chain(text.encode_utf16())
        .flat_map(u16::to_be_bytes)
        .collect();
    Object::String(bytes, StringFormat::Hexadecimal)
}

/// A PDF date string in universal time.
pub(super) fn pdf_date(time: SystemTime) -> String {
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
pub(super) struct SkipWriter {
    pub skip: usize,
    pub out: Vec<u8>,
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
