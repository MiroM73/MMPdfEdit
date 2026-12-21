//! The text flow of a document (#121): the characters of the pages with their boxes become lines,
//! the lines become paragraphs, headings and list items in reading order. Pure functions; the
//! writers of HTML, RTF and Word are in `textflow_write.rs`.
//!
//! The analysis is deliberately small: it knows lines, columns (a vertical gutter free of text),
//! paragraph breaks (spacing, indentation, a short last line), headings by the size of the
//! letters, bullets and numbers, and words divided at the end of a line. Pictures, tables,
//! bold / italic and running headers are not recognised (`docs/convert-to-word.md`).
//!
//! All coordinates are those of [`PageText`]: points, y down.

use crate::pdf::text::{LINE_HYPHEN, PageText, TextDir, TextRect};

/// A line on the page: its text without the line break and the box of its letters.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub text: String,
    pub rect: TextRect,
    /// The typical height of the letters (the median of their boxes).
    pub size: f32,
    /// The line ended with a hyphen PDFium reported ([`LINE_HYPHEN`]): a word is perhaps divided.
    pub hyphen: bool,
}

impl Line {
    fn centre_y(&self) -> f32 {
        (self.rect.y0 + self.rect.y1) / 2.0
    }
}

/// What a block of the flow is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Paragraph,
    /// A heading of level 1 (the largest letters) to 3.
    Heading(u8),
    /// An item of a list; the bullet or the number is in [`Block::marker`].
    Item,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    pub kind: Kind,
    /// The bullet or number of an item (`•`, `3.`, `b)`), empty for the other kinds.
    pub marker: String,
    pub text: String,
    /// The text ends with a hyphen at the end of a line (a word divided over a column or a page).
    pub hyphen: bool,
}

/// The result: the blocks of all pages in reading order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Flow {
    pub blocks: Vec<Block>,
    /// Pages without any text (a scan that was not recognised): they are not in the flow.
    pub empty_pages: usize,
}

impl Flow {
    /// No text on any page.
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }
}

/// The lines of one column (or of one single-column stretch) of a page, top to bottom.
type Region = Vec<Line>;

/// Collects the pages one after the other (the size of the body text is the one of the whole
/// document, so a page with a few big letters does not make them the body).
#[derive(Default)]
pub struct FlowBuilder {
    regions: Vec<Region>,
    empty_pages: usize,
}

impl FlowBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds the next page.
    pub fn add_page(&mut self, page: &PageText) {
        let lines = page_lines(page);
        if lines.is_empty() {
            self.empty_pages += 1;
            return;
        }
        self.regions.extend(reading_order(lines));
    }

    pub fn finish(self) -> Flow {
        let body = body_size(&self.regions);
        let mut blocks: Vec<Block> = Vec::new();
        for region in &self.regions {
            let mut found = Vec::new();
            region_blocks(region, body, &mut found);
            let mut found = found.into_iter();
            if let Some(first) = found.next() {
                match blocks.last_mut() {
                    Some(last) => {
                        if let Some(first) = continue_paragraph(last, first) {
                            blocks.push(first);
                        }
                    }
                    None => blocks.push(first),
                }
            }
            blocks.extend(found);
        }
        Flow {
            blocks,
            empty_pages: self.empty_pages,
        }
    }
}

/// The flow of pages given at once (tests, small jobs).
#[cfg(test)]
pub fn analyse(pages: &[PageText]) -> Flow {
    let mut builder = FlowBuilder::new();
    for page in pages {
        builder.add_page(page);
    }
    builder.finish()
}

fn median(values: &mut [f32]) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f32::total_cmp);
    values[values.len() / 2]
}

/// The line under construction.
#[derive(Default)]
struct Pending {
    text: String,
    rect: Option<TextRect>,
    heights: Vec<f32>,
    hyphen: bool,
}

impl Pending {
    /// Only a bullet or a number so far: the gap after it is not a column gap.
    fn is_marker_only(&self) -> bool {
        let t = self.text.trim();
        !t.is_empty() && t.chars().count() <= 4 && marker_len(&format!("{t} x")).is_some()
    }
}

