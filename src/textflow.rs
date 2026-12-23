//! The text flow of a document (#121): the characters of the pages with their boxes become lines,
//! the lines become paragraphs, headings and list items in reading order. Pure functions; the
//! writers of HTML, RTF and Word are in `textflow_write.rs`.
//!
//! The analysis is deliberately small: it knows lines, columns (a vertical gutter free of text),
//! paragraph breaks (spacing, indentation, a short last line), headings by the size of the
//! letters (or by a line that is bold and nothing else), bullets and numbers, words divided at the
//! end of a line, and the look of the text as runs (bold, italic, family, colour, web links; #194,
//! `textflow_runs.rs`). Running headers, footers and page numbers, text that runs another way and
//! diagonal watermarks are handled by `textflow_edges.rs` (#196). Pictures are put between the
//! paragraphs where they are on the page (#193, `textflow_pictures.rs`). Tables are taken out of
//! the lines of a page before the reading order is made (#195): a grid of rules
//! (`textflow_tables.rs`) or rows whose columns line up (`textflow_tables_aligned.rs`), each
//! becomes a [`Table`] of the flow that stands between the paragraphs where it is on the page.
//!
//! All coordinates are those of [`PageText`]: points, y down.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::pdf::links::{LinkTarget, PageLink, uri_to_open};
use crate::pdf::text::{LINE_HYPHEN, PageText, TextDir, TextRect};
use crate::pdf::textstyle::{CharStyle, StyleCursor, visible_color};
use crate::textflow_edges::{Group, PageData, diagonal_marks, find_edges, to_frame, turned_groups};
use crate::textflow_order::reading_order;
pub use crate::textflow_pictures::{EncodedPicture, FlowPicture};
use crate::textflow_pictures::{Piece, Store, arrange, flow_picture};
pub use crate::textflow_runs::{Run, Style};
use crate::textflow_runs::{
    collapse_spaces, drop_prefix, normalize, plain_text, push_part, push_run, push_sep,
};
pub use crate::textflow_tables::Table;
use crate::textflow_tables::{Barrier, RawTable};
use crate::textflow_tables_join::FlowTables;
use crate::textflow_tables_page::tables_of_dir;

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
    pub(crate) fn centre_y(&self) -> f32 {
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
    /// A picture of the page (#193), an index into [`Flow::pictures`]; the block has no text.
    Picture(usize),
    /// A table (#195), an index into [`Flow::tables`]; the block has no text of its own.
    Table(usize),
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
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Flow {
    pub blocks: Vec<Block>,
    /// Pages without any text (a scan that was not recognised): they are not in the flow.
    pub empty_pages: usize,
    /// The family of the letters of most of the text, the one the document is set in; the runs
    /// of this family carry none. `None` when the fonts have no names.
    pub default_family: Option<String>,
    /// The pictures that [`Kind::Picture`] blocks point to (#193); each distinct byte string once.
    pub pictures: Vec<FlowPicture>,
    /// The tables that [`Kind::Table`] blocks point to (#195).
    pub tables: Vec<Table>,
}

impl Flow {
    /// No text on any page.
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }
}

/// The lines of one column (or of one single-column stretch) of a page, top to bottom.
pub(crate) type Region = Vec<Line>;

/// One piece of the flow in reading order: a region of a page, or a group of lines that run
/// another way (their rectangles are in the frame of their direction).
enum Item {
    Region(Region),
    Turned(Group),
    /// A picture (an index into the pictures of the flow) and the top of its box.
    Picture(usize, f32),
    /// A table (an index into the tables of the flow) and the top of its box.
    Table(usize, f32),
}

impl Item {
    /// Where it starts on the page.
    fn top(&self) -> f32 {
        match self {
            Item::Region(r) => r[0].rect.y0,
            Item::Turned(g) => g.top,
            Item::Picture(_, top) | Item::Table(_, top) => *top,
        }
    }
}

/// Collects the pages one after the other (the size of the body text is the one of the whole
/// document, so a page with a few big letters does not make them the body). Running headers
/// and footers can only be told when all pages are known, so the lines are kept until
/// [`FlowBuilder::finish`].
pub struct FlowBuilder {
    pages: Vec<PageData>,
    empty_pages: usize,
    leave_out_edges: bool,
    /// The pictures of the pages (#193).
    pictures: Store,
    /// The tables of each page, in step with `pages` (#195).
    tables: Vec<Vec<RawTable>>,
}

