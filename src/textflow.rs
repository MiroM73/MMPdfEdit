//! The text flow of a document (#121): the characters of the pages with their boxes become lines,
//! the lines become paragraphs, headings and list items in reading order. Pure functions; the
//! writers of HTML, RTF and Word are in `textflow_write.rs`.
//!
//! The analysis is deliberately small: it knows lines, columns (a vertical gutter free of text),
//! paragraph breaks (spacing, indentation, a short last line), headings by the size of the
//! letters (or by a line that is bold and nothing else), bullets and numbers, words divided at the
//! end of a line, and the look of the text as runs (bold, italic, family, colour, web links; #194,
//! `textflow_runs.rs`). Pictures, tables and running headers are not recognised
//! (`docs/convert-to-word.md`).
//!
//! All coordinates are those of [`PageText`]: points, y down.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::pdf::links::{LinkTarget, PageLink, uri_to_open};
use crate::pdf::text::{LINE_HYPHEN, PageText, TextDir, TextRect};
use crate::pdf::textstyle::{CharStyle, StyleCursor, visible_color};
pub use crate::textflow_runs::{Run, Style};
use crate::textflow_runs::{
    collapse_spaces, drop_prefix, normalize, plain_text, push_part, push_run, push_sep,
};

/// A line on the page: its text without the line break and the box of its letters.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub text: String,
    pub rect: TextRect,
    /// The typical height of the letters (the median of their boxes).
    pub size: f32,
    /// The line ended with a hyphen PDFium reported ([`LINE_HYPHEN`]): a word is perhaps divided.
    pub hyphen: bool,
    /// The text as runs; their texts give `text`.
    pub runs: Vec<Run>,
    /// Every letter is bold (a candidate for a heading).
    pub bold: bool,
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
    /// The text as runs with their look and links; their texts give `text`. Empty for a block
    /// made by hand: the writers then take `text`.
    pub runs: Vec<Run>,
}

/// The result: the blocks of all pages in reading order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Flow {
    pub blocks: Vec<Block>,
    /// Pages without any text (a scan that was not recognised): they are not in the flow.
    pub empty_pages: usize,
    /// The family of the letters of most of the text, the one the document is set in; the runs
    /// of this family carry none. `None` when the fonts have no names.
    pub default_family: Option<String>,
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
        self.add_page_with_links(page, &[]);
    }

    /// Adds the next page; the letters inside the area of a web or mail link lead to it.
    pub fn add_page_with_links(&mut self, page: &PageText, links: &[PageLink]) {
        let lines = page_lines(page, &web_links(links));
        if lines.is_empty() {
            self.empty_pages += 1;
            return;
        }
        self.regions.extend(reading_order(lines));
    }

    pub fn finish(self) -> Flow {
        let body = body_size(&self.regions);
        let (family, mostly_bold) = look_of_document(&self.regions);
        let mut blocks: Vec<Block> = Vec::new();
        for region in &self.regions {
            let mut found = Vec::new();
            region_blocks(region, body, !mostly_bold, &mut found);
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
        for block in &mut blocks {
            // A heading is bold by its style already.
            let heading = matches!(block.kind, Kind::Heading(_));
            block.runs = normalize(&block.runs, !heading, family.as_deref());
        }
        Flow {
            blocks,
            empty_pages: self.empty_pages,
            default_family: family.map(|f| f.to_string()),
        }
    }
}

/// The areas of the links that may be followed from a document in Word, with their addresses.
struct WebLink {
    rect: TextRect,
    url: Arc<str>,
}

/// Only web and mail addresses: `http`, `https`, `mailto` (and `www.` ones); never a script, a
/// file or a link to a page.
fn web_links(links: &[PageLink]) -> Vec<WebLink> {
    links
        .iter()
        .filter(|l| !l.rect.is_empty())
        .filter_map(|l| match &l.target {
            LinkTarget::Uri(uri) => uri_to_open(uri).map(|url| WebLink {
                rect: l.rect,
                url: url.into(),
            }),
            _ => None,
        })
        .collect()
}