/// Splits the characters into lines: at a line break PDFium generated, where the next letter is
/// on another line, jumps back, or is far to the right (the other column of an interleaved
/// stream). Letters that run another way than to the right are not part of the flow.
fn page_lines(page: &PageText) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    let mut cur = Pending::default();
    let flush = |cur: &mut Pending, lines: &mut Vec<Line>| {
        let pending = std::mem::take(cur);
        let text = pending
            .text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if text.is_empty() {
            return;
        }
        let mut heights = pending.heights;
        let size = median(&mut heights);
        let rect = pending.rect.unwrap_or_else(|| {
            // Letters without a box: below the previous line, so the order is kept.
            let (x0, x1, y) = lines
                .last()
                .map_or((0.0, 1.0, 0.0), |l| (l.rect.x0, l.rect.x1, l.rect.y1));
            TextRect {
                x0,
                y0: y,
                x1,
                y1: y + 10.0,
            }
        });
        let size = if size > 0.0 { size } else { rect.y1 - rect.y0 };
        lines.push(Line {
            text,
            rect,
            size,
            hyphen: pending.hyphen,
        });
    };
    for c in &page.chars {
        if c.dir != TextDir::Right {
            continue;
        }
        match c.ch {
            '\r' | '\n' => flush(&mut cur, &mut lines),
            LINE_HYPHEN => {
                cur.hyphen = true;
                flush(&mut cur, &mut lines);
            }
            ch => {
                let ch = if ch == '\t' || (ch.is_whitespace() && !ch.is_control()) {
                    ' '
                } else if ch.is_control() || ch == '\u{fffe}' || ch == '\u{ffff}' {
                    continue;
                } else {
                    ch
                };
                // A space (also one with a box) joins the words without moving the box.
                if ch == ' ' || c.rect.is_empty() {
                    cur.text.push(ch);
                    continue;
                }
                let r = c.rect;
                let h = r.y1 - r.y0;
                if let Some(line) = cur.rect {
                    let line_h = line.y1 - line.y0;
                    let overlap = line.y1.min(r.y1) - line.y0.max(r.y0);
                    let big = line_h.max(h);
                    let gap = r.x0 - line.x1;
                    let other_line = overlap < 0.4 * line_h.min(h);
                    let back = gap < -0.5 * big;
                    let far = gap > 1.2 * big && !cur.is_marker_only();
                    if other_line || back || far {
                        flush(&mut cur, &mut lines);
                    } else if gap > 0.3 * big && !cur.text.ends_with(' ') {
                        cur.text.push(' ');
                    }
                }
                cur.text.push(ch);
                cur.heights.push(h);
                cur.rect = Some(cur.rect.map_or(r, |l| l.union(&r)));
            }
        }
    }
    flush(&mut cur, &mut lines);
    lines
}

/// A bullet or number at the start of `text` followed by a space: the length of the marker in
/// bytes (`•`, `12.`, `3)`, `b)`).
pub fn marker_len(text: &str) -> Option<usize> {
    let mut chars = text.char_indices();
    let (_, first) = chars.next()?;
    if "•◦▪■●○·‣⁃–—-*".contains(first) {
        let n = first.len_utf8();
        return text[n..].starts_with(' ').then_some(n);
    }
    if first.is_ascii_digit() {
        let digits = text.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 3 {
            return None;
        }
        let rest = &text[digits..];
        return (rest.starts_with(". ") || rest.starts_with(") ")).then_some(digits + 1);
    }
    if first.is_ascii_alphabetic() && text[1..].starts_with(") ") {
        return Some(2);
    }
    None
}

/// Puts the lines of a page in reading order, in regions: a stretch with columns gives one region
/// per column, everything else (also headings across the columns) is one region.
fn reading_order(mut lines: Vec<Line>) -> Vec<Region> {
    lines.sort_by(|a, b| {
        a.centre_y()
            .total_cmp(&b.centre_y())
            .then(a.rect.x0.total_cmp(&b.rect.x0))
    });
    let mut sizes: Vec<f32> = lines.iter().map(|l| l.size).collect();
    let gutter = (1.2 * median(&mut sizes)).max(6.0);
    let cuts = find_gutters(&lines, gutter);
    if cuts.is_empty() {
        return vec![join_rows(lines)];
    }
    // A line crosses a gutter when it has text on both sides of its cut.
    let crosses = |l: &Line| cuts.iter().any(|c| l.rect.x0 < *c && l.rect.x1 > *c);
    let mut out: Vec<Region> = Vec::new();
    let mut columns: Vec<Region> = vec![Vec::new(); cuts.len() + 1];
    let mut wide: Region = Vec::new();
    for line in lines {
        if crosses(&line) {
            // A heading across the columns ends the stretch of columns before it.
            out.extend(
                columns
                    .iter_mut()
                    .map(std::mem::take)
                    .filter(|c| !c.is_empty()),
            );
            wide.push(line);
        } else {
            if !wide.is_empty() {
                out.push(std::mem::take(&mut wide));
            }
            let at = cuts.iter().filter(|c| **c <= line.rect.x0).count();
            columns[at].push(line);
        }
    }
    out.extend(columns.into_iter().filter(|c| !c.is_empty()));
    if !wide.is_empty() {
        out.push(wide);
    }
    out.into_iter().map(join_rows).collect()
}

