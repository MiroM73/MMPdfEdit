//! Generating bookmarks (#85) from the styled lines of the pages (`pdf::styles`): from headings
//! (text larger or bolder than the body), from a table of contents (`Title ..... 12`), or one per
//! page. Pure and unit tested; the pages are read once on the worker, so changing an option only
//! runs this again. The result is a flat list with levels, which the review window edits.

use std::collections::{HashMap, HashSet};

use crate::pdf::links::LinkTarget;
use crate::pdf::styles::{PageStyles, StyledLine, roman_value};
use crate::pdf::text::TextDir;

/// How the bookmarks are made.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    #[default]
    Headings,
    Contents,
    Pages,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Options {
    pub method: Method,
    /// How many levels are kept (1–6).
    pub max_levels: usize,
    /// Titles shorter than this are left out.
    pub min_len: usize,
    /// Leave out lines that repeat at the top or bottom of many pages (running headers, footers).
    pub skip_running: bool,
    /// Leave out the largest text when it occurs only once, on the first page (the title).
    pub skip_title: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            method: Method::Headings,
            max_levels: 3,
            min_len: 2,
            skip_running: true,
            skip_title: true,
        }
    }
}

/// A generated bookmark: its place (page as shown, 0-based, and the y of the place in view
/// points) and its level (0 = top). `verified`: the page is known for sure (a heading, a link of
/// the table of contents, or its title found on that page).
#[derive(Clone, Debug, PartialEq)]
pub struct GenItem {
    pub title: String,
    pub page: usize,
    pub y: f32,
    pub level: usize,
    pub keep: bool,
    pub verified: bool,
}

/// The pages have text at all (a scan without a text layer has none).
#[cfg(test)]
pub fn has_text(pages: &[PageStyles]) -> bool {
    pages.iter().any(|p| !p.lines.is_empty())
}

pub fn generate(
    pages: &[PageStyles],
    labels: &[String],
    options: &Options,
    page_title: &dyn Fn(usize) -> String,
) -> Vec<GenItem> {
    match options.method {
        Method::Pages => (0..pages.len())
            .map(|page| GenItem {
                title: page_title(page),
                page,
                y: 0.0,
                level: 0,
                keep: true,
                verified: true,
            })
            .collect(),
        Method::Headings => headings(pages, options),
        Method::Contents => contents(pages, labels, options),
    }
}

/// Rounds a size to half a point.
fn half(size: f32) -> f32 {
    (size * 2.0).round() / 2.0
}

/// A title as a bookmark: one line, no control characters; `None` when it is too short or has no
/// letter.
fn clean(text: &str, min_len: usize) -> Option<String> {
    let text: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text: String = text
        .chars()
        .take(crate::pdf::edit::outline::MAX_TITLE)
        .collect();
    (text.chars().count() >= min_len.max(1) && text.chars().any(char::is_alphabetic))
        .then_some(text)
}