/// The family most of the letters are set in, and whether most of them are bold (then bold
/// says nothing about a heading).
fn look_of_document(regions: &[Region]) -> (Option<Arc<str>>, bool) {
    let mut families: BTreeMap<Arc<str>, usize> = BTreeMap::new();
    let (mut bold, mut all) = (0usize, 0usize);
    for run in regions.iter().flatten().flat_map(|l| &l.runs) {
        let letters = run.text.chars().filter(|c| *c != ' ').count();
        all += letters;
        if run.style.bold {
            bold += letters;
        }
        if let Some(f) = &run.style.family {
            *families.entry(f.clone()).or_default() += letters;
        }
    }
    let usual = families
        .into_iter()
        .max_by_key(|(_, n)| *n)
        .map(|(family, _)| family);
    (usual, 2 * bold > all)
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
    runs: Vec<Run>,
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

    fn push_space(&mut self) {
        self.text.push(' ');
        push_run(&mut self.runs, Run::plain(" "));
    }

    fn push_like_last(&mut self, ch: char) {
        let (style, link) = self
            .runs
            .last()
            .map(|r| (r.style.clone(), r.link.clone()))
            .unwrap_or_default();
        self.push_char(ch, &style, link.as_ref());
    }

    fn push_char(&mut self, ch: char, style: &Style, link: Option<&Arc<str>>) {
        self.text.push(ch);
        if let Some(last) = self.runs.last_mut()
            && last.style == *style
            && last.link.as_ref() == link
        {
            last.text.push(ch);
            return;
        }
        self.runs.push(Run {
            text: ch.to_string(),
            style: style.clone(),
            link: link.cloned(),
        });
    }
}

/// The look of a letter for the writers: the colour only when it shows on white.
fn run_style(style: &CharStyle) -> Style {
    Style {
        bold: style.bold,
        italic: style.italic,
        family: style.family.clone(),
        color: visible_color(style.color),
    }
}

/// Splits the characters into lines: at a line break PDFium generated, where the next letter is
/// on another line, jumps back, or is far to the right (the other column of an interleaved
/// stream). Letters that run another way than to the right are not part of the flow.
fn page_lines(page: &PageText, links: &[WebLink]) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::new();
    let mut cur = Pending::default();
    let mut cursor = StyleCursor::new(&page.styles);
    // The style of the last run that was converted (the cursor gives the same one many times).
    let mut converted: Option<(*const CharStyle, Style)> = None;
    let flush = |cur: &mut Pending, lines: &mut Vec<Line>| {
        let pending = std::mem::take(cur);
        let runs = collapse_spaces(pending.runs);
        let text = plain_text(&runs);
        if text.is_empty() {
            return;
        }
        let bold = runs.iter().filter(|r| r.text != " ").all(|r| r.style.bold);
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
            runs,
            bold,
        });
    };
    for (index, c) in page.chars.iter().enumerate() {
        // The cursor walks over every character, also those left out below.
        let char_style = cursor.at(index);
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
                if ch == ' ' {
                    cur.push_space();
                    continue;
                }
                if c.rect.is_empty() {
                    // Without a box the letter looks like the one before it.
                    cur.push_like_last(ch);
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
                        cur.push_space();
                    }
                }
                let style = match char_style {
                    Some(cs) => {
                        let at = std::ptr::from_ref(cs);
                        match &converted {
                            Some((p, st)) if *p == at => st.clone(),
                            _ => {
                                let st = run_style(cs);
                                converted = Some((at, st.clone()));
                                st
                            }
                        }
                    }
                    None => Style::default(),
                };
                let (cx, cy) = ((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0);
                let link = links
                    .iter()
                    .find(|l| {
                        cx >= l.rect.x0 && cx <= l.rect.x1 && cy >= l.rect.y0 && cy <= l.rect.y1
                    })
                    .map(|l| &l.url);
                cur.push_char(ch, &style, link);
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
                push_run(&mut prev.runs, Run::plain("  "));
                push_part(&mut prev.text, &mut prev.runs, &line.text, &line.runs);
                prev.bold = prev.bold && line.bold;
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
fn region_blocks(region: &Region, body: f32, bold_headings: bool, out: &mut Vec<Block>) {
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

    let mut current: Option<Open> = None;
    for (at, line) in region.iter().enumerate() {
        let level = heading_level(line.size, body, &line.text).or_else(|| {
            let look = BoldHeading {
                body,
                left,
                right,
                pitch,
            };
            (bold_headings && look.is_heading(region, at)).then_some(3)
        });
        let marker = if level.is_none() {
            marker_len(&line.text)
        } else {
            None
        };
        let starts = match &current {
            None => true,
            Some(Open {
                kind, last: prev, ..
            }) => {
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
            if let Some(open) = current.take() {
                out.push(open.into_block());
            }
            let (kind, marker, text, runs) = match (level, marker) {
                (Some(l), _) => (
                    Kind::Heading(l),
                    String::new(),
                    line.text.clone(),
                    line.runs.clone(),
                ),
                (None, Some(n)) => (
                    Kind::Item,
                    line.text[..n].to_owned(),
                    line.text[n..].trim_start().to_owned(),
                    drop_prefix(&line.runs, n),
                ),
                (None, None) => (
                    Kind::Paragraph,
                    String::new(),
                    line.text.clone(),
                    line.runs.clone(),
                ),
            };
            current = Some(Open {
                kind,
                marker,
                text,
                runs,
                last: line,
            });
        } else if let Some(open) = current.as_mut() {
            join_line(&mut open.text, &mut open.runs, open.last, line);
            open.last = line;
        }
    }
    if let Some(open) = current {
        out.push(open.into_block());
    }
}

/// The block under construction.
struct Open<'a> {
    kind: Kind,
    marker: String,
    text: String,
    runs: Vec<Run>,
    last: &'a Line,
}

impl Open<'_> {
    fn into_block(self) -> Block {
        Block {
            kind: self.kind,
            marker: self.marker,
            text: self.text,
            hyphen: self.last.hyphen,
            runs: self.runs,
        }
    }
}

