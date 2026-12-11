//! Text of a page: characters with their boxes, plus pure helpers for searching and selecting.
//!
//! All coordinates are PDF points with the origin at the **top left of the page after its rotation**
//! (the same space the viewer uses), so the UI never deals with rotation or page boxes.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// A rectangle in points, `x0 <= x1`, `y0 <= y1`, y down.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TextRect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl TextRect {
    pub fn is_empty(&self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }

    /// Distance of a point from the rectangle (0 inside).
    pub fn distance(&self, x: f32, y: f32) -> f32 {
        let dx = (self.x0 - x).max(x - self.x1).max(0.0);
        let dy = (self.y0 - y).max(y - self.y1).max(0.0);
        dx.hypot(dy)
    }

    pub fn union(&self, o: &TextRect) -> TextRect {
        TextRect {
            x0: self.x0.min(o.x0),
            y0: self.y0.min(o.y0),
            x1: self.x1.max(o.x1),
            y1: self.y1.max(o.y1),
        }
    }
}

/// The way text runs as it is seen on the screen (#66): to the right, downwards (turned by 90°
/// clockwise), to the left (upside down) or upwards.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextDir {
    #[default]
    Right,
    Down,
    Left,
    Up,
}

impl TextDir {
    /// The direction of a glyph PDFium turned by `angle` degrees (clockwise, user space) on a page
    /// shown turned by `rotate` degrees clockwise; a slanted one counts as running to the right.
    pub fn from_angle(angle: f32, rotate: u16) -> Self {
        let seen = (angle + f32::from(rotate)).rem_euclid(360.0);
        let quarter = (seen / 90.0).round();
        if (seen - quarter * 90.0).abs() > 10.0 {
            return Self::Right;
        }
        match quarter as i32 % 4 {
            1 => Self::Down,
            2 => Self::Left,
            3 => Self::Up,
            _ => Self::Right,
        }
    }

    /// Text that runs up or down the screen.
    pub fn is_vertical(self) -> bool {
        matches!(self, Self::Down | Self::Up)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextChar {
    pub ch: char,
    /// The box of the glyph; empty for characters without one (generated line breaks, spaces).
    pub rect: TextRect,
    pub dir: TextDir,
}

/// A line of marked text: its box in view coordinates and the way its text runs.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TextLine {
    pub rect: TextRect,
    pub dir: TextDir,
}

impl From<TextRect> for TextLine {
    fn from(rect: TextRect) -> Self {
        Self {
            rect,
            dir: TextDir::Right,
        }
    }
}

/// A piece of the text of a page: what Copy puts on the clipboard, and the rectangles of its lines
/// (marking the text, #13).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Copied {
    pub text: String,
    pub rects: Vec<TextLine>,
}

impl PageText {
    /// The characters `a..=b` (either may be the larger one).
    pub fn copy(&self, a: usize, b: usize) -> Copied {
        Copied {
            text: self.text_between(a, b),
            rects: self.lines(a, b),
        }
    }
}

/// The characters of one page in reading order, as PDFium reports them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageText {
    pub chars: Vec<TextChar>,
}

/// A page with more characters than this is cut (a damaged file must not eat the memory).
pub const MAX_PAGE_CHARS: usize = 200_000;
/// A search keeps at most this many hits, over all its pages and documents (`.` would otherwise
/// give one for every character).
pub const MAX_HITS: usize = 10_000;
/// The longest a regular expression may work on one page. Restarting inside the text can make a
/// pattern quadratic in the length of the page, and the worker must stay free for the view.
const REGEX_PAGE_TIME: Duration = Duration::from_millis(200);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SearchOptions {
    pub match_case: bool,
    /// A hit must not touch a letter or a digit on either side.
    pub whole_words: bool,
    /// The query is a regular expression (syntax of the `regex` crate).
    pub regex: bool,
}

/// A found piece of text: `len` characters from char index `start`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub start: usize,
    pub len: usize,
}

impl PageText {
    /// The text of chars `from..=to` as it is copied (indices are clamped; reversed ones are
    /// swapped). A [`LINE_HYPHEN`] is written as the page shows it: `-` and the line break the
    /// engine dropped.
    pub fn text_between(&self, a: usize, b: usize) -> String {
        if self.chars.is_empty() {
            return String::new();
        }
        let (from, to) = (a.min(b), a.max(b).min(self.chars.len() - 1));
        let mut out = String::new();
        let mut chars = self.chars[from.min(to)..=to]
            .iter()
            .map(|c| c.ch)
            .peekable();
        while let Some(c) = chars.next() {
            if c != LINE_HYPHEN {
                out.push(c);
                continue;
            }
            out.push('-');
            // No break after the last character, and no second one.
            if chars.peek().is_some_and(|n| !matches!(n, '\r' | '\n')) {
                out.push_str("\r\n");
            }
        }
        out
    }