/// The text of a line with its digits made alike (a running header with the page number in it).
fn running_key(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_ascii_digit() {
                '#'
            } else {
                c.to_ascii_lowercase()
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether a line is only a page number (digits or a roman numeral).
fn only_number(text: &str) -> bool {
    let t = text.trim();
    !t.is_empty() && (t.chars().all(|c| c.is_ascii_digit()) || roman_value(t).is_some())
}

/// The lines at the top or bottom of the pages that repeat on several pages: running headers and
/// footers (their keys).
fn running_lines(pages: &[PageStyles]) -> HashSet<String> {
    let mut seen: HashMap<String, HashSet<usize>> = HashMap::new();
    for (index, page) in pages.iter().enumerate() {
        let band = page.height * 0.08;
        for line in &page.lines {
            if line.rect.y1 < band || line.rect.y0 > page.height - band {
                seen.entry(running_key(&line.text))
                    .or_default()
                    .insert(index);
            }
        }
    }
    let need = 3.min(pages.len().max(2));
    seen.into_iter()
        .filter(|(_, on)| on.len() >= need)
        .map(|(key, _)| key)
        .collect()
}

/// The lines that can be read as content: running the usual way, not a running header or footer,
/// not just a page number.
fn content_lines<'a>(
    page: &'a PageStyles,
    running: &'a HashSet<String>,
) -> impl Iterator<Item = &'a StyledLine> + 'a {
    let band = page.height * 0.08;
    page.lines.iter().filter(move |l| {
        let edge = l.rect.y1 < band || l.rect.y0 > page.height - band;
        l.dir == TextDir::Right
            && !only_number(&l.text)
            && !(edge && running.contains(&running_key(&l.text)))
    })
}

/// A line of a table of contents: a number at its end, set apart by leaders or a wide gap.
fn toc_number(line: &StyledLine) -> Option<&str> {
    let t = line.trailing.as_ref()?;
    (t.leaders || t.gap >= line.size.max(1.0) * 2.0).then_some(t.number.as_str())
}

/// Whether a page is a table of contents: enough lines, most of them with a page number, the
/// numbers mostly growing.
fn is_toc_page(page: &PageStyles, running: &HashSet<String>) -> bool {
    let lines: Vec<&StyledLine> = content_lines(page, running).collect();
    let numbers: Vec<usize> = lines
        .iter()
        .filter_map(|l| toc_number(l))
        .filter_map(|n| n.parse().ok().or_else(|| roman_value(n)))
        .collect();
    if lines.len() < 5 || numbers.len() * 10 < lines.len() * 4 || numbers.len() < 3 {
        return false;
    }
    let falls = numbers.windows(2).filter(|w| w[1] < w[0]).count();
    falls * 5 <= numbers.len()
}

/// The table-of-contents pages among the first pages.
fn toc_pages(pages: &[PageStyles], running: &HashSet<String>) -> Vec<usize> {
    (0..pages.len().min(30))
        .filter(|&p| is_toc_page(&pages[p], running))
        .collect()
}

fn headings(pages: &[PageStyles], options: &Options) -> Vec<GenItem> {
    let running = if options.skip_running {
        running_lines(pages)
    } else {
        HashSet::new()
    };
    let toc_list = toc_pages(pages, &running);
    let tocs: HashSet<usize> = toc_list.iter().copied().collect();
    // Before the table of contents are the title pages: their large text is no heading.
    let front = if options.skip_title {
        toc_list.first().copied().unwrap_or(0)
    } else {
        0
    };
    // The size of the body text: the one most characters have.
    let mut weight: HashMap<u32, usize> = HashMap::new();
    for (p, page) in pages.iter().enumerate() {
        if tocs.contains(&p) {
            continue;
        }
        for line in content_lines(page, &running) {
            *weight.entry((half(line.size) * 2.0) as u32).or_default() += line.text.len();
        }
    }
    let Some(body) = weight
        .iter()
        .max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0)))
        .map(|(s, _)| *s as f32 / 2.0)
    else {
        return Vec::new();
    };
    let bigger = body + (body * 0.1).max(1.0);

    // Candidates, multi-line headings merged: (page, line rect top, size, bold, text).
    struct Cand {
        page: usize,
        y: f32,
        bottom: f32,
        size: f32,
        bold: bool,
        text: String,
    }
    let mut cands: Vec<Cand> = Vec::new();
    for (p, page) in pages.iter().enumerate() {
        if tocs.contains(&p) || p < front {
            continue;
        }
        let lines: Vec<&StyledLine> = content_lines(page, &running).collect();
        for (i, line) in lines.iter().enumerate() {
            let size = half(line.size);
            // A bold line between bold lines of its size is part of a bold paragraph.
            let bold_near = |n: Option<&&StyledLine>| {
                n.is_some_and(|n| n.bold && (half(n.size) - size).abs() < 0.6)
            };
            let paragraph = bold_near(lines.get(i + 1))
                || bold_near(i.checked_sub(1).and_then(|p| lines.get(p)));
            let heading = size >= bigger
                || (line.bold
                    && size >= body - 0.25
                    && line.text.chars().count() <= 80
                    && !paragraph);
            if !heading || line.text.chars().count() > 200 {
                continue;
            }
            match cands.last_mut() {
                Some(c)
                    if c.page == p
                        && (c.size - size).abs() < 0.6
                        && c.bold == line.bold
                        && line.rect.y0 - c.bottom < size * 0.8
                        && line.rect.y0 >= c.y =>
                {
                    c.text.push(' ');
                    c.text.push_str(&line.text);
                    c.bottom = line.rect.y1;
                }
                _ => cands.push(Cand {
                    page: p,
                    y: line.rect.y0,
                    bottom: line.rect.y1,
                    size,
                    bold: line.bold,
                    text: line.text.clone(),
                }),
            }
        }
    }
    // Styles: sizes within 0.6 pt are one; larger first, bold before regular.
    let mut sizes: Vec<f32> = cands.iter().map(|c| c.size).collect();
    sizes.sort_by(|a, b| b.total_cmp(a));
    let mut clusters: Vec<f32> = Vec::new();
    for s in sizes {
        if clusters.last().is_none_or(|&c| c - s >= 0.6) {
            clusters.push(s);
        }
    }
    let style_of = |c: &Cand| -> (usize, bool) {
        let cluster = clusters
            .iter()
            .position(|&k| (k - c.size).abs() < 0.6 || k < c.size)
            .unwrap_or(0);
        (cluster, c.bold)
    };
    let mut styles: Vec<(usize, bool)> = cands.iter().map(style_of).collect();
    styles.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
    styles.dedup();
    // A style that has many lines on its pages is text, not headings.
    styles.retain(|style| {
        let mut per_page: HashMap<usize, usize> = HashMap::new();
        for c in cands.iter().filter(|c| style_of(c) == *style) {
            *per_page.entry(c.page).or_default() += 1;
        }
        let lines: usize = per_page.values().sum();
        lines <= per_page.len() * 5
    });
    // The title of the document: the largest style, once, on the first page.
    if options.skip_title
        && let Some(&first) = styles.first()
    {
        let of_first: Vec<&Cand> = cands.iter().filter(|c| style_of(c) == first).collect();
        if of_first.len() == 1 && of_first[0].page == 0 && styles.len() > 1 {
            styles.remove(0);
        }
    }
    styles.truncate(options.max_levels.clamp(1, 6));
    cands
        .iter()
        .filter_map(|c| {
            let level = styles.iter().position(|s| *s == style_of(c))?;
            Some(GenItem {
                title: clean(&c.text, options.min_len)?,
                page: c.page,
                y: (c.y - 4.0).max(0.0),
                level,
                keep: true,
                verified: true,
            })
        })
        .collect()
}