impl Default for FlowBuilder {
    fn default() -> Self {
        Self {
            pages: Vec::new(),
            empty_pages: 0,
            leave_out_edges: true,
            pictures: Store::default(),
            tables: Vec::new(),
        }
    }
}

impl FlowBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Running headers, footers and page numbers are left out (the default) or kept (#196).
    pub fn set_leave_out_edges(&mut self, on: bool) {
        self.leave_out_edges = on;
    }

    /// Adds the next page.
    #[cfg(test)]
    pub fn add_page(&mut self, page: &PageText) {
        self.add_page_with_links(page, &[]);
    }

    /// Adds the next page; the letters inside the area of a web or mail link lead to it. Without
    /// the size of the page nothing of it is taken for a header or a footer.
    #[cfg(test)]
    pub fn add_page_with_links(&mut self, page: &PageText, links: &[PageLink]) {
        self.add_page_sized(page, links, None);
    }

    /// Adds the next page with its size in points (width, height, after the rotation, as the
    /// text boxes are given): the lines in the margins can then be recognised as running lines.
    pub fn add_page_sized(
        &mut self,
        page: &PageText,
        links: &[PageLink],
        size: Option<(f32, f32)>,
    ) {
        self.add_page_ruled(page, links, size, &[]);
    }

    /// Adds the next page with the thin rules drawn on it (`PdfBackend::page_rules`): a grid of
    /// rules makes a table of the text inside it (#195). Tables without rules are found anyway.
    pub fn add_page_ruled(
        &mut self,
        page: &PageText,
        links: &[PageLink],
        size: Option<(f32, f32)>,
        rules: &[TextRect],
    ) {
        let links = web_links(links);
        let (lines, mut tables) = tables_of_dir(page, &links, TextDir::Right, rules);
        let mut turned = Vec::new();
        for dir in [TextDir::Down, TextDir::Up, TextDir::Left] {
            if page.chars.iter().any(|c| c.dir == dir) {
                let (lines, found) = tables_of_dir(page, &links, dir, rules);
                turned.extend(lines.into_iter().map(|l| (dir, l)));
                tables.extend(found);
            }
        }
        if lines.is_empty() && turned.is_empty() && tables.is_empty() {
            self.empty_pages += 1;
        }
        self.tables.push(tables);
        // An empty page is kept: the numbers of the pages are compared with their positions.
        self.pages.push(PageData {
            lines,
            turned,
            size,
        });
        self.pictures.start_page();
    }

    /// Adds the pictures of the page added last (#193); they are put between the paragraphs
    /// where they are on the page.
    pub fn add_pictures(&mut self, pictures: Vec<EncodedPicture>) {
        for picture in pictures {
            self.pictures.add(picture);
        }
    }

    /// Takes the running lines out of the pages (unless that would leave nothing).
    fn strip_edges(&mut self) {
        let lines = || self.pages.iter().flat_map(|p| &p.lines);
        let body = body_size(lines());
        let marks = find_edges(&self.pages, body);
        let left = |m: &[Vec<bool>], total: &dyn Fn(&PageData) -> usize| {
            self.pages
                .iter()
                .zip(m)
                .map(|(p, m)| total(p) - m.iter().filter(|x| **x).count())
                .sum::<usize>()
        };
        // The text of a table is not among the lines, but it is what is left on its page.
        let tabled = self.tables.iter().any(|t| !t.is_empty());
        if !tabled
            && left(&marks.lines, &|p| p.lines.len()) + left(&marks.turned, &|p| p.turned.len())
                == 0
        {
            return;
        }
        for ((page, lines), turned) in self.pages.iter_mut().zip(marks.lines).zip(marks.turned) {
            let mut keep = lines.into_iter().map(|m| !m);
            page.lines.retain(|_| keep.next().unwrap_or(true));
            let mut keep = turned.into_iter().map(|m| !m);
            page.turned.retain(|_| keep.next().unwrap_or(true));
        }
    }

    pub fn finish(mut self) -> Flow {
        if self.leave_out_edges {
            self.strip_edges();
            let sizes: Vec<_> = self.pages.iter().map(|p| p.size).collect();
            self.pictures.drop_running(&sizes);
        }
        let mut pages: Vec<Vec<Item>> = Vec::with_capacity(self.pages.len());
        let (media, placed) = std::mem::take(&mut self.pictures).into_parts();
        let mut pictures: Vec<FlowPicture> = Vec::new();
        // The tables, and the one that ends the page before (it may go on, #204). Their text
        // counts for the family and the weight of the document, but not for the size of the body
        // text (small print in a table is no body).
        let mut tables = FlowTables::default();
        let mut open: Option<usize> = None;
        for (n, page) in self.pages.iter_mut().enumerate() {
            let lines = std::mem::take(&mut page.lines);
            let here = placed.get(n).map_or(&[][..], Vec::as_slice);
            let mut raw: Vec<Option<RawTable>> = self
                .tables
                .get_mut(n)
                .map(std::mem::take)
                .unwrap_or_default()
                .into_iter()
                .map(Some)
                .collect();
            // The tables of turned text are placed like the turned paragraphs.
            let turned_tables: Vec<RawTable> = raw
                .iter_mut()
                .filter(|t| t.as_ref().is_some_and(|t| t.turned))
                .filter_map(Option::take)
                .collect();
            raw.retain(Option::is_some);
            let mut items: Vec<Item> = if here.is_empty() && raw.is_empty() {
                if lines.is_empty() {
                    Vec::new()
                } else {
                    reading_order(lines).into_iter().map(Item::Region).collect()
                }
            } else {
                // The pictures first, then the tables: both are boxes between the paragraphs.
                let boxes: Vec<TextRect> = here
                    .iter()
                    .map(|p| p.rect)
                    .chain(raw.iter().flatten().map(|t| t.rect))
                    .collect();
                arrange(lines, &boxes)
                    .into_iter()
                    .filter_map(|piece| match piece {
                        Piece::Region(r) => Some(Item::Region(r)),
                        Piece::Picture(i) if i < here.len() => Some(Item::Picture(
                            flow_picture(&media, &here[i], &mut pictures),
                            here[i].rect.y0,
                        )),
                        Piece::Picture(i) => {
                            let t = raw.get_mut(i - here.len())?.take()?;
                            let top = t.rect.y0;
                            Some(Item::Table(tables.add(t), top))
                        }
                    })
                    .collect()
            };
            // Turned paragraphs and tables go after the regions that start above them.
            let mut turned: Vec<Item> = turned_groups(page).into_iter().map(Item::Turned).collect();
            for t in turned_tables {
                let top = t.rect.y0;
                turned.push(Item::Table(tables.add(t), top));
            }
            turned.sort_by(|a, b| a.top().total_cmp(&b.top()));
            for item in turned {
                let at = items
                    .iter()
                    .rposition(|it| it.top() <= item.top())
                    .map_or(0, |i| i + 1);
                items.insert(at, item);
            }
            let mut goes_on = None;
            if let (Some(a), Some(&Item::Table(b, _))) = (open, items.first())
                && tables.go_on(a, b)
            {
                goes_on = Some(a);
                items.remove(0);
                for item in &mut items {
                    if let Item::Table(at, _) = item
                        && *at > b
                    {
                        *at -= 1;
                    }
                }
            }
            open = match items.last() {
                Some(&Item::Table(at, _)) => Some(at),
                Some(_) => None,
                // The whole page was a part of the table (or had nothing at all).
                None => goes_on,
            };
            pages.push(items);
        }
        let regions: Vec<&Region> = pages
            .iter()
            .flatten()
            .filter_map(|it| match it {
                Item::Region(r) => Some(r),
                Item::Turned(_) | Item::Picture(..) | Item::Table(..) => None,
            })
            .collect();
        let body = body_size(regions.iter().copied().flatten());
        let looks: Vec<&Region> = regions.iter().copied().chain(&tables.text).collect();
        let (family, mostly_bold) = look_of_document(&looks);
        let mut blocks: Vec<Block> = Vec::new();
        // The last block that is text of the article: a paragraph goes on after a turned one.
        let mut last_flow: Option<usize> = None;
        for item in pages.iter().flatten() {
            match item {
                Item::Region(region) => {
                    let mut found = Vec::new();
                    region_blocks(region, body, !mostly_bold, &mut found);
                    let mut found = found.into_iter();
                    let before = blocks.len();
                    if let Some(first) = found.next() {
                        match last_flow.and_then(|i| blocks.get_mut(i)) {
                            Some(last) => {
                                if let Some(first) = continue_paragraph(last, first) {
                                    blocks.push(first);
                                }
                            }
                            None => blocks.push(first),
                        }
                    }
                    blocks.extend(found);
                    // A paragraph that was joined to the earlier one adds no block.
                    if blocks.len() > before {
                        last_flow = Some(blocks.len() - 1);
                    }
                }
                Item::Turned(group) => {
                    region_blocks(&group.lines, body, !mostly_bold, &mut blocks);
                }
                Item::Picture(at, _) => blocks.push(Block {
                    kind: Kind::Picture(*at),
                    marker: String::new(),
                    text: String::new(),
                    hyphen: false,
                    runs: Vec::new(),
                }),
                Item::Table(at, _) => {
                    blocks.push(Block {
                        kind: Kind::Table(*at),
                        marker: String::new(),
                        text: String::new(),
                        hyphen: false,
                        runs: Vec::new(),
                    });
                    // A table ends the paragraph before it: what follows does not go on it.
                    last_flow = None;
                }
            }
        }
        let mut tables = tables.tables;
        for table in &mut tables {
            for block in table.rows.iter_mut().flatten().flat_map(|c| &mut c.blocks) {
                block.runs = normalize(&block.runs, true, family.as_deref());
            }
        }
        for block in &mut blocks {
            if matches!(block.kind, Kind::Picture(_) | Kind::Table(_)) {
                continue;
            }
            // A heading is bold by its style already.
            let heading = matches!(block.kind, Kind::Heading(_));
            block.runs = normalize(&block.runs, !heading, family.as_deref());
        }
        Flow {
            blocks,
            empty_pages: self.empty_pages,
            default_family: family.map(|f| f.to_string()),
            pictures,
            tables,
        }
    }
}