/// What decides whether a bold line at the size of the body text is a heading (#194).
struct BoldHeading {
    body: f32,
    left: f32,
    right: f32,
    /// The distance of the lines of a paragraph.
    pitch: f32,
}

impl BoldHeading {
    /// A line that is bold throughout, about as big as the body text, not a list item, clearly
    /// shorter than the column, not ending like a sentence, and set off from the bold lines
    /// around it by a gap (the lines of a bold paragraph are not headings).
    fn is_heading(&self, region: &Region, at: usize) -> bool {
        let line = &region[at];
        let ratio = if self.body > 0.0 {
            line.size / self.body
        } else {
            0.0
        };
        let width = self.right - self.left;
        if !line.bold
            || !(0.85..1.18).contains(&ratio)
            || width <= 0.0
            || line.rect.x1 - line.rect.x0 > 0.75 * width
            || line.text.chars().count() > 120
            || line.text.trim_end().ends_with(['.', ',', ';'])
            || marker_len(&line.text).is_some()
        {
            return false;
        }
        let apart = |a: &Line, b: &Line| b.centre_y() - a.centre_y() > 1.35 * self.pitch;
        let before = at == 0 || !region[at - 1].bold || apart(&region[at - 1], line);
        let after = at + 1 == region.len() || !region[at + 1].bold || apart(line, &region[at + 1]);
        before && after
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
        push_sep(&mut last.text, &mut last.runs, " ");
    }
    push_part(&mut last.text, &mut last.runs, &next.text, &next.runs);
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
fn join_line(text: &mut String, runs: &mut Vec<Run>, prev: &Line, next: &Line) {
    let starts_lower = next.text.chars().next().is_some_and(char::is_lowercase);
    if prev.hyphen {
        // PDFium reports the hyphen of a word divided in two as well as a real one.
        if !starts_lower {
            push_sep(text, runs, "-");
        }
    } else if text.ends_with('-')
        && text.chars().rev().nth(1).is_some_and(char::is_alphabetic)
        && next.text.chars().next().is_some_and(char::is_alphanumeric)
    {
        // A hyphen in the text itself stays (a compound word may be written so).
    } else {
        push_sep(text, runs, " ");
    }
    push_part(text, runs, &next.text, &next.runs);
}

#[cfg(test)]
#[path = "textflow_tests.rs"]
mod tests;