/// Text made alike for comparing a title of the table of contents with a heading.
fn simple(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .take(24)
        .collect()
}

fn contents(pages: &[PageStyles], labels: &[String], options: &Options) -> Vec<GenItem> {
    let running = if options.skip_running {
        running_lines(pages)
    } else {
        HashSet::new()
    };
    let tocs = toc_pages(pages, &running);
    struct Entry {
        title: String,
        number: String,
        x: f32,
        /// A link of the table of contents over the line: (page, y).
        link: Option<(usize, f32)>,
    }
    let mut entries: Vec<Entry> = Vec::new();
    for &p in &tocs {
        let page = &pages[p];
        let lines: Vec<&StyledLine> = content_lines(page, &running).collect();
        let mut held: Option<&StyledLine> = None;
        for line in lines {
            let Some(number) = toc_number(line) else {
                held = Some(line);
                continue;
            };
            let t = line.trailing.as_ref().map_or(0, |t| t.number.len());
            let own = line.text[..line.text.len().saturating_sub(t)]
                .trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '.' | '·' | '…' | '_'))
                .to_string();
            // A title that wraps: the line before it, as large and not further left, close above.
            let mut title = own;
            let mut x = line.rect.x0;
            if let Some(prev) = held.take()
                && (half(prev.size) - half(line.size)).abs() < 0.6
                && prev.rect.x0 <= line.rect.x0 + 2.0
                && line.rect.y0 - prev.rect.y1 < line.size * 0.6
            {
                title = format!("{} {}", prev.text, title);
                x = prev.rect.x0;
            }
            let link = page.links.iter().find_map(|l| {
                let overlaps = l.rect.x0 < line.rect.x1
                    && l.rect.x1 > line.rect.x0
                    && l.rect.y0 < line.rect.y1
                    && l.rect.y1 > line.rect.y0;
                match &l.target {
                    LinkTarget::Page { page, at, .. } if overlaps => {
                        Some((*page, at.and_then(|(_, y)| y).unwrap_or(0.0)))
                    }
                    _ => None,
                }
            });
            entries.push(Entry {
                title,
                number: number.to_string(),
                x,
                link,
            });
        }
    }
    if entries.is_empty() {
        return Vec::new();
    }
    // Levels from the left edges (within 6 pt).
    let mut xs: Vec<f32> = entries.iter().map(|e| e.x).collect();
    xs.sort_by(f32::total_cmp);
    let mut columns: Vec<f32> = Vec::new();
    for x in xs {
        if columns.last().is_none_or(|&c| x - c > 6.0) {
            columns.push(x);
        }
    }
    let level_of = |x: f32| {
        columns
            .iter()
            .rposition(|&c| x >= c - 0.5)
            .unwrap_or(0)
            .min(options.max_levels.clamp(1, 6) - 1)
    };
    // Where a title is found as a line of a page after the table of contents.
    let after = tocs.last().map_or(0, |&p| p + 1);
    let found_on = |title: &str, page: usize| -> Option<f32> {
        let key = simple(title);
        if key.len() < 3 {
            return None;
        }
        pages.get(page)?.lines.iter().find_map(|l| {
            let k = simple(&l.text);
            (k.starts_with(&key) || key.starts_with(&k) && k.len() >= 3)
                .then_some((l.rect.y0 - 4.0).max(0.0))
        })
    };
    // The offset between printed and physical pages most entries agree on.
    let mut votes: HashMap<isize, usize> = HashMap::new();
    for e in &entries {
        let Ok(printed) = e.number.parse::<usize>() else {
            continue;
        };
        for page in after..pages.len() {
            if found_on(&e.title, page).is_some() {
                *votes.entry(page as isize - printed as isize).or_default() += 1;
                break;
            }
        }
    }
    let offset = votes
        .iter()
        .max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0)))
        .filter(|(_, n)| **n >= 2)
        .map_or(-1, |(k, _)| *k);
    entries
        .iter()
        .filter_map(|e| {
            let (page, y, verified) = if let Some((page, y)) = e.link {
                (page, y, true)
            } else if let Some(page) = labels
                .iter()
                .position(|l| !l.is_empty() && l.eq_ignore_ascii_case(&e.number))
            {
                let y = found_on(&e.title, page);
                (page, y.unwrap_or(0.0), y.is_some())
            } else {
                let printed: isize = e.number.parse().ok()?;
                let page = usize::try_from(printed + offset).ok()?;
                let y = found_on(&e.title, page);
                (page, y.unwrap_or(0.0), y.is_some())
            };
            (page < pages.len()).then_some(())?;
            Some(GenItem {
                title: clean(&e.title, options.min_len)?,
                page,
                y,
                level: level_of(e.x),
                keep: true,
                verified,
            })
        })
        .collect()
}

