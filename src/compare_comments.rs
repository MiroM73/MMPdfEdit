//! Compare Documents (#202): a copy of the newer document with a comment per entry of the result.
//! Added and changed text gets a highlight (the older text in its note), a removal a sticky note
//! at its place, whole pages one note. Pure: the annotations are made from the [`Comparison`]; the
//! writing is a plain edit session on the bytes of the copy ([`write_copy`]).

use std::collections::HashMap;

use crate::compare::{Change, Comparison, Kind, Side, Word};
use crate::compare_report::pages_text;
use crate::pdf::annot::{Annot, Markup, MarkupKind, StickyNote};
use crate::pdf::edit::{Change as EditChange, EditError, EditSession};
use crate::pdf::markup::NOTE_SIZE;
use crate::pdf::shape::{Geometry, Shape, ShapeStyle};
use crate::pdf::text::{TextDir, TextLine, TextRect};
use crate::t;

/// The longest quoted text of a note; longer text ends with an ellipsis.
pub const MAX_QUOTE: usize = 2000;

const CHANGED: [u8; 3] = [255, 208, 80];
const ADDED: [u8; 3] = [130, 222, 150];
const REMOVED: [u8; 3] = [232, 80, 80];
const PAGES_ADDED: [u8; 3] = [60, 170, 90];

/// The distance of a note from the corner of the page it stands in.
const CORNER: f32 = 6.0;
/// The least side of the rectangle of a visual entry (points).
const MIN_BOX: f32 = 6.0;

/// The comments of a comparison: exactly one per entry, in the order of the list. `sizes` are the
/// sizes of the pages of the newer document as shown (to keep the icons inside the page).
pub fn annotations(cmp: &Comparison, sizes: &[(f32, f32)]) -> Vec<Annot> {
    let pages = cmp.newer.page_start.len().saturating_sub(1);
    let mut placer = Placer {
        sizes,
        pages: if sizes.is_empty() { pages } else { sizes.len() },
        placed: HashMap::new(),
    };
    if cmp.visual.is_some() {
        return (0..cmp.changes.len())
            .map(|n| visual_comment_of(cmp, n, &mut placer))
            .collect();
    }
    cmp.changes
        .iter()
        .map(|change| comment_of(cmp, change, &mut placer))
        .collect()
}

/// The comment of entry `n` of a visual comparison (#201): a rectangle over the area that differs
/// on the newer page; whole pages are told by a note as in the text mode.
fn visual_comment_of(cmp: &Comparison, n: usize, placer: &mut Placer) -> Annot {
    let change = &cmp.changes[n];
    match change.kind {
        Kind::PagesAdded => {
            let text = t!("compare.comment.pages_added", pages = pages_text(change));
            placer.note(change.b_pages.start, CORNER, CORNER, PAGES_ADDED, text)
        }
        Kind::PagesRemoved => {
            let text = t!(
                "compare.comment.pages_removed_visual",
                pages = pages_text(change)
            );
            placer.note(change.b_pages.start, CORNER, CORNER, REMOVED, text)
        }
        Kind::Added | Kind::Removed | Kind::Changed => {
            let (color, key) = match change.kind {
                Kind::Added => (ADDED, "compare.comment.area_added"),
                Kind::Removed => (REMOVED, "compare.comment.area_removed"),
                _ => (CHANGED, "compare.comment.area_changed"),
            };
            let page = placer.page(change.b_pages.start);
            let rect = cmp
                .place_at(n, Side::Newer)
                .map_or(TextRect::default(), |(_, r)| r);
            Annot::Shape(Shape {
                page,
                geometry: Geometry::Rectangle(placer.inside(page, rect)),
                style: ShapeStyle {
                    color,
                    width: 1.5,
                    ..ShapeStyle::default()
                },
                comment: t!(key),
                measure: None,
            })
        }
    }
}