    /// The whole text of the page (the text of a copy of every character).
    pub fn all_text(&self) -> String {
        self.text_between(0, self.chars.len().saturating_sub(1))
    }

    /// The index of the character nearest to the point (a character with a box only), if any is
    /// within `max_distance` points.
    pub fn char_at(&self, x: f32, y: f32, max_distance: f32) -> Option<usize> {
        let mut best: Option<(usize, f32)> = None;
        for (i, c) in self.chars.iter().enumerate() {
            if c.rect.is_empty() {
                continue;
            }
            let d = c.rect.distance(x, y);
            if d <= max_distance && best.is_none_or(|(_, bd)| d < bd) {
                best = Some((i, d));
            }
        }
        best.map(|(i, _)| i)
    }

    /// One rectangle per line for chars `from..=to`: the boxes of neighbours on the same line are
    /// merged (a hit or a selection is drawn as a few bars, not one rectangle per letter).
    pub fn line_rects(&self, a: usize, b: usize) -> Vec<TextRect> {
        self.lines(a, b).into_iter().map(|l| l.rect).collect()
    }

    /// The lines of chars `from..=to` with the way their text runs: neighbours that run the same
    /// way and lie on one line (side by side, or one under the other for text that runs up or
    /// down the screen) are merged.
    pub fn lines(&self, a: usize, b: usize) -> Vec<TextLine> {
        let mut out: Vec<TextLine> = Vec::new();
        if self.chars.is_empty() {
            return out;
        }
        let (from, to) = (a.min(b), a.max(b).min(self.chars.len() - 1));
        for c in self.chars.get(from..=to).unwrap_or(&[]) {
            if c.rect.is_empty() {
                continue;
            }
            match out.last_mut() {
                Some(last) if last.dir == c.dir && same_line(&last.rect, &c.rect, c.dir) => {
                    last.rect = last.rect.union(&c.rect);
                }
                _ => out.push(TextLine {
                    rect: c.rect,
                    dir: c.dir,
                }),
            }
        }
        out
    }
}

/// Joins the texts of the pages of a selection, a line break between pages (the same `\r\n` the
/// engine puts between lines); pages without text add nothing.
pub fn join_pages<'a>(pages: impl IntoIterator<Item = &'a str>) -> String {
    let mut out = String::new();
    for page in pages.into_iter().filter(|p| !p.is_empty()) {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push_str("\r\n");
        }
        out.push_str(page);
    }
    out
}

/// Two boxes belong to one line when they overlap across the line by more than half of the
/// smaller one: vertically for text that runs sideways, horizontally for text that runs up or down.
fn same_line(a: &TextRect, b: &TextRect, dir: TextDir) -> bool {
    if dir.is_vertical() {
        let overlap = a.x1.min(b.x1) - a.x0.max(b.x0);
        overlap > 0.5 * (a.x1 - a.x0).min(b.x1 - b.x0)
    } else {
        let overlap = a.y1.min(b.y1) - a.y0.max(b.y0);
        overlap > 0.5 * (a.y1 - a.y0).min(b.y1 - b.y0)
    }
}

/// Lower case for a case-insensitive comparison; one char to one char, so indices stay valid.
fn fold(c: char) -> char {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}

/// What PDFium reports in place of the hyphen that ends a line after a letter (the line break is
/// dropped). It stands for a word divided in two as well as for a real hyphen (`well-` / `known`),
/// so a search takes it as a hyphen that may be there or not.
pub const LINE_HYPHEN: char = '\u{2}';

/// The searched form of a page: (char, index in the page). A run of whitespace is one space at the
/// index of its first char; nothing separates a [`LINE_HYPHEN`] from the second half of the word.
fn haystack(text: &PageText, key: impl Fn(char) -> char) -> Vec<(char, usize)> {
    let mut hay: Vec<(char, usize)> = Vec::with_capacity(text.chars.len());
    for (i, c) in text.chars.iter().enumerate() {
        if c.ch == LINE_HYPHEN {
            hay.push((LINE_HYPHEN, i));
        } else if c.ch.is_whitespace() || c.ch.is_control() {
            if hay
                .last()
                .is_none_or(|(l, _)| !matches!(*l, ' ' | LINE_HYPHEN))
            {
                hay.push((' ', i));
            }
        } else {
            hay.push((key(c.ch), i));
        }
    }
    hay
}

