//! Optimise (#120): the file written again, smaller. Big pictures are made smaller and
//! recompressed (`optimise_images.rs`), streams that are the same are kept once, thumbnails and
//! metadata can go, and the write itself drops what nothing reaches (`clean.rs`). Text, fonts and
//! annotations are not touched.
//!
//! Pure and independent of the engine, like `clean.rs`.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use lopdf::{Document, Object, ObjectId};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::clean::{Cleaned, count_signatures, write_document};
use super::optimise_images::recompress;
use super::sanitize::{Item, Items, strip};
use super::security::{Security, authorise};
use super::{EditError, read_document};
use crate::pdf::edit_parse::get;

/// The choices of the Optimise window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    /// Colour pictures above this many dpi are made smaller; 0 keeps their size.
    pub colour_dpi: u32,
    /// The same for grey pictures.
    pub grey_dpi: u32,
    /// The same for black and white (1 bit) pictures.
    pub mono_dpi: u32,
    /// 1..=100; 0: no lossy recompression at all.
    pub jpeg_quality: u8,
    /// Black and white pictures as CCITT Group 4.
    pub ccitt: bool,
    pub drop_thumbnails: bool,
    pub drop_metadata: bool,
}

/// The ready made sets of [`Options`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    Screen,
    Ebook,
    Print,
    Archive,
}

impl Preset {
    pub const ALL: [Preset; 4] = [
        Preset::Screen,
        Preset::Ebook,
        Preset::Print,
        Preset::Archive,
    ];

    pub fn options(self) -> Options {
        let lossy = |colour, mono, quality, drop_metadata| Options {
            colour_dpi: colour,
            grey_dpi: colour,
            mono_dpi: mono,
            jpeg_quality: quality,
            ccitt: true,
            drop_thumbnails: true,
            drop_metadata,
        };
        match self {
            Preset::Screen => lossy(96, 200, 60, true),
            Preset::Ebook => lossy(150, 300, 70, false),
            Preset::Print => lossy(300, 600, 85, false),
            Preset::Archive => Options {
                drop_thumbnails: false,
                ..lossy(0, 0, 0, false)
            },
        }
    }
}

impl Default for Options {
    fn default() -> Self {
        Preset::Ebook.options()
    }
}

/// How far a run is, read by the window while the thread works.
#[derive(Default)]
pub struct Progress {
    /// Pictures looked at, of `total`.
    pub done: AtomicUsize,
    pub total: AtomicUsize,
    pub cancel: AtomicBool,
    /// The size of the file before and after, in bytes; 0 until known.
    pub before: AtomicU64,
    pub after: AtomicU64,
}

impl Progress {
    pub(super) fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

/// Where the bytes of a file are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Space {
    pub total: u64,
    pub images: u64,
    pub fonts: u64,
    /// Page and form content.
    pub content: u64,
    pub metadata: u64,
    pub thumbnails: u64,
    pub other_streams: u64,
}

impl Space {
    /// What is in no stream: the objects, the tables and older revisions.
    pub fn rest(&self) -> u64 {
        let streams = self.images
            + self.fonts
            + self.content
            + self.metadata
            + self.thumbnails
            + self.other_streams;
        self.total.saturating_sub(streams)
    }
}

/// The ids named by `key` in any dictionary (also in a list, `/Contents [a b]`).
fn named(doc: &Document, keys: &[&[u8]]) -> HashSet<ObjectId> {
    let mut found = HashSet::new();
    let mut add = |value: &Object| match value {
        Object::Reference(id) => {
            // A reference to a list of streams.
            if let Ok(Object::Array(list)) = doc.get_object(*id) {
                found.extend(list.iter().filter_map(|o| o.as_reference().ok()));
            }
            found.insert(*id);
        }
        Object::Array(list) => found.extend(list.iter().filter_map(|o| o.as_reference().ok())),
        _ => {}
    };
    for object in doc.objects.values() {
        let dict = match object {
            Object::Dictionary(dict) => dict,
            Object::Stream(stream) => &stream.dict,
            _ => continue,
        };
        for key in keys {
            if let Ok(value) = dict.get(key) {
                add(value);
            }
        }
    }
    found
}

