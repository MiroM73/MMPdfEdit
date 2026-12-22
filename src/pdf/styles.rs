//! The lines of a page with the size and weight of their text (#85, generating bookmarks): what the
//! heading and table-of-contents analysis of `outline_gen.rs` works on. Read once per page on the
//! worker; everything after that is pure.

use super::links::PageLink;
use super::text::{TextDir, TextRect};

/// How many lines of one page and how many characters of one line are kept.
pub const MAX_LINES: usize = 400;
pub const MAX_LINE_CHARS: usize = 200;

/// A number at the end of a line (a page number of a table of contents).
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Trailing {
    /// The digits or the roman numeral as written.
    pub number: String,
    /// The space between the text before it and the number (points).
    pub gap: f32,
    /// Dots (or similar leaders) lead to the number.
    pub leaders: bool,
}

/// One line of a page.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StyledLine {
    pub text: String,
    /// The line in view coordinates (points, top left of the page as shown, y down).
    pub rect: TextRect,
    /// The font size of most of its characters (points, with the text matrix), rounded to 0.5.
    pub size: f32,
    /// Most of its characters are bold.
    pub bold: bool,
    pub dir: TextDir,
    pub trailing: Option<Trailing>,
}

/// The lines of a page, its size as shown and its links (a table of contents is often linked).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PageStyles {
    pub width: f32,
    pub height: f32,
    pub lines: Vec<StyledLine>,
    pub links: Vec<PageLink>,
}

/// A character as the engine reports it, for [`build_lines`].
#[derive(Clone, Debug, PartialEq)]
pub struct StyledChar {
    pub ch: char,
    pub rect: TextRect,
    pub size: f32,
    /// `None` when it was not asked (the weight is sampled, see [`build_lines`]).
    pub bold: Option<bool>,
    pub dir: TextDir,
}

/// Leaders between a title and its page number.
fn is_leader(c: char) -> bool {
    matches!(c, '.' | '·' | '…' | '_')
}

fn is_roman(c: char) -> bool {
    matches!(
        c.to_ascii_lowercase(),
        'i' | 'v' | 'x' | 'l' | 'c' | 'd' | 'm'
    )
}

/// The value of a roman numeral written the usual way (`xiv`, `MMXXVI`), all in one case; `None`
/// for anything else ("Civil" is a word).
pub fn roman_value(text: &str) -> Option<usize> {
    if text.is_empty()
        || !(text.chars().all(|c| c.is_ascii_lowercase())
            || text.chars().all(|c| c.is_ascii_uppercase()))
    {
        return None;
    }
    let value = |c: char| match c.to_ascii_lowercase() {
        'i' => Some(1),
        'v' => Some(5),
        'x' => Some(10),
        'l' => Some(50),
        'c' => Some(100),
        'd' => Some(500),
        'm' => Some(1000),
        _ => None,
    };
    let digits: Vec<usize> = text.chars().map(value).collect::<Option<_>>()?;
    let mut total = 0;
    for (i, &d) in digits.iter().enumerate() {
        if digits.get(i + 1).is_some_and(|&next| next > d) {
            total -= d as isize;
        } else {
            total += d as isize;
        }
    }
    let total = usize::try_from(total).ok().filter(|&t| t > 0)?;
    // Only the usual way of writing it: written back, it must be the same.
    (to_roman(total) == text.to_ascii_lowercase()).then_some(total)
}

fn to_roman(mut n: usize) -> String {
    const TABLE: [(usize, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut out = String::new();
    for (v, s) in TABLE {
        while n >= v {
            out.push_str(s);
            n -= v;
        }
    }
    out
}

/// The number at the end of a line: digits, or a roman numeral, with whitespace or leaders before
/// it; the gap is measured between the boxes of the characters.
pub fn trailing(chars: &[StyledChar]) -> Option<Trailing> {
    let last = chars.iter().rposition(|c| !c.ch.is_whitespace())?;
    let digits = chars[last].ch.is_ascii_digit();
    let fits = |c: char| {
        if digits {
            c.is_ascii_digit()
        } else {
            is_roman(c)
        }
    };
    if !fits(chars[last].ch) {
        return None;
    }
    // The number: the characters that fit, right before the end (no space inside).
    let mut start = last;
    while start > 0 && fits(chars[start - 1].ch) {
        start -= 1;
    }
    if start == 0 || last - start >= 6 {
        return None;
    }
    // It stands on its own: a space or a leader before it.
    let before = chars[start - 1].ch;
    if !(before.is_whitespace() || is_leader(before)) {
        return None;
    }
    let leaders = chars[..start]
        .iter()
        .rev()
        .take_while(|c| c.ch.is_whitespace() || is_leader(c.ch))
        .any(|c| is_leader(c.ch));
    // The last character before the number that is not a leader.
    let text_end = chars[..start]
        .iter()
        .rev()
        .find(|c| !c.ch.is_whitespace() && !is_leader(c.ch))?;
    let gap = (chars[start].rect.x0 - text_end.rect.x1).max(0.0);
    let number: String = chars[start..=last].iter().map(|c| c.ch).collect();
    if !digits && roman_value(&number).is_none() {
        return None;
    }
    Some(Trailing {
        number,
        gap,
        leaders,
    })
}

/// The most frequent value (sizes are rounded to 0.5 before).
fn majority(sizes: impl Iterator<Item = f32>) -> f32 {
    let mut counts: Vec<(f32, usize)> = Vec::new();
    for s in sizes {
        match counts.iter_mut().find(|(v, _)| (*v - s).abs() < 0.01) {
            Some((_, n)) => *n += 1,
            None => counts.push((s, 1)),
        }
    }
    counts
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.total_cmp(&a.0)))
        .map_or(0.0, |(v, _)| v)
}