/// Where the match of `needle` that starts at `hay[from]` ends (exclusive), if there is one. A
/// [`LINE_HYPHEN`] matches a `-` of the needle and is otherwise stepped over.
fn match_at(hay: &[(char, usize)], from: usize, needle: &[char]) -> Option<usize> {
    let (mut at, mut matched) = (from, 0);
    while matched < needle.len() {
        let (c, _) = *hay.get(at)?;
        if c == needle[matched] || (c == LINE_HYPHEN && needle[matched] == '-') {
            matched += 1;
        } else if c != LINE_HYPHEN || at == from {
            return None;
        }
        at += 1;
    }
    Some(at)
}

/// A hit may not touch these when only whole words are searched.
fn in_word(hay: &[(char, usize)], at: usize) -> bool {
    hay.get(at)
        .is_some_and(|(c, _)| c.is_alphanumeric() || *c == LINE_HYPHEN)
}

/// The hit of `hay[from..to]` (not empty).
fn hit_of(hay: &[(char, usize)], from: usize, to: usize) -> Hit {
    let start = hay[from].1;
    Hit {
        start,
        len: hay[to - 1].1 - start + 1,
    }
}

/// A query ready to be matched against pages, built once per search.
#[derive(Debug)]
pub struct Matcher {
    query: String,
    options: SearchOptions,
    pattern: Pattern,
    /// See [`REGEX_PAGE_TIME`].
    page_time: Duration,
}

#[derive(Debug)]
enum Pattern {
    /// The characters to find, whitespace collapsed and folded like the page.
    Plain(Vec<char>),
    Regex(regex::Regex),
}

