//! What does not belong to the running text of a page (#196): running headers, footers and page
//! numbers (recognised when all pages are known), text that runs another way than to the right
//! (rotated labels), and diagonal watermarks. Pure functions on the lines of `textflow.rs`.
//!
//! The rules are deliberately conservative: losing a paragraph of the article is worse than
//! leaving a header in. A line is a *running line* only when it
//! - lies in the outer 12 % of the page height and is the outermost text there (a header of
//!   several lines is peeled from the edge inwards, a row may have several pieces),
//! - is not bigger than a heading (letters 1.18 × the body text or more),
//! - and either has the **same text** on at least three pages at the same distance from the
//!   edge (a chapter title that changes every ten pages is one), or is a **page number that
//!   follows the pages** (constant `number - page position`; roman numerals too; a plain
//!   number, an explicit form, or a title with the number at its start or end). Numbered headings ("Chapter 1", "Chapter 2")
//!   do neither, a table row with figures does not follow the pages.
//!
//! Pages without a known size are left alone. With fewer than three pages only the unmistakable
//! forms of a page number go (`- 5 -`, `5 / 20`, `Page 5 of 20`, `Strana 5`).

use std::collections::BTreeMap;

use crate::pdf::text::{PageText, TextDir, TextRect};
use crate::textflow::{Line, median};

/// The outer part of the page height (and of the width, for rotated text) that holds margins.
const ZONE: f32 = 0.12;
/// A running line shows on at least this many pages ...
const MIN_PAGES: usize = 3;
/// ... and on this share of the pages with text.
/// Letters this many times the body text make a heading, never a running line.
const BIG: f32 = 1.18;
/// How many lines are peeled from an edge at the most.
const MAX_ROUNDS: usize = 5;

/// The lines of one page as the builder keeps them until all pages are known.
#[derive(Clone, Debug, Default)]
pub struct PageData {
    /// Lines of text that runs to the right, in the order of the characters.
    pub lines: Vec<Line>,
    /// Lines of text that runs another way; their `rect` is in the frame of the text
    /// ([`to_frame`]), so they can be cut into paragraphs like the others.
    pub turned: Vec<(TextDir, Line)>,
    /// The page size in points after its rotation (width, height); `None` when it is not known.
    pub size: Option<(f32, f32)>,
}

/// The rectangle in the frame of text that runs in `dir`: x along the text, y towards the next
/// line, so the text looks like a normal horizontal one.
pub fn to_frame(dir: TextDir, r: TextRect) -> TextRect {
    match dir {
        TextDir::Right => r,
        TextDir::Down => TextRect {
            x0: r.y0,
            x1: r.y1,
            y0: -r.x1,
            y1: -r.x0,
        },
        TextDir::Up => TextRect {
            x0: -r.y1,
            x1: -r.y0,
            y0: r.x0,
            y1: r.x1,
        },
        TextDir::Left => TextRect {
            x0: -r.x1,
            x1: -r.x0,
            y0: -r.y1,
            y1: -r.y0,
        },
    }
}

/// The page rectangle of a rectangle in the frame of `dir` (the inverse of [`to_frame`]).
pub fn from_frame(dir: TextDir, f: TextRect) -> TextRect {
    match dir {
        TextDir::Right => f,
        TextDir::Down => TextRect {
            x0: -f.y1,
            x1: -f.y0,
            y0: f.x0,
            y1: f.x1,
        },
        TextDir::Up => TextRect {
            x0: f.y0,
            x1: f.y1,
            y0: -f.x1,
            y1: -f.x0,
        },
        TextDir::Left => TextRect {
            x0: -f.x1,
            x1: -f.x0,
            y0: -f.y1,
            y1: -f.y0,
        },
    }
}

