//! Compare Documents (#124): the text of two documents compared as two sequences of words, so a
//! page that was inserted is one run of added words and text that moved over a page break stays
//! equal. This module holds the words of a page, the model of the result and what happens to the
//! raw difference of `compare_diff.rs` (hyphens, the best place of an edit, whole pages, joining).
//! Pure: the window and the thread that reads the pages are in `app/dialogs/compare.rs`. The visual
//! mode for scans (#201) gives the same result type, see `compare_visual.rs`.

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;

use crate::compare_diff::{Edit, diff};
pub use crate::compare_visual_model::Visual;
use crate::pdf::text::{LINE_HYPHEN, PageText, TextDir, TextRect};
use crate::textflow_edges::{PageData, page_data, running_rects};

/// Two equal words or fewer between two changes join them into one entry.
const JOIN_GAP: usize = 2;

/// A word of a document with where it stands.
#[derive(Clone, Debug)]
pub struct Word {
    /// The word as the page shows it (a line hyphen written as `-`).
    pub text: String,
    /// What is compared: no line hyphen, no soft hyphen, ligatures written out.
    key: String,
    /// The same with the line hyphen read as a real `-`; only for a word that was divided.
    dashed: Option<String>,
    pub page: usize,
    /// The boxes of its lines (two for a word divided over a line).
    pub rects: Vec<TextRect>,
    /// The way the text runs in each of the boxes (parallel to `rects`).
    pub dirs: Vec<TextDir>,
    /// The word is the first on its line.
    pub line_start: bool,
}

impl Word {
    /// The place that tells whether the word is in a running header.
    fn centre(&self) -> Option<(f32, f32)> {
        let r = self.rects.first()?;
        Some(((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0))
    }
}

/// The words of a page, in reading order. A word ends at white space and at the line breaks the
/// engine generates; a word divided at the end of a line stays one word.
pub fn words(page: &PageText, index: usize) -> Vec<Word> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    let mut line_start = true;
    let close = |from: usize, to: usize, line_start: &mut bool, out: &mut Vec<Word>| {
        if let Some(word) = make_word(page, from, to, index, *line_start) {
            out.push(word);
            *line_start = false;
        }
    };
    for (i, c) in page.chars.iter().enumerate() {
        let separator = c.ch != LINE_HYPHEN && (c.ch.is_whitespace() || c.ch.is_control());
        if !separator {
            start.get_or_insert(i);
            continue;
        }
        if let Some(from) = start.take() {
            close(from, i - 1, &mut line_start, &mut out);
        }
        if matches!(c.ch, '\r' | '\n') {
            line_start = true;
        }
    }
    if let Some(from) = start {
        close(from, page.chars.len() - 1, &mut line_start, &mut out);
    }
    out
}

fn make_word(
    page: &PageText,
    from: usize,
    to: usize,
    index: usize,
    line_start: bool,
) -> Option<Word> {
    let (mut text, mut key, mut dashed) = (String::new(), String::new(), String::new());
    let mut divided = false;
    for c in &page.chars[from..=to] {
        match c.ch {
            LINE_HYPHEN => {
                text.push('-');
                dashed.push('-');
                divided = true;
            }
            '\u{ad}' => {}
            ch => {
                text.push(ch);
                let before = key.len();
                push_key(&mut key, ch);
                dashed.push_str(&key[before..]);
            }
        }
    }
    if key.is_empty() {
        return None;
    }
    let lines = page.lines(from, to);
    Some(Word {
        text,
        key,
        dashed: divided.then_some(dashed),
        page: index,
        rects: lines.iter().map(|l| l.rect).collect(),
        dirs: lines.iter().map(|l| l.dir).collect(),
        line_start,
    })
}

/// A letter as it is compared: the ligatures of the presentation forms are written out.
fn push_key(key: &mut String, ch: char) {
    match ch {
        '\u{fb00}' => key.push_str("ff"),
        '\u{fb01}' => key.push_str("fi"),
        '\u{fb02}' => key.push_str("fl"),
        '\u{fb03}' => key.push_str("ffi"),
        '\u{fb04}' => key.push_str("ffl"),
        '\u{fb05}' | '\u{fb06}' => key.push_str("st"),
        ch => key.push(ch),
    }
}

/// The words of one document with the page borders.
#[derive(Clone, Debug, Default)]
pub struct DocWords {
    pub words: Vec<Word>,
    /// The index of the first word of every page, and the number of words at the end.
    pub page_start: Vec<usize>,
    /// Pages without any text: they were not compared.
    pub empty_pages: usize,
}