/// The vertical gutters of a page, as the x of their cuts: ranges at least `gutter` wide that
/// (almost) no line crosses, with two lines at least on each side. A few lines may cross (a
/// heading over the columns, a caption): they are not part of the columns.
fn find_gutters(lines: &[Line], gutter: f32) -> Vec<f32> {
    if lines.len() < 4 {
        return Vec::new();
    }
    let allowed = (lines.len() / 4).max(1);
    let mut marks: Vec<f32> = lines.iter().flat_map(|l| [l.rect.x0, l.rect.x1]).collect();
    marks.sort_by(f32::total_cmp);
    marks.dedup();
    // The ranges of low coverage; the cut is the middle of the emptiest stretch of a range.
    let mut found: Vec<f32> = Vec::new();
    let mut open: Vec<(f32, f32, usize)> = Vec::new();
    let close = |open: &mut Vec<(f32, f32, usize)>, found: &mut Vec<f32>| {
        let (Some(first), Some(last)) = (open.first(), open.last()) else {
            return;
        };
        let (s, e) = (first.0, last.1);
        let left = lines.iter().filter(|l| l.rect.x1 <= s + 0.5).count();
        let right = lines.iter().filter(|l| l.rect.x0 >= e - 0.5).count();
        if e - s >= gutter && left >= 2 && right >= 2 && 2 * (left + right) >= lines.len() {
            let least = open.iter().map(|o| o.2).min().unwrap_or(0);
            let (mut best, mut run): ((f32, f32), Option<f32>) = ((s, s), None);
            for o in open.iter() {
                if o.2 == least {
                    let from = *run.get_or_insert(o.0);
                    if o.1 - from > best.1 - best.0 {
                        best = (from, o.1);
                    }
                } else {
                    run = None;
                }
            }
            found.push((best.0 + best.1) / 2.0);
        }
        open.clear();
    };
    for pair in marks.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let covering = lines
            .iter()
            .filter(|l| l.rect.x0 < b && l.rect.x1 > a)
            .count();
        if covering <= allowed {
            open.push((a, b, covering));
        } else {
            close(&mut open, &mut found);
        }
    }
    close(&mut open, &mut found);
    found
}

/// Lines on the same row of one region (the pieces of a line that were cut at a wide gap, the
/// cells of a table row) are one line again; the columns were told apart before.
fn join_rows(lines: Vec<Line>) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::with_capacity(lines.len());
    for line in lines {
        if let Some(prev) = out.last_mut() {
            let overlap = prev.rect.y1.min(line.rect.y1) - prev.rect.y0.max(line.rect.y0);
            let small = (prev.rect.y1 - prev.rect.y0).min(line.rect.y1 - line.rect.y0);
            if overlap > 0.6 * small && line.rect.x0 >= prev.rect.x1 {
                prev.text.push_str("  ");
                prev.text.push_str(&line.text);
                prev.rect = prev.rect.union(&line.rect);
                prev.hyphen = line.hyphen;
                continue;
            }
        }
        out.push(line);
    }
    out
}

/// The usual size of the letters of the document: the median over all letters of the lines.
fn body_size(regions: &[Region]) -> f32 {
    let mut sizes: Vec<f32> = Vec::new();
    for line in regions.iter().flatten() {
        // A line counts as often as it has letters, so a few big headings do not decide.
        let n = line.text.chars().count().div_ceil(8).max(1);
        sizes.extend(std::iter::repeat_n(line.size, n));
    }
    median(&mut sizes)
}

/// The level of a heading for the size of its letters, `None` for the body text.
fn heading_level(size: f32, body: f32, text: &str) -> Option<u8> {
    if body <= 0.0 || text.chars().count() > 200 {
        return None;
    }
    let ratio = size / body;
    if ratio >= 1.6 {
        Some(1)
    } else if ratio >= 1.35 {
        Some(2)
    } else if ratio >= 1.18 {
        Some(3)
    } else {
        None
    }
}