/// The areas of the links that may be followed from a document in Word, with their addresses.
pub(crate) struct WebLink {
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
fn look_of_document(regions: &[&Region]) -> (Option<Arc<str>>, bool) {
    let mut families: BTreeMap<Arc<str>, usize> = BTreeMap::new();
    let (mut bold, mut all) = (0usize, 0usize);
    for run in regions.iter().copied().flatten().flat_map(|l| &l.runs) {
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

pub(crate) fn median(values: &mut [f32]) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f32::total_cmp);
    values[values.len() / 2]
}

/// The lines of a page that run to the right, without links (the page data Compare Documents
/// looks for running headers in, #124).
pub(crate) fn plain_lines(page: &PageText) -> Vec<Line> {
    lines_of_dir(page, &[], TextDir::Right, &[])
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
/// stream). Only the letters that run in `dir` are taken; the others are lines of their own
/// direction. The boxes of a turned line are in the frame of its direction (`to_frame`: the text
/// looks horizontal), so the same rules cut it. Diagonal watermarks are dropped from the lines
/// to the right.
pub(crate) fn lines_of_dir(
    page: &PageText,
    links: &[WebLink],
    dir: TextDir,
    walls: &[Barrier],
) -> Vec<Line> {
    let drop = if dir == TextDir::Right {
        diagonal_marks(page)
    } else {
        Vec::new()
    };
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
        if c.dir != dir || drop.get(index).copied().unwrap_or(false) {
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
                let r = to_frame(dir, c.rect);
                let h = r.y1 - r.y0;
                if let Some(line) = cur.rect {
                    let line_h = line.y1 - line.y0;
                    let overlap = line.y1.min(r.y1) - line.y0.max(r.y0);
                    let big = line_h.max(h);
                    let gap = r.x0 - line.x1;
                    let other_line = overlap < 0.4 * line_h.min(h);
                    let back = gap < -0.5 * big;
                    let far = gap > 1.2 * big && !cur.is_marker_only();
                    // A vertical rule of a table between the letters ends the cell.
                    let (cy, left) = ((r.y0 + r.y1) / 2.0, line.x1);
                    let walled = walls.iter().any(|w| {
                        w.x >= left - 1.0 && w.x <= r.x0 + 1.0 && cy >= w.y0 && cy <= w.y1
                    });
                    if other_line || back || far || walled {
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
                // The links are given on the page, not in the frame of the text.
                let (cx, cy) = ((c.rect.x0 + c.rect.x1) / 2.0, (c.rect.y0 + c.rect.y1) / 2.0);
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

/// The usual size of the letters of the document: the median over all letters of the lines.
fn body_size<'a>(lines: impl Iterator<Item = &'a Line>) -> f32 {
    let mut sizes: Vec<f32> = Vec::new();
    for line in lines {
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
pub(crate) fn join_line(text: &mut String, runs: &mut Vec<Run>, prev: &Line, next: &Line) {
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