impl DocWords {
    /// The words of a page.
    pub fn page_words(&self, page: usize) -> Range<usize> {
        match (self.page_start.get(page), self.page_start.get(page + 1)) {
            (Some(a), Some(b)) => *a..*b,
            _ => 0..0,
        }
    }

    /// The pages a range of words touches; for an empty range the page of the place.
    fn pages_of(&self, range: &Range<usize>) -> Range<usize> {
        if let (Some(first), Some(last)) = (
            self.words.get(range.start),
            range.end.checked_sub(1).and_then(|i| self.words.get(i)),
        ) && !range.is_empty()
        {
            return first.page..last.page + 1;
        }
        let page = match range.start.checked_sub(1).and_then(|i| self.words.get(i)) {
            Some(word) => word.page,
            None => self.words.get(range.start).map_or(0, |w| w.page),
        };
        page..page + 1
    }
}

/// Collects the pages one after the other; the running lines can only be told when all pages are
/// known, so the words wait until [`WordsBuilder::finish`].
#[derive(Default)]
pub struct WordsBuilder {
    pages: Vec<Vec<Word>>,
    data: Vec<PageData>,
}

impl WordsBuilder {
    /// Adds the next page with its size in points (as the text boxes are given).
    pub fn add_page(&mut self, text: &PageText, size: Option<(f32, f32)>) {
        let index = self.pages.len();
        self.pages.push(words(text, index));
        // Only worth keeping when the running lines are searched for; cheap next to the reading.
        self.data.push(page_data(text, size));
    }

    /// The words of the document; with `leave_out_edges` those in running headers, footers and
    /// page numbers are left out.
    pub fn finish(self, leave_out_edges: bool) -> DocWords {
        let empty_pages = self.pages.iter().filter(|p| p.is_empty()).count();
        let edges = if leave_out_edges {
            running_rects(&self.data)
        } else {
            Vec::new()
        };
        let mut doc = DocWords {
            empty_pages,
            ..DocWords::default()
        };
        for (n, mut page) in self.pages.into_iter().enumerate() {
            if let Some(rects) = edges.get(n).filter(|r| !r.is_empty()) {
                page.retain(|w| {
                    !w.centre().is_some_and(|(x, y)| {
                        rects
                            .iter()
                            .any(|r| x >= r.x0 && x <= r.x1 && y >= r.y0 && y <= r.y1)
                    })
                });
            }
            doc.page_start.push(doc.words.len());
            doc.words.append(&mut page);
        }
        doc.page_start.push(doc.words.len());
        doc
    }
}

/// Reads the words of a document page by page: `text` gives the text of a page (an error stops
/// the reading), `size` its size in points, `progress` is told after every page.
pub fn read_words(
    pages: usize,
    size: impl Fn(usize) -> Option<(f32, f32)>,
    mut text: impl FnMut(usize) -> Result<PageText, CompareError>,
    leave_out_edges: bool,
    mut progress: impl FnMut(usize),
) -> Result<DocWords, CompareError> {
    let mut builder = WordsBuilder::default();
    for page in 0..pages {
        builder.add_page(&text(page)?, size(page));
        progress(page + 1);
    }
    Ok(builder.finish(leave_out_edges))
}

/// What kind of difference an entry is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Added,
    Removed,
    Changed,
    /// One or more whole pages that only the newer document has.
    PagesAdded,
    PagesRemoved,
}

/// The two documents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Older,
    Newer,
}

/// One entry of the result: words `a` of the older document became words `b` of the newer one
/// (one of them may be empty: the place is then between two words).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub kind: Kind,
    pub a: Range<usize>,
    pub b: Range<usize>,
    /// The pages (0-based, end exclusive) each side lies on; for an empty side the page of the place.
    pub a_pages: Range<usize>,
    pub b_pages: Range<usize>,
}

/// Why there is no result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareError {
    /// Neither document has any text (scans need OCR first).
    NoText,
    Cancelled,
}

/// The result: both documents' words and the changes in order.
#[derive(Clone, Debug)]
pub struct Comparison {
    pub older: DocWords,
    pub newer: DocWords,
    pub changes: Vec<Change>,
    /// Headers, footers and page numbers were left out.
    pub left_out_edges: bool,
    /// Set when the pages were compared by their looks (#201); the words are then empty.
    pub visual: Option<Visual>,
}