/// A generated bookmark with the ones below it.
#[derive(Clone, Debug, PartialEq)]
pub struct GenNode {
    pub item: GenItem,
    pub children: Vec<GenNode>,
}

/// The kept items as a tree: an item is a child of the nearest kept item before it with a smaller
/// level (no empty parents are made for a level that is skipped).
pub fn to_tree(items: &[GenItem]) -> Vec<GenNode> {
    fn insert(list: &mut Vec<GenNode>, item: GenItem) {
        match list.last_mut() {
            Some(last) if last.item.level < item.level => insert(&mut last.children, item),
            _ => list.push(GenNode {
                item,
                children: Vec::new(),
            }),
        }
    }
    let mut out = Vec::new();
    for item in items.iter().filter(|i| i.keep) {
        insert(&mut out, item.clone());
    }
    out
}

/// One level deeper (at most one deeper than the item before it).
pub fn indent(items: &mut [GenItem], i: usize) {
    if i > 0 && i < items.len() && items[i].level <= items[i - 1].level {
        items[i].level += 1;
    }
}

/// One level up.
pub fn outdent(items: &mut [GenItem], i: usize) {
    if let Some(item) = items.get_mut(i) {
        item.level = item.level.saturating_sub(1);
    }
}

/// Where a dragged row lands relative to the row it is dropped on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    Before,
    After,
    /// As the last child.
    Into,
}

