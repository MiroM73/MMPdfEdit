//! Text of a page: characters with their boxes, plus pure helpers for searching and selecting.
//!
//! All coordinates are PDF points with the origin at the **top left of the page after its rotation**
//! (the same space the viewer uses), so the UI never deals with rotation or page boxes.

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

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextChar {
    pub ch: char,
    /// The box of the glyph; empty for characters without one (generated line breaks, spaces).
    pub rect: TextRect,
}

/// The characters of one page in reading order, as PDFium reports them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageText {
    pub chars: Vec<TextChar>,
}

/// A page with more characters than this is cut (a damaged file must not eat the memory).
pub const MAX_PAGE_CHARS: usize = 200_000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SearchOptions {
    pub match_case: bool,
    /// A hit must not touch a letter or a digit on either side.
    pub whole_words: bool,
}

/// A found piece of text: `len` characters from char index `start`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub start: usize,
    pub len: usize,
}

impl PageText {
    /// The text of chars `from..=to` (indices are clamped; reversed ones are swapped).
    pub fn text_between(&self, a: usize, b: usize) -> String {
        if self.chars.is_empty() {
            return String::new();
        }
        let (from, to) = (a.min(b), a.max(b).min(self.chars.len() - 1));
        self.chars[from.min(to)..=to].iter().map(|c| c.ch).collect()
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
        let mut out: Vec<TextRect> = Vec::new();
        if self.chars.is_empty() {
            return out;
        }
        let (from, to) = (a.min(b), a.max(b).min(self.chars.len() - 1));
        for c in self.chars.get(from..=to).unwrap_or(&[]) {
            if c.rect.is_empty() {
                continue;
            }
            match out.last_mut() {
                Some(last) if same_line(last, &c.rect) => *last = last.union(&c.rect),
                _ => out.push(c.rect),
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

/// Two boxes belong to one line when they overlap vertically by more than half of the smaller one.
fn same_line(a: &TextRect, b: &TextRect) -> bool {
    let overlap = a.y1.min(b.y1) - a.y0.max(b.y0);
    overlap > 0.5 * (a.y1 - a.y0).min(b.y1 - b.y0)
}

/// Lower case for a case-insensitive comparison; one char to one char, so indices stay valid.
fn fold(c: char) -> char {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}

/// Finds `query` in the text of a page. Whitespace and line breaks of the page (and of the query)
/// count as one space, so a phrase is found across a line break. Hits do not overlap.
/// With `whole_words` a match inside a longer word or number is not a hit.
pub fn find(text: &PageText, query: &str, options: SearchOptions) -> Vec<Hit> {
    let key = |c: char| if options.match_case { c } else { fold(c) };
    // (char, index in the page); a run of whitespace is one space, at the index of its first char.
    let mut hay: Vec<(char, usize)> = Vec::with_capacity(text.chars.len());
    for (i, c) in text.chars.iter().enumerate() {
        if c.ch.is_whitespace() || c.ch.is_control() {
            if hay.last().is_none_or(|(l, _)| *l != ' ') {
                hay.push((' ', i));
            }
        } else {
            hay.push((key(c.ch), i));
        }
    }
    let mut needle: Vec<char> = Vec::new();
    for c in query.trim().chars() {
        if c.is_whitespace() || c.is_control() {
            if needle.last() != Some(&' ') {
                needle.push(' ');
            }
        } else {
            needle.push(key(c));
        }
    }
    let mut hits = Vec::new();
    if needle.is_empty() || needle.len() > hay.len() {
        return hits;
    }
    let mut i = 0;
    let in_word = |at: usize| hay.get(at).is_some_and(|(c, _)| c.is_alphanumeric());
    while i + needle.len() <= hay.len() {
        let matches = hay[i..i + needle.len()]
            .iter()
            .zip(&needle)
            .all(|((h, _), n)| h == n);
        let inside_word =
            options.whole_words && ((i > 0 && in_word(i - 1)) || in_word(i + needle.len()));
        if matches && !inside_word {
            let start = hay[i].1;
            let last = hay[i + needle.len() - 1].1;
            hits.push(Hit {
                start,
                len: last - start + 1,
            });
            i += needle.len();
        } else {
            i += 1;
        }
    }
    hits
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

/// Collapses runs of whitespace / control characters into one space.
fn collapse(chars: impl Iterator<Item = char>) -> String {
    let mut out = String::new();
    for c in chars {
        if c.is_whitespace() || c.is_control() {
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

/// [`find`] with the snippet of every hit.
pub fn find_with_snippets(text: &PageText, query: &str, options: SearchOptions) -> Vec<Found> {
    find(text, query, options)
        .into_iter()
        .map(|hit| Found {
            hit,
            snippet: snippet(text, hit, SNIPPET_CONTEXT),
        })
        .collect()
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
}