/// How many entries of each kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub added: usize,
    pub removed: usize,
    pub changed: usize,
    pub pages_added: usize,
    pub pages_removed: usize,
}

/// A rectangle of the overlay on a page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mark {
    pub rect: TextRect,
    pub kind: Kind,
    /// The index of the change.
    pub change: usize,
    /// The side is empty here: only the place is marked (the rectangle has no width).
    pub caret: bool,
}

/// Compares two documents; `cancelled` is asked now and then.
pub fn compare(
    older: DocWords,
    newer: DocWords,
    left_out_edges: bool,
    cancelled: &dyn Fn() -> bool,
) -> Result<Comparison, CompareError> {
    if older.words.is_empty() && newer.words.is_empty() {
        return Err(CompareError::NoText);
    }
    let mut ids: HashMap<&str, u32> = HashMap::new();
    let ka = intern(&mut ids, &older.words);
    let kb = intern(&mut ids, &newer.words);
    let mut edits = diff(&ka, &kb, cancelled).ok_or(CompareError::Cancelled)?;
    edits.retain(|e| !divided_word_pair(e, &older, &newer));
    let edits = slide(edits, &ka, &kb, &older, &newer);
    let pieces = whole_pages(edits, &older, &newer);
    let changes = join(pieces, &older, &newer);
    Ok(Comparison {
        older,
        newer,
        changes,
        left_out_edges,
        visual: None,
    })
}

/// A number for every distinct word, the same on both sides.
fn intern<'a>(ids: &mut HashMap<&'a str, u32>, words: &'a [Word]) -> Vec<u32> {
    words
        .iter()
        .map(|w| {
            let next = ids.len() as u32;
            *ids.entry(w.key.as_str()).or_insert(next)
        })
        .collect()
}

/// One word against one word that differ only in a hyphen at a line end (`well-` / `known` is
/// `well-known` and not `wellknown`): equal.
fn divided_word_pair(e: &Edit, older: &DocWords, newer: &DocWords) -> bool {
    if e.a.len() != 1 || e.b.len() != 1 {
        return false;
    }
    let (a, b) = (&older.words[e.a.start], &newer.words[e.b.start]);
    a.dashed.as_deref() == Some(b.key.as_str()) || b.dashed.as_deref() == Some(a.key.as_str())
}

/// How good a place between word `x - 1` and word `x` is for the border of a change: 3 at the
/// start of a page, 2 at the start of a line, 1 after the end of a sentence.
fn quality(doc: &DocWords, x: usize) -> u8 {
    let (Some(before), Some(after)) = (
        x.checked_sub(1).and_then(|i| doc.words.get(i)),
        doc.words.get(x),
    ) else {
        return 3;
    };
    if after.page != before.page {
        3
    } else if after.line_start {
        2
    } else if before.text.ends_with(['.', '!', '?', ':']) {
        1
    } else {
        0
    }
}

/// `x [a x] y` and `[x a] x y` are the same insertion; takes it to the place that looks best
/// (a page start, then a line start, then after the end of a sentence). Without this an
/// inserted page would take the first word of the next one.
fn slide(
    mut edits: Vec<Edit>,
    ka: &[u32],
    kb: &[u32],
    older: &DocWords,
    newer: &DocWords,
) -> Vec<Edit> {
    for i in 0..edits.len() {
        let (pa, pb) = if i > 0 {
            (edits[i - 1].a.end, edits[i - 1].b.end)
        } else {
            (0, 0)
        };
        let (na, nb) = edits
            .get(i + 1)
            .map_or((ka.len(), kb.len()), |e| (e.a.start, e.b.start));
        let e = edits[i].clone();
        // The side that has the words; the other one only has a place.
        let (keys, doc, own, place, own_limits, other_limits) = if e.a.is_empty() && !e.b.is_empty()
        {
            (kb, newer, e.b.clone(), e.a.start, (pb, nb), (pa, na))
        } else if e.b.is_empty() && !e.a.is_empty() {
            (ka, older, e.a.clone(), e.b.start, (pa, na), (pb, nb))
        } else {
            continue;
        };
        let mut left = 0;
        while own.start - left > own_limits.0
            && place - left > other_limits.0
            && keys[own.start - left - 1] == keys[own.end - left - 1]
        {
            left += 1;
        }
        let mut right = 0;
        while own.end + right < own_limits.1
            && place + right < other_limits.1
            && keys[own.start + right] == keys[own.end + right]
        {
            right += 1;
        }
        let score = |shift: isize| {
            quality(doc, own.start.wrapping_add_signed(shift))
                + quality(doc, own.end.wrapping_add_signed(shift))
        };
        // The nearest of the best places.
        let mut best = (score(0), 0isize);
        for distance in 1..=left.max(right) as isize {
            for shift in [-distance, distance] {
                let reachable = if shift < 0 {
                    distance <= left as isize
                } else {
                    distance <= right as isize
                };
                if reachable && score(shift) > best.0 {
                    best = (score(shift), shift);
                }
            }
        }
        let shift = best.1;
        let moved =
            |r: &Range<usize>| r.start.wrapping_add_signed(shift)..r.end.wrapping_add_signed(shift);
        edits[i] = Edit {
            a: moved(&e.a),
            b: moved(&e.b),
        };
    }
    // A slid edit may touch the one before it.
    let mut joined: Vec<Edit> = Vec::with_capacity(edits.len());
    for e in edits {
        match joined.last_mut() {
            Some(last) if last.a.end == e.a.start && last.b.end == e.b.start => {
                last.a.end = e.a.end;
                last.b.end = e.b.end;
            }
            _ => joined.push(e),
        }
    }
    joined
}