/// The end (exclusive) of the block of row `i`: the row and the deeper rows right below it.
pub fn block_end(items: &[GenItem], i: usize) -> usize {
    let level = items.get(i).map_or(0, |r| r.level);
    let rest = items.get(i + 1..).unwrap_or_default();
    i + 1 + rest.iter().take_while(|r| r.level > level).count()
}

/// Moves the block of row `from` (the row and its deeper rows below it) so that it sits before
/// the row `to` of the current list (`to == len` appends) and its first row gets `level`; the
/// rows of the block keep their distance from it. The level is limited to one deeper than the row
/// above the new place (0 at the top). Returns false (nothing changed) when `to` lies inside the
/// block itself or the move changes nothing.
pub fn move_block(items: &mut Vec<GenItem>, from: usize, to: usize, level: usize) -> bool {
    if from >= items.len() || to > items.len() {
        return false;
    }
    let end = block_end(items, from);
    if to > from && to < end {
        return false;
    }
    let before = items.clone();
    let block: Vec<GenItem> = items.drain(from..end).collect();
    let at = if to >= end { to - block.len() } else { to };
    let max = if at == 0 { 0 } else { items[at - 1].level + 1 };
    let new = level.min(max);
    let root = block[0].level;
    for (k, mut row) in block.into_iter().enumerate() {
        row.level = row.level - root + new;
        items.insert(at + k, row);
    }
    // The rows below keep at most one level more than the row above them.
    let mut prev = None;
    for row in items.iter_mut() {
        row.level = row.level.min(prev.map_or(0, |p: usize| p + 1));
        prev = Some(row.level);
    }
    let changed = items.iter().zip(&before).any(|(a, b)| a.level != b.level)
        || items
            .iter()
            .zip(&before)
            .any(|(a, b)| a.title != b.title || a.page != b.page || a.y != b.y);
    if !changed {
        *items = before;
    }
    changed
}

/// Drops the block of row `from` on row `onto`: before it, after its block, or as its last
/// child. Dropping on the block itself is refused.
pub fn move_to(items: &mut Vec<GenItem>, from: usize, onto: usize, zone: Zone) -> bool {
    if from >= items.len() || onto >= items.len() {
        return false;
    }
    if onto >= from && onto < block_end(items, from) {
        return false;
    }
    let level = items[onto].level;
    match zone {
        Zone::Before => move_block(items, from, onto, level),
        Zone::After => move_block(items, from, block_end(items, onto), level),
        Zone::Into => move_block(items, from, block_end(items, onto), level + 1),
    }
}

#[cfg(test)]
#[path = "outline_gen_tests.rs"]
mod tests;