fn comment_of(cmp: &Comparison, change: &Change, placer: &mut Placer) -> Annot {
    match change.kind {
        Kind::PagesAdded => {
            let text = t!("compare.comment.pages_added", pages = pages_text(change));
            placer.note(change.b_pages.start, CORNER, CORNER, PAGES_ADDED, text)
        }
        Kind::PagesRemoved => {
            let quote = cmp.text_of(change, Side::Older, MAX_QUOTE);
            let text = t!(
                "compare.comment.pages_removed",
                pages = pages_text(change),
                text = quote
            );
            let (page, x, y) = removal_place(cmp, change);
            placer.note(page, x, y, REMOVED, text)
        }
        Kind::Removed => {
            let quote = cmp.text_of(change, Side::Older, MAX_QUOTE);
            let (page, x, y) = removal_place(cmp, change);
            placer.note(
                page,
                x,
                y,
                REMOVED,
                t!("compare.comment.removed", text = quote),
            )
        }
        Kind::Added | Kind::Changed => {
            let (first, color) = match change.kind {
                Kind::Added => (t!("compare.comment.added"), ADDED),
                _ => (
                    t!(
                        "compare.comment.changed",
                        text = cmp.text_of(change, Side::Older, MAX_QUOTE)
                    ),
                    CHANGED,
                ),
            };
            match highlight(cmp, change) {
                Some((page, quads)) => {
                    let mut comment = first;
                    // An annotation is on one page: the rest of the change is told in its note.
                    if change.b_pages.end > page + 1 {
                        let more = t!("compare.comment.continues", page = change.b_pages.end);
                        comment = format!("{comment}\n{more}");
                    }
                    Annot::Markup(Markup {
                        page: placer.page(page),
                        kind: MarkupKind::Highlight,
                        quads,
                        color,
                        comment,
                    })
                }
                None => {
                    // No box of the newer words: a note at the place, or in the corner.
                    let (page, x, y) = cmp
                        .place(change, Side::Newer)
                        .map_or((change.b_pages.start, CORNER, CORNER), |(p, r)| {
                            (p, r.x0, r.y0)
                        });
                    placer.note(page, x, y, color, first)
                }
            }
        }
    }
}

/// Where the note of a removal goes: the place in the newer document, else the corner of the page.
fn removal_place(cmp: &Comparison, change: &Change) -> (usize, f32, f32) {
    match cmp.place(change, Side::Newer) {
        Some((page, rect)) => (page, rect.x0, rect.y0),
        None => (change.b_pages.start, CORNER, CORNER),
    }
}

/// The lines of the newer words on the first page that has boxes of them.
fn highlight(cmp: &Comparison, change: &Change) -> Option<(usize, Vec<TextLine>)> {
    let words = cmp.words_of(change, Side::Newer);
    let has_box = |w: &&Word| w.rects.iter().any(|r| !r.is_empty());
    let page = words.iter().find(has_box)?.page;
    let mut quads: Vec<TextLine> = Vec::new();
    for word in words.iter().filter(|w| w.page == page) {
        for (rect, dir) in word.rects.iter().zip(&word.dirs) {
            if rect.is_empty() {
                continue;
            }
            match quads.last_mut() {
                Some(last) if last.dir == *dir && joins(&last.rect, rect, *dir) => {
                    last.rect = last.rect.union(rect);
                }
                _ => quads.push(TextLine {
                    rect: *rect,
                    dir: *dir,
                }),
            }
        }
    }
    Some((page, quads))
}

/// `b` continues `a` on the same line: they overlap across the line and the gap is about a space.
fn joins(a: &TextRect, b: &TextRect, dir: TextDir) -> bool {
    // Text that runs up or down the screen is a line of columns: the axes change places.
    let flip = |r: &TextRect| TextRect {
        x0: r.y0,
        y0: r.x0,
        x1: r.y1,
        y1: r.x1,
    };
    let (a, b) = if dir.is_vertical() {
        (flip(a), flip(b))
    } else {
        (*a, *b)
    };
    let overlap = a.y1.min(b.y1) - a.y0.max(b.y0);
    let height = (a.y1 - a.y0).min(b.y1 - b.y0);
    let gap = (b.x0 - a.x1).max(a.x0 - b.x1);
    overlap > 0.5 * height && gap < height
}

/// Puts the icons of the notes inside their pages, and not over each other.
struct Placer<'a> {
    sizes: &'a [(f32, f32)],
    /// How many pages the comments may be on.
    pages: usize,
    placed: HashMap<usize, Vec<TextRect>>,
}