/// An edit on its way to a change; `pages` is set for whole pages.
struct Piece {
    edit: Edit,
    pages: Option<Kind>,
}

/// Cuts the pure insertions and deletions at the page borders: the pages they cover completely
/// become one run of whole pages, what is left over stays an ordinary change.
fn whole_pages(edits: Vec<Edit>, older: &DocWords, newer: &DocWords) -> Vec<Piece> {
    let mut out = Vec::with_capacity(edits.len());
    for edit in edits {
        let (doc, own, whole) = if edit.a.is_empty() {
            (newer, edit.b.clone(), Kind::PagesAdded)
        } else if edit.b.is_empty() {
            (older, edit.a.clone(), Kind::PagesRemoved)
        } else {
            out.push(Piece { edit, pages: None });
            continue;
        };
        let covered: Vec<usize> = (doc.words[own.start].page..=doc.words[own.end - 1].page)
            .filter(|p| {
                let w = doc.page_words(*p);
                !w.is_empty() && own.start <= w.start && w.end <= own.end
            })
            .collect();
        let (Some(first), Some(last)) = (covered.first(), covered.last()) else {
            out.push(Piece { edit, pages: None });
            continue;
        };
        let (from, to) = (doc.page_words(*first).start, doc.page_words(*last).end);
        // The same cut on the side that only has a place.
        let cut = |r: Range<usize>| -> Edit {
            if edit.a.is_empty() {
                Edit {
                    a: edit.a.clone(),
                    b: r,
                }
            } else {
                Edit {
                    a: r,
                    b: edit.b.clone(),
                }
            }
        };
        if own.start < from {
            out.push(Piece {
                edit: cut(own.start..from),
                pages: None,
            });
        }
        out.push(Piece {
            edit: cut(from..to),
            pages: Some(whole),
        });
        if to < own.end {
            out.push(Piece {
                edit: cut(to..own.end),
                pages: None,
            });
        }
    }
    out
}

/// Joins changes that have at most [`JOIN_GAP`] equal words between them, so an edited sentence
/// is one entry; whole pages stay as they are. Makes the entries.
fn join(pieces: Vec<Piece>, older: &DocWords, newer: &DocWords) -> Vec<Change> {
    let mut merged: Vec<Piece> = Vec::with_capacity(pieces.len());
    for piece in pieces {
        match merged.last_mut() {
            Some(last)
                if last.pages.is_none()
                    && piece.pages.is_none()
                    && piece.edit.a.start - last.edit.a.end <= JOIN_GAP =>
            {
                last.edit.a.end = piece.edit.a.end;
                last.edit.b.end = piece.edit.b.end;
            }
            _ => merged.push(piece),
        }
    }
    merged
        .into_iter()
        .map(|Piece { edit, pages }| {
            let kind = pages.unwrap_or(match (edit.a.is_empty(), edit.b.is_empty()) {
                (true, _) => Kind::Added,
                (_, true) => Kind::Removed,
                _ => Kind::Changed,
            });
            Change {
                kind,
                a_pages: older.pages_of(&edit.a),
                b_pages: newer.pages_of(&edit.b),
                a: edit.a,
                b: edit.b,
            }
        })
        .collect()
}