/// Groups the characters of a page (in reading order) into lines: a line ends at a line break of
/// the engine; a word divided at a line end (`text::LINE_HYPHEN`) stays one line. Bold is decided
/// by the characters whose weight was asked (`bold: Some`): at least 70 % of them.
pub fn build_lines(chars: &[StyledChar]) -> Vec<StyledLine> {
    let mut lines = Vec::new();
    let mut current: Vec<StyledChar> = Vec::new();
    let flush = |current: &mut Vec<StyledChar>, lines: &mut Vec<StyledLine>| {
        let taken = std::mem::take(current);
        if lines.len() >= MAX_LINES {
            return;
        }
        let visible: Vec<&StyledChar> = taken
            .iter()
            .filter(|c| !c.ch.is_whitespace() && !c.rect.is_empty())
            .collect();
        if visible.is_empty() {
            return;
        }
        let text: String = taken.iter().map(|c| c.ch).collect();
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let rect = visible
            .iter()
            .skip(1)
            .fold(visible[0].rect, |r, c| r.union(&c.rect));
        let size = majority(visible.iter().map(|c| (c.size * 2.0).round() / 2.0));
        let asked: Vec<bool> = visible.iter().filter_map(|c| c.bold).collect();
        let bold =
            !asked.is_empty() && asked.iter().filter(|b| **b).count() * 10 >= asked.len() * 7;
        let dir = visible[0].dir;
        lines.push(StyledLine {
            trailing: trailing(&taken),
            text,
            rect,
            size,
            bold,
            dir,
        });
    };
    // A break of the engine is kept back until the next character: text that goes on to the right
    // on the same baseline (a page number set apart from its title) stays on the line.
    let mut broken = false;
    for c in chars {
        match c.ch {
            '\n' | '\r' => broken = true,
            super::text::LINE_HYPHEN => {}
            _ => {
                let visible = !c.ch.is_whitespace() && !c.rect.is_empty();
                if broken && visible {
                    let last = current
                        .iter()
                        .rev()
                        .find(|p| !p.ch.is_whitespace() && !p.rect.is_empty());
                    if last.is_some_and(|p| continues(p, c)) {
                        current.push(StyledChar {
                            ch: ' ',
                            rect: TextRect::default(),
                            ..c.clone()
                        });
                    } else {
                        flush(&mut current, &mut lines);
                    }
                    broken = false;
                }
                if current.len() < MAX_LINE_CHARS {
                    current.push(c.clone());
                }
            }
        }
    }
    flush(&mut current, &mut lines);
    lines
}

/// Whether `next` goes on the line of `last`: a page number (a digit or a small roman numeral
/// starts it – the other column of a two-column page is text) to the right of it, both running to
/// the right and sharing most of their height.
fn continues(last: &StyledChar, next: &StyledChar) -> bool {
    if last.dir != TextDir::Right
        || next.dir != TextDir::Right
        || !(next.ch.is_ascii_digit() || matches!(next.ch, 'i' | 'v' | 'x'))
    {
        return false;
    }
    let (a, b) = (last.rect, next.rect);
    let overlap = a.y1.min(b.y1) - a.y0.max(b.y0);
    let height = (a.y1 - a.y0).min(b.y1 - b.y0);
    b.x0 >= a.x1 - 1.0 && height > 0.0 && overlap >= height * 0.5
}