impl Matcher {
    /// Fails only for an invalid regular expression.
    pub fn new(query: &str, options: SearchOptions) -> Result<Self, regex::Error> {
        let pattern = if options.regex {
            // The pattern is taken as typed; the case option is a flag of the engine.
            let regex = regex::RegexBuilder::new(query)
                .case_insensitive(!options.match_case)
                .build()?;
            Pattern::Regex(regex)
        } else {
            let mut needle: Vec<char> = Vec::new();
            for c in query.trim().chars() {
                if c.is_whitespace() || c.is_control() {
                    if needle.last() != Some(&' ') {
                        needle.push(' ');
                    }
                } else if options.match_case {
                    needle.push(c);
                } else {
                    needle.push(fold(c));
                }
            }
            Pattern::Plain(needle)
        };
        Ok(Self {
            query: query.to_owned(),
            options,
            pattern,
            page_time: REGEX_PAGE_TIME,
        })
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn options(&self) -> SearchOptions {
        self.options
    }

    /// Finds the query in the text of a page. Whitespace and line breaks of the page (and of a
    /// plain query) count as one space, so a phrase is found across a line break. A word divided
    /// at a line end ([`LINE_HYPHEN`]) is found whole and with its hyphen. Hits do not overlap.
    /// With `whole_words` a match inside a longer word or number is not a hit. The flag says
    /// that the page was searched only in part ([`REGEX_PAGE_TIME`]).
    pub fn find(&self, text: &PageText) -> (Vec<Hit>, bool) {
        match &self.pattern {
            Pattern::Plain(needle) => {
                let match_case = self.options.match_case;
                let hay = haystack(text, |c| if match_case { c } else { fold(c) });
                (plain_hits(&hay, needle, self.options.whole_words), false)
            }
            Pattern::Regex(regex) => {
                let deadline = Instant::now() + self.page_time;
                let hay = haystack(text, |c| c);
                regex_hits(&hay, regex, self.options.whole_words, deadline)
            }
        }
    }

    /// [`Matcher::find`] with the snippet of every hit. `claimed` counts the hits of the whole
    /// search: no more than one over [`MAX_HITS`] are built (that one tells the UI that there
    /// are more).
    pub fn find_with_snippets(&self, text: &PageText, claimed: &AtomicUsize) -> PageFound {
        let (hits, cut) = self.find(text);
        let before = claimed.fetch_add(hits.len(), Ordering::Relaxed);
        let found = hits
            .into_iter()
            .take((MAX_HITS + 1).saturating_sub(before))
            .map(|hit| Found {
                hit,
                snippet: snippet(text, hit, SNIPPET_CONTEXT),
            })
            .collect();
        PageFound { found, cut }
    }
}

/// Is the match `hay[from..to]` a part of a longer word or number?
fn inside_word(hay: &[(char, usize)], from: usize, to: usize) -> bool {
    (from > 0 && in_word(hay, from - 1)) || in_word(hay, to)
}

fn plain_hits(hay: &[(char, usize)], needle: &[char], whole_words: bool) -> Vec<Hit> {
    let mut hits = Vec::new();
    if needle.is_empty() {
        return hits;
    }
    let mut i = 0;
    while i < hay.len() {
        let end = match_at(hay, i, needle).filter(|&end| !whole_words || !inside_word(hay, i, end));
        match end {
            Some(end) => {
                hits.push(hit_of(hay, i, end));
                i = end;
            }
            None => i += 1,
        }
    }
    hits
}

/// A regular expression cannot take a [`LINE_HYPHEN`] as "there or not", so a page with one is
/// searched twice: with the halves joined, and with a `-` between them for the matches that need
/// it (`well-known`).
fn regex_hits(
    hay: &[(char, usize)],
    regex: &regex::Regex,
    whole_words: bool,
    deadline: Instant,
) -> (Vec<Hit>, bool) {
    let mut cut = false;
    let mut ranges = |hay: &[(char, usize)]| {
        let (found, stopped) = regex_ranges(hay, regex, whole_words, deadline);
        cut |= stopped;
        found
    };
    if !hay.iter().any(|(c, _)| *c == LINE_HYPHEN) {
        let hits = ranges(hay)
            .into_iter()
            .map(|(a, b)| hit_of(hay, a, b))
            .collect();
        return (hits, cut);
    }
    let joined: Vec<(char, usize)> = hay
        .iter()
        .copied()
        .filter(|(c, _)| *c != LINE_HYPHEN)
        .collect();
    let mut hits: Vec<Hit> = ranges(&joined)
        .into_iter()
        .map(|(a, b)| hit_of(&joined, a, b))
        .collect();
    hits.extend(
        ranges(hay)
            .into_iter()
            .filter(|&(a, b)| hay[a..b].iter().any(|(c, _)| *c == LINE_HYPHEN))
            .map(|(a, b)| hit_of(hay, a, b)),
    );
    // Of two overlapping hits the one that starts first (then the longer one) stays.
    hits.sort_by_key(|h| (h.start, std::cmp::Reverse(h.len)));
    let mut end = 0;
    hits.retain(|h| {
        let keep = h.start >= end;
        if keep {
            end = h.start + h.len;
        }
        keep
    });
    (hits, cut)
}

/// The matches of `regex` as ranges of `hay`. Matches of nothing or of spaces only are not hits.
/// Stops at `deadline`, keeping what was found; the flag says that it did.
fn regex_ranges(
    hay: &[(char, usize)],
    regex: &regex::Regex,
    whole_words: bool,
    deadline: Instant,
) -> (Vec<(usize, usize)>, bool) {
    let mut text = String::with_capacity(hay.len());
    // The byte where every element of `hay` starts (letters such as `č` take more than one).
    let mut starts = Vec::with_capacity(hay.len());
    for &(c, _) in hay {
        starts.push(text.len());
        text.push(if c == LINE_HYPHEN { '-' } else { c });
    }
    let element = |byte: usize| starts.partition_point(|&s| s < byte);
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(m) = regex.find_at(&text, at) {
        let (from, to) = (element(m.start()), element(m.end()));
        let rejected = hay[from..to].iter().all(|(c, _)| *c == ' ')
            || (whole_words && inside_word(hay, from, to));
        if rejected {
            // Go on one character after the start of the rejected match; for whole words at
            // the next place a word can start (a match right after a letter is never a hit).
            let next = (from + 1..hay.len()).find(|&i| !whole_words || !in_word(hay, i - 1));
            let Some(next) = next else {
                break;
            };
            at = starts[next];
        } else {
            out.push((from, to));
            at = m.end();
        }
        if Instant::now() >= deadline {
            return (out, true);
        }
    }
    (out, false)
}

/// A plain or regular expression search of one page (tests).
#[cfg(test)]
pub fn find(text: &PageText, query: &str, options: SearchOptions) -> Vec<Hit> {
    Matcher::new(query, options)
        .expect("valid query")
        .find(text)
        .0
}

/// Characters of context kept on each side of a hit in a snippet.
pub const SNIPPET_CONTEXT: usize = 40;
/// A hit longer than this is cut in its snippet (a phrase over several lines).
const SNIPPET_HIT_MAX: usize = 80;

/// The text around a hit for a results list: whitespace and line breaks are one space, `…` marks
/// a cut.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snippet {
    pub before: String,
    pub hit: String,
    pub after: String,
}

/// A hit with its snippet (what the worker answers to a find job).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub hit: Hit,
    pub snippet: Snippet,
}