/// The characters of diagonal watermarks: a run of at least five letters (boxes) whose centres
/// advance steadily along a slanted straight line (both steps clearly non-zero, similar sizes).
/// PDFium reports a slanted glyph as running to the right, so such a watermark would become a
/// one-letter line for every letter. Vertical stacks (dx about 0), bullets, `a b c` lists and
/// table columns (dy about 0 or dx about 0) are no runs. Everything between the first and the
/// last letter of a run (spaces, breaks) is marked as well.
pub fn diagonal_marks(page: &PageText) -> Vec<bool> {
    let mut marks = vec![false; page.chars.len()];
    // (index, centre x, centre y, height) of every letter with a box that runs to the right.
    let pts: Vec<(usize, f32, f32, f32)> = page
        .chars
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            c.dir == TextDir::Right
                && !c.rect.is_empty()
                && !c.ch.is_whitespace()
                && !c.ch.is_control()
        })
        .map(|(i, c)| {
            let r = c.rect;
            (i, (r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0, r.y1 - r.y0)
        })
        .collect();
    let mut start = 0;
    while start + 1 < pts.len() {
        let mut end = start;
        while end + 1 < pts.len() && continues(&pts[start..=end], pts[end + 1]) {
            end += 1;
        }
        if end - start + 1 >= 5 && slanted(&pts[start..=end]) {
            for m in &mut marks[pts[start].0..=pts[end].0] {
                *m = true;
            }
            start = end + 1;
        } else {
            start += 1;
        }
    }
    marks
}

/// Does the next letter continue the run along its slanted line?
fn continues(run: &[(usize, f32, f32, f32)], next: (usize, f32, f32, f32)) -> bool {
    let last = run[run.len() - 1];
    let first = run[0];
    let size = last.3.max(next.3);
    let small = last.3.min(next.3).max(0.01);
    let (dx, dy) = (next.1 - last.1, next.2 - last.2);
    if size / small > 1.7
        || dx < 0.15 * size
        || dx > 3.0 * size
        || dy.abs() < 0.15 * size
        || dy.abs() > 3.0 * size
    {
        return false;
    }
    if run.len() >= 2 {
        // The same direction as the run so far (within about 30 degrees), a step not much longer
        // than the ones before (a word gap doubles it).
        let (rx, ry) = (last.1 - first.1, last.2 - first.2);
        let cos = (dx * rx + dy * ry) / (dx.hypot(dy) * rx.hypot(ry)).max(0.0001);
        let mean = rx.hypot(ry) / (run.len() - 1) as f32;
        if cos < 0.86 || dx.hypot(dy) > 2.6 * mean {
            return false;
        }
    }
    true
}

/// The run as a whole is slanted: neither nearly horizontal nor nearly vertical.
fn slanted(run: &[(usize, f32, f32, f32)]) -> bool {
    let (a, b) = (run[0], run[run.len() - 1]);
    let (dx, dy) = ((b.1 - a.1).abs(), (b.2 - a.2).abs());
    dx > 0.0 && (0.17..=6.0).contains(&(dy / dx))
}

/// What to leave out: a flag per line of every page, for the lines to the right and the turned.
#[derive(Default)]
pub struct Marks {
    pub lines: Vec<Vec<bool>>,
    pub turned: Vec<Vec<bool>>,
}