/// Where the bytes of the file `bytes` are (the lengths of its streams as stored).
pub fn space(bytes: &[u8], password: Option<&str>) -> Result<Space, EditError> {
    let (doc, _) = read_document(bytes, password)?;
    let fonts = named(
        &doc,
        &[b"FontFile", b"FontFile2", b"FontFile3", b"ToUnicode"],
    );
    let thumbnails = named(&doc, &[b"Thumb"]);
    let contents = named(&doc, &[b"Contents"]);
    let mut space = Space {
        total: bytes.len() as u64,
        ..Space::default()
    };
    for (id, object) in &doc.objects {
        let Object::Stream(stream) = object else {
            continue;
        };
        let kind = |key: &[u8]| {
            stream
                .dict
                .get(key)
                .ok()
                .and_then(|o| o.as_name().ok())
                .unwrap_or_default()
        };
        let size = stream.content.len() as u64;
        let slot = if thumbnails.contains(id) {
            &mut space.thumbnails
        } else if kind(b"Subtype") == b"Image" {
            &mut space.images
        } else if fonts.contains(id) {
            &mut space.fonts
        } else if kind(b"Subtype") == b"Form" || contents.contains(id) {
            &mut space.content
        } else if kind(b"Type") == b"Metadata" {
            &mut space.metadata
        } else if matches!(kind(b"Type"), b"XRef" | b"ObjStm") {
            continue;
        } else {
            &mut space.other_streams
        };
        *slot += size;
    }
    Ok(space)
}

/// XMP metadata is read by programs that do not decode filters (PDF/A wants it plain).
fn keep_metadata_readable(doc: &mut Document) {
    for object in doc.objects.values_mut() {
        if let Object::Stream(stream) = object
            && stream.dict.get(b"Type").and_then(Object::as_name).ok() == Some(b"Metadata")
        {
            stream.allows_compression = false;
        }
    }
}

/// Streams with the same dictionary and data are kept once.
fn dedupe(doc: &mut Document) {
    // Twice: pictures whose masks became one are the same only then.
    for _ in 0..2 {
        let mut first: HashMap<[u8; 32], ObjectId> = HashMap::new();
        let mut same: HashMap<ObjectId, ObjectId> = HashMap::new();
        for (id, object) in &doc.objects {
            let Object::Stream(stream) = object else {
                continue;
            };
            let mut hash = Sha256::new();
            hash.update(format!("{:?}", stream.dict));
            hash.update([0]);
            hash.update(&stream.content);
            let key: [u8; 32] = hash.finalize().into();
            let kept = *first.entry(key).or_insert(*id);
            if kept != *id {
                same.insert(*id, kept);
            }
        }
        if same.is_empty() {
            return;
        }
        for object in doc.objects.values_mut() {
            redirect(object, &same);
        }
        for (_, value) in doc.trailer.iter_mut() {
            redirect(value, &same);
        }
    }
}

fn redirect(object: &mut Object, same: &HashMap<ObjectId, ObjectId>) {
    match object {
        Object::Reference(id) => {
            if let Some(kept) = same.get(id) {
                *id = *kept;
            }
        }
        Object::Array(list) => list.iter_mut().for_each(|o| redirect(o, same)),
        Object::Dictionary(dict) => dict.iter_mut().for_each(|(_, o)| redirect(o, same)),
        Object::Stream(stream) => stream.dict.iter_mut().for_each(|(_, o)| redirect(o, same)),
        _ => {}
    }
}

/// The file `bytes` written again as `options` say. `None`: cancelled. The result may be larger
/// than the input; the caller decides what to do then.
pub fn optimise(
    bytes: &[u8],
    password: Option<&str>,
    options: &Options,
    security: &Security,
    progress: &Progress,
) -> Result<Option<Cleaned>, EditError> {
    authorise(bytes, security)?;
    let (mut doc, damaged) = read_document(bytes, password)?;
    if damaged {
        return Err(EditError::Damaged);
    }
    super::clean::refuse_wrongly_read(&doc)?;
    progress.before.store(bytes.len() as u64, Ordering::Relaxed);
    let signatures = count_signatures(&doc);
    let mut items = Items::default();
    items.set(Item::Thumbnails, options.drop_thumbnails);
    items.set(Item::Metadata, options.drop_metadata);
    if !items.is_empty() {
        strip(&mut doc, items);
    }
    if !recompress(&mut doc, options, progress) {
        return Ok(None);
    }
    keep_metadata_readable(&mut doc);
    doc.compress();
    dedupe(&mut doc);
    // A catalog must stay a dictionary even when nothing else points at it.
    debug_assert!(get(&doc, &doc.trailer, b"Root").is_some());
    let bytes = write_document(doc, None, security, false)?;
    if progress.cancelled() {
        return Ok(None);
    }
    progress.after.store(bytes.len() as u64, Ordering::Relaxed);
    Ok(Some(Cleaned {
        bytes,
        signatures,
        ocr_skipped: 0,
    }))
}