/// The answer to a find job: the hits of one page.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageFound {
    pub found: Vec<Found>,
    /// The page was searched only in part (a regular expression ran out of time).
    pub cut: bool,
}

/// Collapses runs of whitespace / control characters into one space; a [`LINE_HYPHEN`] is shown
/// as the hyphen it stands for.
fn collapse(chars: impl Iterator<Item = char>) -> String {
    let mut out = String::new();
    for c in chars {
        if c == LINE_HYPHEN {
            out.push('-');
        } else if c.is_whitespace() || c.is_control() {
            if !out.ends_with(' ') {
                out.push(' ');
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// The snippet of a hit: up to `context` chars on each side.
pub fn snippet(text: &PageText, hit: Hit, context: usize) -> Snippet {
    let len = text.chars.len();
    let start = hit.start.min(len);
    let end = (hit.start + hit.len).min(len);
    let from = start.saturating_sub(context);
    let to = (end + context).min(len);
    let chars = |a: usize, b: usize| text.chars[a..b].iter().map(|c| c.ch);
    let mut before = collapse(chars(from, start));
    if from > 0 {
        before.insert(0, '…');
    } else {
        before = before.trim_start().to_owned();
    }
    let mut matched = collapse(chars(start, end));
    if matched.chars().count() > SNIPPET_HIT_MAX {
        matched = matched.chars().take(SNIPPET_HIT_MAX).collect::<String>() + "…";
    }
    let mut after = collapse(chars(end, to));
    if to < len {
        after.push('…');
    } else {
        after = after.trim_end().to_owned();
    }
    Snippet {
        before,
        hit: matched,
        after,
    }
}

/// A page of the given text, one 10 x 10 box per char on a single line (tests).
#[cfg(test)]
pub fn sample(text: &str) -> PageText {
    PageText {
        chars: text
            .chars()
            .enumerate()
            .map(|(i, ch)| TextChar {
                ch,
                rect: TextRect {
                    x0: i as f32 * 10.0,
                    y0: 0.0,
                    x1: i as f32 * 10.0 + 10.0,
                    y1: 10.0,
                },
                dir: TextDir::Right,
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_joined_by_a_line_break() {
        assert_eq!(
            join_pages(["one", "", "two\r\n", "three"]),
            "one\r\ntwo\r\nthree"
        );
        assert_eq!(join_pages(["", ""]), "");
    }

    #[test]
    fn finds_case_insensitive_by_default() {
        let t = sample("Hello hello HELLO");
        let hits = find(&t, "hello", SearchOptions::default());
        assert_eq!(hits.len(), 3);
        assert_eq!(hits[1], Hit { start: 6, len: 5 });
        let options = SearchOptions {
            match_case: true,
            ..SearchOptions::default()
        };
        let exact = find(&t, "hello", options);
        assert_eq!(exact, vec![Hit { start: 6, len: 5 }]);
    }

    #[test]
    fn whitespace_and_line_breaks_are_one_space() {
        let t = sample("foo \r\n  bar");
        assert_eq!(
            find(&t, "foo bar", SearchOptions::default()),
            vec![Hit { start: 0, len: 11 }]
        );
        assert!(find(&t, "  ", SearchOptions::default()).is_empty());
        assert!(find(&t, "", SearchOptions::default()).is_empty());
    }

    #[test]
    fn whole_words_do_not_match_inside_a_word() {
        let whole = SearchOptions {
            whole_words: true,
            ..SearchOptions::default()
        };
        let starts = |text: &str, query: &str, options| -> Vec<usize> {
            find(&sample(text), query, options)
                .iter()
                .map(|h| h.start)
                .collect()
        };
        assert!(starts("concatenate", "cat", whole).is_empty());
        assert_eq!(starts("concatenate", "cat", SearchOptions::default()), [3]);
        // Punctuation, spaces, line breaks and the ends of the page are word boundaries.
        assert_eq!(
            starts("cat (cat)\r\ncat. cat", "cat", whole),
            [0, 5, 11, 16]
        );
        // A rejected match does not hide the next one; digits belong to the word.
        assert_eq!(starts("cats cat cat2 2cat", "cat", whole), [5]);
        assert_eq!(starts("aaa aa", "aa", whole), [4]);
        // Letters with diacritics are letters.
        assert_eq!(starts("čajník čaj", "čaj", whole), [7]);
        assert!(starts("račaj", "čaj", whole).is_empty());
        // A phrase is checked at its two ends only, and the case option still applies.
        assert_eq!(starts("big cat sat", "cat sat", whole), [4]);
        assert!(starts("bobcat sat", "cat sat", whole).is_empty());
        let both = SearchOptions {
            match_case: true,
            ..whole
        };
        assert_eq!(starts("Cat cat Cats", "Cat", both), [0]);
    }

    #[test]
    fn words_divided_at_a_line_end_are_joined() {
        // As PDFium reports `concate-` / `nate`: the marker, no line break.
        let mut t = sample("We concate\u{2}nate it");
        for c in &mut t.chars[11..] {
            c.rect.y0 += 20.0;
            c.rect.y1 += 20.0;
        }
        let whole = SearchOptions {
            whole_words: true,
            ..SearchOptions::default()
        };
        for options in [SearchOptions::default(), whole] {
            let hits = find(&t, "concatenate", options);
            assert_eq!(hits, [Hit { start: 3, len: 12 }]);
            // Highlighted on both lines.
            assert_eq!(t.line_rects(3, 14).len(), 2);
            assert_eq!(find(&t, "concate-nate", options), hits);
        }
        // Neither half is a word of its own; without the option they are found as parts.
        assert!(find(&t, "concate", whole).is_empty());
        assert!(find(&t, "nate", whole).is_empty());
        assert_eq!(
            find(&t, "concate", SearchOptions::default()),
            [Hit { start: 3, len: 7 }]
        );
        assert_eq!(
            find(&t, "concate-", SearchOptions::default()),
            [Hit { start: 3, len: 8 }]
        );
        assert_eq!(
            find(&t, "-nate", SearchOptions::default()),
            [Hit { start: 10, len: 5 }]
        );
        // The halves are not two words any more.
        assert!(find(&t, "concate nate", SearchOptions::default()).is_empty());
        // A real hyphen at a line end stays findable; a line break after the marker is not a
        // space.
        let t = sample("a well\u{2}\r\nknown fact");
        assert_eq!(find(&t, "well-known fact", whole).len(), 1);
        assert_eq!(find(&t, "wellknown", whole).len(), 1);
        let t = sample("a well\u{2}known fact");
        let hit = find(&t, "known", SearchOptions::default())[0];
        assert_eq!(snippet(&t, hit, 100).before, "a well-");
        // After a digit or a space PDFium keeps `-` and the line break: not joined.
        let t = sample("10-\r\n20");
        assert!(find(&t, "10-20", SearchOptions::default()).is_empty());
        assert_eq!(find(&t, "10- 20", SearchOptions::default()).len(), 1);
    }

    fn regex() -> SearchOptions {
        SearchOptions {
            regex: true,
            ..SearchOptions::default()
        }
    }

    /// The texts of the hits, as they are on the page.
    fn matched(text: &str, query: &str, options: SearchOptions) -> Vec<String> {
        let page = sample(text);
        find(&page, query, options)
            .iter()
            .map(|h| {
                page.chars[h.start..h.start + h.len]
                    .iter()
                    .map(|c| c.ch)
                    .collect()
            })
            .collect()
    }

    #[test]
    fn regular_expressions_map_back_to_the_page() {
        // Letters of more than one byte before and inside a match.
        assert_eq!(
            find(
                &sample("žltý kôň 2026-12-07"),
                r"\d{4}-\d{2}-\d{2}",
                regex()
            ),
            [Hit { start: 9, len: 10 }]
        );
        assert_eq!(
            matched("čaj čučoriedka", "č[a-z]č\\p{L}+", regex()),
            ["čučoriedka"]
        );
        assert_eq!(
            matched("color colour", "colou?r", regex()),
            ["color", "colour"]
        );
        // A line break is one space of the searched text; the pattern is not normalized.
        assert_eq!(
            matched("foo \r\n bar", r"foo\s+bar", regex()),
            ["foo \r\n bar"]
        );
        assert_eq!(matched("foo \r\n bar", "o b", regex()), ["o \r\n b"]);
        assert!(matched("foo bar", "foo  bar", regex()).is_empty());
        assert_eq!(matched("a1 b2", "[a-z] ", regex()), Vec::<String>::new());
    }

    #[test]
    fn matches_of_nothing_are_not_hits() {
        for pattern in ["^", "$", "x*", r"\b", "|a", r"\s+"] {
            assert!(matched("abc def", pattern, regex()).is_empty(), "{pattern}");
        }
        assert_eq!(matched("baaab a", "a*", regex()), ["aaa", "a"]);
    }

    #[test]
    fn invalid_patterns_are_errors() {
        assert!(Matcher::new("(", regex()).is_err());
        assert!(Matcher::new("[a-", regex()).is_err());
        // The same text is an ordinary query without the option.
        assert_eq!(matched("f(x)", "(", SearchOptions::default()), ["("]);
    }

    #[test]
    fn regular_expressions_follow_match_case_and_whole_words() {
        let case = SearchOptions {
            match_case: true,
            ..regex()
        };
        assert_eq!(matched("Čaj čaj", "čaj", regex()), ["Čaj", "čaj"]);
        assert_eq!(matched("Čaj čaj", "čaj", case), ["čaj"]);
        let whole = SearchOptions {
            whole_words: true,
            ..regex()
        };
        assert_eq!(matched("cats cat 2cat cat_", "cat", whole), ["cat", "cat"]);
        assert_eq!(matched("12345 12", r"\d{2}", whole), ["12"]);
        assert_eq!(matched("račaj čaje čaj", "ča.", whole), ["čaj"]);
        let both = SearchOptions {
            match_case: true,
            ..whole
        };
        assert_eq!(matched("Cat cat Cats", "C\\w+", both), ["Cat", "Cats"]);
    }

    #[test]
    fn regular_expressions_join_words_divided_at_a_line_end() {
        let page = "We concate\u{2}nate a well\u{2}known fact";
        for pattern in ["concatenate", r"concat\w+", "concate-nate"] {
            assert_eq!(
                matched(page, pattern, regex()),
                ["concate\u{2}nate"],
                "{pattern}"
            );
        }
        assert_eq!(
            matched(page, "well-known|fact", regex()),
            ["well\u{2}known", "fact"]
        );
        assert_eq!(matched(page, "wellkn", regex()), ["well\u{2}kn"]);
        let whole = SearchOptions {
            whole_words: true,
            ..regex()
        };
        assert_eq!(
            matched(page, r"\p{L}{4,}", whole),
            ["concate\u{2}nate", "well\u{2}known", "fact"]
        );
        assert!(matched(page, "concate|nate|well|known", whole).is_empty());
        // Two markers: the second one is not an end of a word.
        assert!(matched("a\u{2}b\u{2}c", "a-b", whole).is_empty());
    }

    #[test]
    fn a_regular_expression_stops_at_its_time_limit() {
        let t = sample("cat cat cat");
        let mut m = Matcher::new("cat", regex()).unwrap();
        assert_eq!(m.find(&t).0.len(), 3);
        assert!(!m.find(&t).1);
        // No time at all: the first match is kept and the page is reported as cut.
        m.page_time = Duration::ZERO;
        assert_eq!(m.find(&t), (vec![Hit { start: 0, len: 3 }], true));
        // The same for a page that is searched twice, and not for a plain query.
        assert!(m.find(&sample("a cat con\u{2}cat")).1);
        let plain = Matcher::new("cat", SearchOptions::default()).unwrap();
        assert!(!plain.find(&t).1);
    }

    #[test]
    fn whole_words_restart_at_the_next_word() {
        let whole = SearchOptions {
            whole_words: true,
            ..regex()
        };
        // Rejected inside a word, then found after the following boundary.
        assert_eq!(matched("scat, cat", "cat", whole), ["cat"]);
        assert_eq!(matched("ab_cd", "[a-z]+", whole), ["ab", "cd"]);
        assert_eq!(matched("xa čč a", "a|čč", whole), ["čč", "a"]);
        // A match may start with something that is not a letter, right after a rejected one.
        assert_eq!(matched("a1 -2", r"-?\d", whole), ["-2"]);
    }

    #[test]
    fn a_search_builds_one_hit_over_the_limit_at_most() {
        let t = sample(&"a ".repeat(MAX_HITS - 1));
        let m = Matcher::new("a", SearchOptions::default()).unwrap();
        let claimed = AtomicUsize::new(0);
        assert_eq!(m.find_with_snippets(&t, &claimed).found.len(), MAX_HITS - 1);
        // The next page gets the room that is left, plus the one that tells there are more.
        assert_eq!(m.find_with_snippets(&t, &claimed).found.len(), 2);
        assert!(m.find_with_snippets(&t, &claimed).found.is_empty());
    }

    #[test]
    fn hits_do_not_overlap() {
        let t = sample("aaaa");
        assert_eq!(find(&t, "aa", SearchOptions::default()).len(), 2);
    }

    #[test]
    fn snippets_keep_the_context_and_mark_the_cuts() {
        let t = sample("alpha beta\r\ngamma delta epsilon");
        let hit = find(&t, "gamma", SearchOptions::default())[0];
        let s = snippet(&t, hit, 8);
        assert_eq!(s.hit, "gamma");
        assert_eq!(s.before, "…a beta ");
        assert_eq!(s.after, " delta e…");
        // Whole text in reach: no marks, edges trimmed.
        let s = snippet(&t, hit, 100);
        assert_eq!(s.before, "alpha beta ");
        assert_eq!(s.after, " delta epsilon");
        // A hit across a line break is one line; a long hit is cut.
        let t = sample(&format!("x {}", "word ".repeat(40)));
        let hit = Hit { start: 2, len: 150 };
        assert!(snippet(&t, hit, 5).hit.ends_with('…'));
    }

    #[test]
    fn text_between_is_clamped_and_order_free() {
        let t = sample("abcdef");
        assert_eq!(t.text_between(1, 3), "bcd");
        assert_eq!(t.text_between(3, 1), "bcd");
        assert_eq!(t.text_between(4, 99), "ef");
        assert_eq!(PageText::default().text_between(0, 3), "");
    }

    #[test]
    fn a_copied_line_end_hyphen_is_a_hyphen_and_a_line_break() {
        let t = sample("concate\u{2}nate");
        assert_eq!(t.text_between(0, 11), "concate-\r\nnate");
        // Up to the hyphen: no line break at the end. From it: the break stays.
        assert_eq!(t.text_between(0, 7), "concate-");
        assert_eq!(t.text_between(7, 11), "-\r\nnate");
        // A break that is there already is not doubled.
        let t = sample("well\u{2}\r\nknown");
        assert_eq!(t.text_between(0, 11), "well-\r\nknown");
    }

    #[test]
    fn char_at_picks_the_nearest_box() {
        let mut t = sample("abc");
        t.chars[1].rect = TextRect::default(); // no box: never picked
        assert_eq!(t.char_at(5.0, 5.0, 3.0), Some(0));
        assert_eq!(t.char_at(25.0, 5.0, 3.0), Some(2));
        assert_eq!(t.char_at(200.0, 5.0, 3.0), None);
    }

    #[test]
    fn line_rects_merge_a_line_and_split_lines() {
        let mut t = sample("abcd");
        t.chars[2].rect.y0 += 20.0; // the last two chars are on the next line
        t.chars[2].rect.y1 += 20.0;
        t.chars[3].rect.y0 += 20.0;
        t.chars[3].rect.y1 += 20.0;
        let r = t.line_rects(0, 3);
        assert_eq!(r.len(), 2);
        assert_eq!((r[0].x0, r[0].x1), (0.0, 20.0));
        assert_eq!((r[1].x0, r[1].x1), (20.0, 40.0));
    }

    /// #66: text that runs down the screen is one line, not a box per character; a column next
    /// to it is another line.
    #[test]
    fn lines_follow_text_that_runs_down() {
        let mut t = sample("abcde");
        for (i, c) in t.chars.iter_mut().enumerate() {
            let (x, y) = if i < 3 { (0.0, i) } else { (30.0, i - 3) };
            c.rect = TextRect {
                x0: x,
                y0: y as f32 * 8.0,
                x1: x + 12.0,
                y1: y as f32 * 8.0 + 8.0,
            };
            c.dir = TextDir::Down;
        }
        let lines = t.lines(0, 4);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].dir, TextDir::Down);
        assert_eq!(
            lines[0].rect,
            TextRect {
                x0: 0.0,
                y0: 0.0,
                x1: 12.0,
                y1: 24.0
            }
        );
        assert_eq!(
            lines[1].rect,
            TextRect {
                x0: 30.0,
                y0: 0.0,
                x1: 42.0,
                y1: 16.0
            }
        );
        // Sideways text stacked like this stays a box per line.
        for c in &mut t.chars {
            c.dir = TextDir::Right;
        }
        assert_eq!(t.lines(0, 2).len(), 3);
    }

    #[test]
    fn the_direction_counts_the_turn_of_the_page() {
        use TextDir::*;
        assert_eq!(TextDir::from_angle(0.0, 0), Right);
        assert_eq!(TextDir::from_angle(0.0, 90), Down);
        assert_eq!(TextDir::from_angle(0.0, 180), Left);
        assert_eq!(TextDir::from_angle(0.0, 270), Up);
        assert_eq!(TextDir::from_angle(270.0, 0), Up);
        assert_eq!(TextDir::from_angle(90.0, 0), Down);
        assert_eq!(TextDir::from_angle(270.0, 90), Right);
        assert_eq!(TextDir::from_angle(355.0, 90), Down);
        assert_eq!(TextDir::from_angle(45.0, 0), Right);
    }
}