/// Which lines are running headers, footers or page numbers (`body` = the size of the letters
/// of the body text of the document).
pub fn find_edges(pages: &[PageData], body: f32) -> Marks {
    let mut marks = Marks {
        lines: pages.iter().map(|p| vec![false; p.lines.len()]).collect(),
        turned: pages.iter().map(|p| vec![false; p.turned.len()]).collect(),
    };
    let sized = pages
        .iter()
        .filter(|p| p.size.is_some() && !(p.lines.is_empty() && p.turned.is_empty()))
        .count();
    if body <= 0.0 || sized == 0 {
        return marks;
    }
    let min = MIN_PAGES;
    for _ in 0..MAX_ROUNDS {
        let rows = outermost_rows(pages, &marks.lines);
        let pieces = pieces_of(pages, &rows, body);
        let flagged = flag_pieces(&pieces, sized, min);
        let mut removed = false;
        for (r, row) in rows.iter().enumerate() {
            let mine: Vec<&Piece> = pieces.iter().filter(|p| p.row == r).collect();
            if mine.iter().all(|p| flagged[p.at]) {
                for p in mine {
                    marks.lines[row.page][p.line] = true;
                    removed = true;
                }
            }
        }
        if !removed {
            break;
        }
    }
    if sized >= MIN_PAGES {
        turned_running(pages, min, &mut marks.turned);
    }
    marks
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Side {
    Top,
    Bottom,
}

/// The pieces on the row of one page that is nearest to an edge.
struct Row {
    page: usize,
    side: Side,
    members: Vec<usize>,
}

/// For every page and edge the row of lines nearest to the edge, when it lies in the zone of
/// the margin; lines already marked do not count.
fn outermost_rows(pages: &[PageData], done: &[Vec<bool>]) -> Vec<Row> {
    let mut rows = Vec::new();
    for (p, page) in pages.iter().enumerate() {
        let Some((_, h)) = page.size else {
            continue;
        };
        for side in [Side::Top, Side::Bottom] {
            let live = || page.lines.iter().enumerate().filter(|(i, _)| !done[p][*i]);
            let first = match side {
                Side::Top => live().min_by(|a, b| a.1.rect.y0.total_cmp(&b.1.rect.y0)),
                Side::Bottom => live().max_by(|a, b| a.1.rect.y1.total_cmp(&b.1.rect.y1)),
            };
            let Some((at, first)) = first else {
                continue;
            };
            let centre = first.centre_y();
            let inside = match side {
                Side::Top => centre <= ZONE * h,
                Side::Bottom => centre >= (1.0 - ZONE) * h,
            };
            if !inside {
                continue;
            }
            let members: Vec<usize> = live()
                .filter(|(i, l)| *i == at || same_row(first, l))
                .map(|(i, _)| i)
                .collect();
            rows.push(Row {
                page: p,
                side,
                members,
            });
        }
    }
    rows
}

/// The two lines share the row (they overlap by more than half the smaller height).
fn same_row(a: &Line, b: &Line) -> bool {
    let overlap = a.rect.y1.min(b.rect.y1) - a.rect.y0.max(b.rect.y0);
    let small = (a.rect.y1 - a.rect.y0).min(b.rect.y1 - b.rect.y0);
    overlap > 0.5 * small
}

/// A line on an outermost row.
struct Piece {
    /// Index in the list of all pieces.
    at: usize,
    row: usize,
    page: usize,
    line: usize,
    side: Side,
    /// Distance of the line from its edge.
    dist: f32,
    size: f32,
    text: String,
    /// The text with every run of digits made one `#`.
    key: String,
    big: bool,
}

fn pieces_of(pages: &[PageData], rows: &[Row], body: f32) -> Vec<Piece> {
    let mut out = Vec::new();
    for (r, row) in rows.iter().enumerate() {
        let page = &pages[row.page];
        let h = page.size.map_or(0.0, |s| s.1);
        for &i in &row.members {
            let line = &page.lines[i];
            let text = collapse(&line.text);
            out.push(Piece {
                at: out.len(),
                row: r,
                page: row.page,
                line: i,
                side: row.side,
                dist: match row.side {
                    Side::Top => line.rect.y0,
                    Side::Bottom => h - line.rect.y1,
                },
                size: line.size,
                key: if roman_alone(&text).is_some() {
                    // Roman numerals of all lengths are one kind of page number.
                    "#roman".to_owned()
                } else {
                    digit_class(&text)
                },
                text,
                big: line.size >= BIG * body,
            });
        }
    }
    out
}

/// Spaces (and tabs) collapsed to one, ends trimmed.
fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Every run of digits becomes one `#`.
fn digit_class(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut digits = false;
    for c in text.chars() {
        if c.is_ascii_digit() {
            if !digits {
                out.push('#');
            }
            digits = true;
        } else {
            digits = false;
            out.push(c);
        }
    }
    out
}

/// Which pieces are running lines.
fn flag_pieces(pieces: &[Piece], sized: usize, min: usize) -> Vec<bool> {
    let mut flagged = vec![false; pieces.len()];
    if sized < MIN_PAGES {
        // One or two pages: only a page number that cannot be anything else.
        for p in pieces.iter().filter(|p| !p.big) {
            flagged[p.at] = explicit_page_number(&p.text);
        }
        return flagged;
    }
    let mut groups: BTreeMap<(Side, &str), Vec<&Piece>> = BTreeMap::new();
    for p in pieces.iter().filter(|p| !p.big) {
        groups.entry((p.side, p.key.as_str())).or_default().push(p);
    }
    for mut group in groups.into_values() {
        if group.len() < min {
            continue;
        }
        group.sort_by(|a, b| a.dist.total_cmp(&b.dist));
        let mut sizes: Vec<f32> = group.iter().map(|p| p.size).collect();
        let tol = (0.5 * median(&mut sizes)).max(1.0);
        // The same distance from the edge: clusters of pieces no further apart than `tol`.
        let mut from = 0;
        for i in 1..=group.len() {
            if i == group.len() || group[i].dist - group[i - 1].dist > tol {
                flag_cluster(&group[from..i], min, &mut flagged);
                from = i;
            }
        }
    }
    flagged
}

/// Flags the pieces of one cluster (same key, same side, same distance) that have the same text
/// on `min` pages, or whose number follows the pages.
fn flag_cluster(cluster: &[&Piece], min: usize, flagged: &mut [bool]) {
    if cluster.len() < min {
        return;
    }
    let mut same: BTreeMap<&str, Vec<&Piece>> = BTreeMap::new();
    let mut follow: BTreeMap<(i64, String), Vec<&Piece>> = BTreeMap::new();
    for p in cluster {
        if !plain_number(&p.text) {
            same.entry(p.text.as_str()).or_default().push(p);
        }
        if let Some((n, rest)) = tracked_number(&p.text) {
            follow.entry((n - p.page as i64, rest)).or_default().push(p);
        }
    }
    for group in same.into_values().chain(follow.into_values()) {
        if distinct_pages(&group) >= min {
            for p in group {
                flagged[p.at] = true;
            }
        }
    }
}

fn distinct_pages(group: &[&Piece]) -> usize {
    let mut pages: Vec<usize> = group.iter().map(|p| p.page).collect();
    pages.sort_unstable();
    pages.dedup();
    pages.len()
}

/// Nothing but a number: digits and the signs around page numbers, or a roman numeral. Such a
/// text says nothing by being the same on several pages (a year, a figure of a table).
fn plain_number(text: &str) -> bool {
    roman_alone(text).is_some()
        || text
            .chars()
            .all(|c| c.is_ascii_digit() || c.is_whitespace() || "-–—−./,:;()[]{}~*•·|".contains(c))
}

/// The number that would follow the pages, with the text around it that must be the same on
/// every page. Only text that is a page number by its form qualifies: a plain number, a roman
/// numeral, an explicit form (`Page 5 of 20`), or a running title with the number at its very
/// start or end (`Annual report 2026  5`, `5  Annual report`; the rest has two words at least
/// and is the same on those pages). `Question 5`, `Chapter 5` or `Note 7 explains` are text.
fn tracked_number(text: &str) -> Option<(i64, String)> {
    if let Some(v) = roman_alone(text) {
        return Some((i64::from(v), String::new()));
    }
    if let Some(v) = explicit_number(text) {
        return Some((v, String::new()));
    }
    let digits = |t: &str| (1..=4).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_digit());
    if plain_number(text) {
        let start = text.find(|c: char| c.is_ascii_digit())?;
        let run: String = text[start..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        return digits(&run).then(|| (run.parse().unwrap_or(0), String::new()));
    }
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let (number, rest) = match (tokens.first(), tokens.last()) {
        (_, Some(last)) if digits(last) => (last, &tokens[..tokens.len() - 1]),
        (Some(first), _) if digits(first) => (first, &tokens[1..]),
        _ => return None,
    };
    (rest.len() >= 2).then(|| (number.parse().unwrap_or(0), rest.join(" ")))
}

/// A roman numeral (all upper or all lower case, written the usual way) alone on the line,
/// possibly between dashes or brackets.
fn roman_alone(text: &str) -> Option<u32> {
    let t = text.trim_matches(|c: char| c.is_whitespace() || "-–—−[](){}~.".contains(c));
    if t.is_empty() || t.len() > 8 {
        return None;
    }
    let upper = t.to_ascii_uppercase();
    if t != upper && t != t.to_ascii_lowercase() {
        return None;
    }
    let value = |c: char| match c {
        'I' => Some(1),
        'V' => Some(5),
        'X' => Some(10),
        'L' => Some(50),
        'C' => Some(100),
        'D' => Some(500),
        'M' => Some(1000),
        _ => None,
    };
    let values: Option<Vec<u32>> = upper.chars().map(value).collect();
    let values = values?;
    let mut total = 0;
    for (i, v) in values.iter().enumerate() {
        if values.get(i + 1).is_some_and(|n| n > v) {
            total -= *v as i32;
        } else {
            total += *v as i32;
        }
    }
    let total = u32::try_from(total).ok().filter(|t| *t > 0)?;
    // Only the usual spelling (`iiii` and `vx` are no numbers).
    (roman_text(total) == upper).then_some(total)
}

fn roman_text(mut n: u32) -> String {
    const PARTS: [(u32, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut out = String::new();
    for (v, s) in PARTS {
        while n >= v {
            out.push_str(s);
            n -= v;
        }
    }
    out
}

const PAGE_WORDS: [&str; 13] = [
    "page", "pages", "p", "pp", "strana", "str", "s", "seite", "pagina", "página", "pág", "pag",
    "side",
];
const OF_WORDS: [&str; 6] = ["/", "of", "z", "von", "de", "sur"];

/// A page number that cannot be anything else: between dashes or brackets (`- 5 -`), with a word
/// for page (`Page 5`, `Strana 5`), or with the total (`5 / 20`, `Page 5 of 20`, `5 z 20`).
fn explicit_page_number(text: &str) -> bool {
    explicit_number(text).is_some()
}

/// The number of an [`explicit_page_number`] form (the page, not the total).
fn explicit_number(text: &str) -> Option<i64> {
    let spaced = text.replace('/', " / ");
    let spaced = spaced.trim();
    if spaced.is_empty() || spaced.chars().count() > 30 {
        return None;
    }
    let wrap = |c: char| "-–—−[](){}~".contains(c);
    let mut sure = spaced.starts_with(wrap) && spaced.ends_with(wrap);
    let inner = spaced.trim_matches(|c: char| wrap(c) || c.is_whitespace());
    let mut tokens = inner.split_whitespace().peekable();
    if let Some(word) = tokens.peek() {
        let word = word.trim_end_matches('.').to_lowercase();
        if PAGE_WORDS.contains(&word.as_str()) {
            sure = true;
            tokens.next();
        }
    }
    let digits = |t: &str| (1..=4).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_digit());
    let value = match tokens.next() {
        Some(t) if digits(t) => t.parse().ok()?,
        Some(t) => i64::from(roman_alone(t)?),
        None => return None,
    };
    if let Some(sep) = tokens.next() {
        if !OF_WORDS.contains(&sep.to_lowercase().as_str()) {
            return None;
        }
        match tokens.next() {
            Some(total) if digits(total) => sure = true,
            _ => return None,
        }
    }
    (sure && tokens.next().is_none()).then_some(value)
}

/// Rotated lines in the margin with the same text on `min` pages at the same distance from the
/// edge are running lines as well (a label along the side of every page).
fn turned_running(pages: &[PageData], min: usize, marks: &mut [Vec<bool>]) {
    // (direction, text) -> (distance of the centre from the nearest side edge, page, line, size)
    type Found = Vec<(f32, usize, usize, f32)>;
    let mut groups: BTreeMap<(u8, String), Found> = BTreeMap::new();
    for (p, page) in pages.iter().enumerate() {
        let Some((w, h)) = page.size else {
            continue;
        };
        for (i, (dir, line)) in page.turned.iter().enumerate() {
            let text = collapse(&line.text);
            if plain_number(&text) {
                continue;
            }
            let r = from_frame(*dir, line.rect);
            let (centre, extent) = if dir.is_vertical() {
                ((r.x0 + r.x1) / 2.0, w)
            } else {
                ((r.y0 + r.y1) / 2.0, h)
            };
            let dist = centre.min(extent - centre);
            if dist <= ZONE * extent {
                groups
                    .entry((*dir as u8, text))
                    .or_default()
                    .push((dist, p, i, line.size));
            }
        }
    }
    for mut group in groups.into_values() {
        group.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut sizes: Vec<f32> = group.iter().map(|g| g.3).collect();
        let tol = (0.75 * median(&mut sizes)).max(1.0);
        let mut from = 0;
        for i in 1..=group.len() {
            if i == group.len() || group[i].0 - group[i - 1].0 > tol {
                let cluster = &group[from..i];
                let mut on: Vec<usize> = cluster.iter().map(|g| g.1).collect();
                on.sort_unstable();
                on.dedup();
                if on.len() >= min {
                    for g in cluster {
                        marks[g.1][g.2] = true;
                    }
                }
                from = i;
            }
        }
    }
}

/// Text that runs another way, cut into paragraphs' worth of lines: lines of one direction that
/// follow each other (the next line close by and over the same stretch) form a group.
pub struct Group {
    /// The smallest y of the group on the page: where it is put in the reading order.
    pub top: f32,
    /// The lines in the frame of their direction, in reading order.
    pub lines: Vec<Line>,
}

pub fn turned_groups(page: &PageData) -> Vec<Group> {
    let mut out = Vec::new();
    for dir in [TextDir::Down, TextDir::Up, TextDir::Left] {
        let mut lines: Vec<&Line> = page
            .turned
            .iter()
            .filter(|(d, _)| *d == dir)
            .map(|(_, l)| l)
            .collect();
        lines.sort_by(|a, b| {
            a.centre_y()
                .total_cmp(&b.centre_y())
                .then(a.rect.x0.total_cmp(&b.rect.x0))
        });
        let mut groups: Vec<Vec<&Line>> = Vec::new();
        for line in lines {
            let near = groups.iter().rposition(|g| {
                let last = g[g.len() - 1];
                let apart = line.centre_y() - last.centre_y();
                let over = last.rect.x1.min(line.rect.x1) - last.rect.x0.max(line.rect.x0);
                let narrow = (last.rect.x1 - last.rect.x0).min(line.rect.x1 - line.rect.x0);
                apart <= 2.2 * last.size.max(line.size) && over >= 0.3 * narrow
            });
            match near {
                Some(g) => groups[g].push(line),
                None => groups.push(vec![line]),
            }
        }
        for g in groups {
            let top = g
                .iter()
                .map(|l| from_frame(dir, l.rect).y0)
                .fold(f32::MAX, f32::min);
            out.push(Group {
                top,
                lines: g.into_iter().cloned().collect(),
            });
        }
    }
    out.sort_by(|a, b| a.top.total_cmp(&b.top));
    out
}

/// The lines of a page that run to the right, kept small (no runs, no styles), for the search
/// of running lines over a whole document that is read page by page (Compare Documents, #124).
pub fn page_data(page: &PageText, size: Option<(f32, f32)>) -> PageData {
    let mut lines = crate::textflow::plain_lines(page);
    for line in &mut lines {
        line.runs = Vec::new();
    }
    PageData {
        lines,
        turned: Vec::new(),
        size,
    }
}

/// The rectangles of the running headers, footers and page numbers of every page (the lines
/// [`find_edges`] marks; only text that runs to the right).
pub fn running_rects(pages: &[PageData]) -> Vec<Vec<TextRect>> {
    let mut sizes: Vec<f32> = Vec::new();
    for line in pages.iter().flat_map(|p| &p.lines) {
        // The weight of `textflow::body_size`: a line counts as often as it has letters / 8.
        let n = line.text.chars().count().div_ceil(8).max(1);
        sizes.extend(std::iter::repeat_n(line.size, n));
    }
    let marks = find_edges(pages, crate::textflow::median(&mut sizes));
    pages
        .iter()
        .zip(&marks.lines)
        .map(|(page, marked)| {
            page.lines
                .iter()
                .zip(marked)
                .filter(|(_, m)| **m)
                .map(|(l, _)| l.rect)
                .collect()
        })
        .collect()
}

#[cfg(test)]
#[path = "textflow_edges_tests.rs"]
mod tests;