impl Placer<'_> {
    fn page(&self, page: usize) -> usize {
        page.min(self.pages.saturating_sub(1))
    }

    /// `rect` made at least a few points wide and kept inside the page.
    fn inside(&self, page: usize, rect: TextRect) -> TextRect {
        let (pw, ph) = self
            .sizes
            .get(page)
            .copied()
            .unwrap_or((f32::MAX, f32::MAX));
        let finite = |v: f32| if v.is_finite() { v } else { 0.0 };
        let (x0, y0) = (
            finite(rect.x0).clamp(0.0, pw),
            finite(rect.y0).clamp(0.0, ph),
        );
        let (x1, y1) = (
            finite(rect.x1).clamp(0.0, pw),
            finite(rect.y1).clamp(0.0, ph),
        );
        // A box too thin to see is widened (towards the inside of the page).
        let (x0, x1) = if x1 - x0 < MIN_BOX {
            ((x1 - MIN_BOX).max(0.0), x1.max(MIN_BOX.min(pw)))
        } else {
            (x0, x1)
        };
        let (y0, y1) = if y1 - y0 < MIN_BOX {
            ((y1 - MIN_BOX).max(0.0), y1.max(MIN_BOX.min(ph)))
        } else {
            (y0, y1)
        };
        TextRect { x0, y0, x1, y1 }
    }

    /// The icon with its top left corner at (`x`, `y`), moved a little when another one is there.
    fn note(&mut self, page: usize, x: f32, y: f32, color: [u8; 3], comment: String) -> Annot {
        let page = self.page(page);
        let (w, h) = NOTE_SIZE;
        let finite = |v: f32| if v.is_finite() { v } else { 0.0 };
        let (x, y) = (finite(x), finite(y));
        let (pw, ph) = self
            .sizes
            .get(page)
            .copied()
            .unwrap_or((f32::MAX, f32::MAX));
        let inside = |x: f32, y: f32| {
            let x = x.clamp(0.0, (pw - w).max(0.0));
            let y = y.clamp(0.0, (ph - h).max(0.0));
            TextRect {
                x0: x,
                y0: y,
                x1: x + w,
                y1: y + h,
            }
        };
        let taken = self.placed.entry(page).or_default();
        let hidden = |r: &TextRect| {
            taken.iter().any(|o| {
                let overlap = (r.x1.min(o.x1) - r.x0.max(o.x0)).max(0.0)
                    * (r.y1.min(o.y1) - r.y0.max(o.y0)).max(0.0);
                overlap > 0.35 * w * h
            })
        };
        let mut rect = inside(x, y);
        let (x, y) = (rect.x0, rect.y0);
        // Down and right, or up and left near the far edges.
        let (right, down) = (
            if x + w + 64.0 <= pw { 1.0 } else { -1.0 },
            if y + h + 48.0 <= ph { 1.0 } else { -1.0 },
        );
        for step in 1..64 {
            if !hidden(&rect) {
                break;
            }
            let k = step as f32;
            let moved = inside(x + right * 8.0 * k, y + down * 6.0 * k);
            if !hidden(&moved) {
                rect = moved;
                break;
            }
        }
        // Nothing free (a tiny page): it stays where it belongs.
        if hidden(&rect) {
            rect = inside(x, y);
        }
        taken.push(rect);
        Annot::Note(StickyNote {
            page,
            rect,
            color,
            comment,
            state: String::new(),
            parent: None,
        })
    }
}

/// Writes `annots` into a copy of the file `bytes` (the document with its changes) as one incremental
/// update, so the signatures, the encryption and everything else of the file stay as they are: the
/// bytes of the file are the beginning of the copy. `author` and `subject` say where the comments
/// come from.
pub fn write_copy(
    bytes: Vec<u8>,
    password: Option<&str>,
    annots: Vec<Annot>,
    author: &str,
    subject: &str,
) -> Result<Vec<u8>, EditError> {
    let mut session = EditSession::load(bytes.clone(), password)?;
    session.set_author(author);
    session.set_subject(subject);
    let changes: Vec<EditChange> = annots
        .into_iter()
        .map(|a| EditChange {
            key: None,
            after: Some(a),
        })
        .collect();
    session.apply_group(&changes)?;
    let tail = session.tail()?;
    if tail.text_readable {
        return Err(EditError::TextReadable);
    }
    let mut out = bytes;
    out.extend_from_slice(&tail.bytes);
    Ok(out)
}

#[cfg(test)]
#[path = "compare_comments_tests.rs"]
mod tests;