impl Comparison {
    pub fn doc(&self, side: Side) -> &DocWords {
        match side {
            Side::Older => &self.older,
            Side::Newer => &self.newer,
        }
    }

    pub fn words_of(&self, change: &Change, side: Side) -> &[Word] {
        let range = match side {
            Side::Older => &change.a,
            Side::Newer => &change.b,
        };
        &self.doc(side).words[range.clone()]
    }

    /// The pages of a change on one side.
    pub fn pages_of<'a>(&self, change: &'a Change, side: Side) -> &'a Range<usize> {
        match side {
            Side::Older => &change.a_pages,
            Side::Newer => &change.b_pages,
        }
    }

    /// The words of one side of a change as text (empty for an empty side), cut to `max` letters
    /// with an ellipsis. Only the words needed are looked at: a change can be a whole document and
    /// the list asks in every frame.
    pub fn text_of(&self, change: &Change, side: Side, max: usize) -> String {
        let mut out = String::new();
        let mut letters = 0;
        for word in self.words_of(change, side) {
            let space = (letters > 0).then_some(' ');
            for ch in space.into_iter().chain(word.text.chars()) {
                if letters == max {
                    out.push('…');
                    return out;
                }
                out.push(ch);
                letters += 1;
            }
        }
        out
    }

    pub fn counts(&self) -> Counts {
        let mut n = Counts::default();
        for c in &self.changes {
            match c.kind {
                Kind::Added => n.added += 1,
                Kind::Removed => n.removed += 1,
                Kind::Changed => n.changed += 1,
                Kind::PagesAdded => n.pages_added += 1,
                Kind::PagesRemoved => n.pages_removed += 1,
            }
        }
        n
    }

    /// Where a change is on one side: the page and the first box of its words, or the thin
    /// caret box at its place when that side is empty.
    pub fn place(&self, change: &Change, side: Side) -> Option<(usize, TextRect)> {
        let doc = self.doc(side);
        let range = match side {
            Side::Older => &change.a,
            Side::Newer => &change.b,
        };
        if !range.is_empty() {
            let word = doc.words[range.clone()]
                .iter()
                .find(|w| !w.rects.is_empty())?;
            return Some((word.page, word.rects[0]));
        }
        let before = range.start.checked_sub(1).and_then(|i| doc.words.get(i));
        if let Some((word, rect)) = before.and_then(|w| Some((w, w.rects.last()?))) {
            let x = rect.x1;
            return Some((
                word.page,
                TextRect {
                    x0: x,
                    x1: x,
                    y0: rect.y0,
                    y1: rect.y1,
                },
            ));
        }
        let word = doc.words.get(range.start)?;
        let rect = word.rects.first()?;
        Some((
            word.page,
            TextRect {
                x0: rect.x0,
                x1: rect.x0,
                y0: rect.y0,
                y1: rect.y1,
            },
        ))
    }

    /// The marks of one side by page, the rectangles of neighbouring words on a line joined.
    pub fn marks(&self, side: Side) -> BTreeMap<usize, Vec<Mark>> {
        if let Some(visual) = &self.visual {
            return self.visual_marks(visual, side);
        }
        let mut out: BTreeMap<usize, Vec<Mark>> = BTreeMap::new();
        for (n, change) in self.changes.iter().enumerate() {
            let words = self.words_of(change, side);
            if words.is_empty() {
                if let Some((page, rect)) = self.place(change, side) {
                    out.entry(page).or_default().push(Mark {
                        rect,
                        kind: change.kind,
                        change: n,
                        caret: true,
                    });
                }
                continue;
            }
            for word in words {
                for rect in &word.rects {
                    let marks = out.entry(word.page).or_default();
                    match marks.last_mut() {
                        Some(last)
                            if last.change == n && !last.caret && same_line(&last.rect, rect) =>
                        {
                            last.rect = last.rect.union(rect);
                        }
                        _ => marks.push(Mark {
                            rect: *rect,
                            kind: change.kind,
                            change: n,
                            caret: false,
                        }),
                    }
                }
            }
        }
        out
    }
}

/// `b` continues `a` on the same line (the gap is about a space).
fn same_line(a: &TextRect, b: &TextRect) -> bool {
    let overlap = a.y1.min(b.y1) - a.y0.max(b.y0);
    let height = (a.y1 - a.y0).min(b.y1 - b.y0);
    overlap > 0.5 * height && b.x0 - a.x1 < height && b.x0 >= a.x0
}

#[cfg(test)]
#[path = "compare_tests.rs"]
mod tests;