/// Whether a font name (after the subset prefix `ABCDEF+`) says it is bold.
pub fn bold_name(name: &str) -> bool {
    let name = name.split_once('+').map_or(name, |(_, rest)| rest);
    let lower = name.to_ascii_lowercase();
    ["bold", "black", "heavy", "semibold", "demi"]
        .iter()
        .any(|w| lower.contains(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, x0: f32, step: f32, size: f32) -> Vec<StyledChar> {
        text.chars()
            .enumerate()
            .map(|(i, ch)| {
                let x = x0 + i as f32 * step;
                StyledChar {
                    ch,
                    rect: if ch == ' ' {
                        TextRect::default()
                    } else {
                        TextRect {
                            x0: x,
                            y0: 10.0,
                            x1: x + step * 0.8,
                            y1: 10.0 + size,
                        }
                    },
                    size,
                    bold: Some(false),
                    dir: TextDir::Right,
                }
            })
            .collect()
    }

    #[test]
    fn a_page_number_at_the_end_is_found_with_its_gap() {
        let t = trailing(&line("Chapter 3 ....... 45", 0.0, 5.0, 10.0)).unwrap();
        assert_eq!((t.number.as_str(), t.leaders), ("45", true));
        // Right-aligned: one space in the text, a wide gap on the page.
        let mut chars = line("Chapter 3 ", 0.0, 5.0, 10.0);
        chars.extend(line("45", 300.0, 5.0, 10.0));
        let t = trailing(&chars).unwrap();
        assert_eq!(t.number, "45");
        assert!(!t.leaders);
        assert!(t.gap > 200.0, "{}", t.gap);
        assert_eq!(
            trailing(&line("Preface   xii", 0.0, 5.0, 10.0))
                .unwrap()
                .number,
            "xii"
        );
        // A number glued to a word, or the line is only the number.
        assert_eq!(trailing(&line("COVID19", 0.0, 5.0, 10.0)), None);
        assert_eq!(trailing(&line("Chapter Civil", 0.0, 5.0, 10.0)), None);
        assert_eq!(trailing(&line("45", 0.0, 5.0, 10.0)), None);
    }

    #[test]
    fn lines_end_at_line_breaks_and_take_the_common_style() {
        let mut chars = line("Big Title", 0.0, 10.0, 24.2);
        chars.push(StyledChar {
            ch: '\r',
            rect: TextRect::default(),
            size: 0.0,
            bold: None,
            dir: TextDir::Right,
        });
        chars.push(StyledChar {
            ch: '\n',
            rect: TextRect::default(),
            size: 0.0,
            bold: None,
            dir: TextDir::Right,
        });
        let mut body = line("body text here", 0.0, 5.0, 11.0);
        for c in body.iter_mut().take(4) {
            c.bold = Some(true);
        }
        chars.extend(body);
        let lines = build_lines(&chars);
        assert_eq!(lines.len(), 2);
        assert_eq!((lines[0].text.as_str(), lines[0].size), ("Big Title", 24.0));
        assert_eq!(lines[1].size, 11.0);
        // 4 of 12 visible characters are bold: not a bold line.
        assert!(!lines[1].bold);
    }

    #[test]
    fn roman_numerals() {
        assert_eq!(roman_value("xiv"), Some(14));
        assert_eq!(roman_value("MMXXVI"), Some(2026));
        assert_eq!(roman_value("iv"), Some(4));
        assert_eq!(roman_value("iiii"), None);
        assert_eq!(roman_value("Civil"), None);
        assert_eq!(roman_value("civil"), None);
        assert_eq!(roman_value(""), None);
    }

    #[test]
    fn only_a_number_on_the_same_baseline_joins_the_line() {
        let brk = StyledChar {
            ch: '\n',
            rect: TextRect::default(),
            size: 0.0,
            bold: None,
            dir: TextDir::Right,
        };
        let mut chars = line("Chapter Two", 0.0, 5.0, 10.0);
        chars.push(brk.clone());
        chars.extend(line("7", 300.0, 5.0, 10.0));
        let lines = build_lines(&chars);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].trailing.as_ref().unwrap().number, "7");
        // The other column of a two-column page stays a line of its own.
        let mut chars = line("Left column", 0.0, 5.0, 10.0);
        chars.push(brk);
        chars.extend(line("Right column", 300.0, 5.0, 10.0));
        assert_eq!(build_lines(&chars).len(), 2);
    }

    #[test]
    fn bold_font_names() {
        assert!(bold_name("ABCDEF+Arial-BoldMT"));
        assert!(bold_name("SourceSansPro-Semibold"));
        assert!(!bold_name("Helvetica"));
        assert!(
            !bold_name("BOLDX+Times-Roman"),
            "the subset prefix does not count"
        );
    }
}