/// Paragraphs, headings and items of one region.
fn region_blocks(region: &Region, body: f32, out: &mut Vec<Block>) {
    if region.is_empty() {
        return;
    }
    let left = region.iter().map(|l| l.rect.x0).fold(f32::MAX, f32::min);
    let right = region.iter().map(|l| l.rect.x1).fold(f32::MIN, f32::max);
    let usual = w_size(region);
    let mut pitches: Vec<f32> = region
        .windows(2)
        .map(|w| w[1].centre_y() - w[0].centre_y())
        .filter(|p| *p > 0.5 * usual && *p < 3.0 * usual)
        .collect();
    let pitch = if pitches.is_empty() {
        1.25 * usual
    } else {
        // The lower quartile: the gaps between paragraphs are the long ones.
        pitches.sort_by(f32::total_cmp);
        pitches[pitches.len() / 4]
    };

    let mut current: Option<(Kind, String, String, &Line)> = None;
    for line in region {
        let level = heading_level(line.size, body, &line.text);
        let marker = if level.is_none() {
            marker_len(&line.text)
        } else {
            None
        };
        let starts = match &current {
            None => true,
            Some((kind, _, _, prev)) => {
                let pitch_now = line.centre_y() - prev.centre_y();
                let same_kind = match (kind, level) {
                    (Kind::Heading(a), Some(b)) => *a == b,
                    (Kind::Heading(_), None) | (_, Some(_)) => false,
                    _ => true,
                };
                let indented = *kind != Kind::Item
                    && prev.rect.x0 - left <= 0.4 * line.size
                    && line.rect.x0 - left > 0.8 * line.size;
                let short = right - left > 0.0
                    && prev.rect.x1 < right - 0.25 * (right - left)
                    && !prev.hyphen
                    && !matches!(kind, Kind::Heading(_));
                // The lines of a heading stand further apart than the body lines do.
                let gap = if matches!(kind, Kind::Heading(_)) {
                    pitch_now > 1.4 * prev.size
                } else {
                    pitch_now > 1.35 * pitch
                };
                !same_kind || marker.is_some() || gap || indented || short
            }
        };
        if starts {
            if let Some((kind, marker, text, last)) = current.take() {
                out.push(Block {
                    kind,
                    marker,
                    text,
                    hyphen: last.hyphen,
                });
            }
            let (kind, marker_text, text) = match (level, marker) {
                (Some(l), _) => (Kind::Heading(l), String::new(), line.text.clone()),
                (None, Some(n)) => (
                    Kind::Item,
                    line.text[..n].to_owned(),
                    line.text[n..].trim_start().to_owned(),
                ),
                (None, None) => (Kind::Paragraph, String::new(), line.text.clone()),
            };
            current = Some((kind, marker_text, text, line));
        } else if let Some((_, _, text, prev)) = current.as_mut() {
            join_line(text, prev, line);
            *prev = line;
        }
    }
    if let Some((kind, marker, text, last)) = current {
        out.push(Block {
            kind,
            marker,
            text,
            hyphen: last.hyphen,
        });
    }
}

/// Joins `next` to `last` when the paragraph went on over the end of a column or a page: the
/// last one is not finished (a divided word, or no end of a sentence) and the next one starts
/// with a lower-case letter. Gives `next` back when they are separate.
fn continue_paragraph(last: &mut Block, next: Block) -> Option<Block> {
    let starts_lower = next.text.chars().next().is_some_and(char::is_lowercase);
    let finished = last
        .text
        .trim_end()
        .ends_with(['.', '!', '?', ':', ';', '"', '”', '’', ')', '…']);
    if last.kind != Kind::Paragraph
        || next.kind != Kind::Paragraph
        || !starts_lower
        || (finished && !last.hyphen)
    {
        return Some(next);
    }
    if last.hyphen {
        // Divided word: PDFium's hyphen is dropped before a lower-case letter, which this is.
    } else if !last.text.ends_with('-') {
        last.text.push(' ');
    }
    last.text.push_str(&next.text);
    last.hyphen = next.hyphen;
    None
}

/// The usual size of the letters of the region.
fn w_size(region: &Region) -> f32 {
    let mut sizes: Vec<f32> = region.iter().map(|l| l.size).collect();
    median(&mut sizes).max(1.0)
}

/// Appends the next line to the text of a paragraph: with a space, or without when a word was
/// divided at the end of the line (the hyphen goes then).
fn join_line(text: &mut String, prev: &Line, next: &Line) {
    let starts_lower = next.text.chars().next().is_some_and(char::is_lowercase);
    if prev.hyphen {
        // PDFium reports the hyphen of a word divided in two as well as a real one.
        if !starts_lower {
            text.push('-');
        }
    } else if text.ends_with('-')
        && text.chars().rev().nth(1).is_some_and(char::is_alphabetic)
        && next.text.chars().next().is_some_and(char::is_alphanumeric)
    {
        // A hyphen in the text itself stays (a compound word may be written so).
    } else {
        text.push(' ');
    }
    text.push_str(&next.text);
}

#[cfg(test)]
#[path = "textflow_tests.rs"]
mod tests;
