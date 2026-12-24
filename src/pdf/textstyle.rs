//! The look of the letters of a page (#194): bold, italic, the font family and the colour, as
//! runs over the characters of [`PageText`](super::text::PageText) (a side table, so the
//! characters themselves stay small), plus the pure rules that turn a PDF font name into a family
//! and the two flags.

use std::sync::Arc;

/// How a character looks. The default is the plain black letter (also what an unknown style is).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CharStyle {
    pub bold: bool,
    pub italic: bool,
    /// The family of the font, `None` when the font has no name.
    pub family: Option<Arc<str>>,
    /// The fill colour (red, green, blue).
    pub color: [u8; 3],
}

/// The characters from `start` on (up to the next run) look like `style`.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StyleRun {
    pub start: usize,
    pub style: CharStyle,
}

/// Walks the runs of a page forward; the indices asked for must not go back.
pub struct StyleCursor<'a> {
    runs: &'a [StyleRun],
    next: usize,
}

impl<'a> StyleCursor<'a> {
    pub fn new(runs: &'a [StyleRun]) -> Self {
        Self { runs, next: 0 }
    }

    /// The style of character `index`; `None` while no run has started (or without runs).
    pub fn at(&mut self, index: usize) -> Option<&'a CharStyle> {
        while self.next < self.runs.len() && self.runs[self.next].start <= index {
            self.next += 1;
        }
        self.next.checked_sub(1).map(|i| &self.runs[i].style)
    }
}

/// Appends the style of the next character to the runs, a new run only when it differs.
pub fn push_style(runs: &mut Vec<StyleRun>, index: usize, style: CharStyle) {
    if runs.last().is_none_or(|r| r.style != style) {
        runs.push(StyleRun {
            start: index,
            style,
        });
    }
}

/// The name of a font without the prefix of a subset (`ABCDEF+Arial`).
pub(crate) fn without_subset(name: &str) -> &str {
    match name.split_once('+') {
        Some((prefix, rest))
            if prefix.len() == 6 && prefix.bytes().all(|b| b.is_ascii_uppercase()) =>
        {
            rest
        }
        _ => name,
    }
}

/// Whether the name of a font says it is bold (a weight is often missing in the file).
pub fn name_is_bold(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    ["bold", "black", "heavy"].iter().any(|w| lower.contains(w))
}

/// Whether the name of a font says it is italic: `Italic`, `Oblique`, or a style part `It`
/// (`MinionPro-It`).
pub fn name_is_italic(name: &str) -> bool {
    let lower = without_subset(name).to_ascii_lowercase();
    if lower.contains("italic") || lower.contains("oblique") {
        return true;
    }
    lower
        .rsplit_once(['-', ',', ' '])
        .is_some_and(|(_, style)| matches!(style, "it" | "bolditalic" | "boldit"))
}

/// The family of a font for the name PDF gives it: no subset prefix, no style or `MT` / `PS`
/// ending, the standard fonts as the Windows ones (Helvetica -> Arial, Times -> Times New Roman,
/// Courier -> Courier New), a joined `CamelCase` name written with spaces. `None` for no name.
pub fn font_family(name: &str) -> Option<String> {
    let name = without_subset(name.trim());
    // The style follows the first `-` or `,`; names with spaces may end with style words.
    let mut base = name.split(['-', ',']).next().unwrap_or(name).trim();
    if base.contains(' ') {
        let words: Vec<&str> = base.split(' ').collect();
        let keep = words
            .iter()
            .rposition(|w| {
                !matches!(
                    w.to_ascii_lowercase().as_str(),
                    "bold" | "italic" | "oblique" | "regular" | "roman" | "it" | "mt" | "ps"
                )
            })
            .map_or(1, |i| i + 1);
        let end: usize = words[..keep].iter().map(|w| w.len() + 1).sum::<usize>() - 1;
        base = &base[..end];
    }
    for suffix in ["PSMT", "MT", "PS"] {
        if let Some(rest) = base.strip_suffix(suffix)
            && rest.len() >= 4
        {
            base = rest;
            break;
        }
    }
    if base.is_empty() {
        return None;
    }
    let key: String = base
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase();
    let known = match key.as_str() {
        "helvetica" | "arial" => Some("Arial"),
        "times" | "timesnewroman" | "timesroman" => Some("Times New Roman"),
        "courier" | "couriernew" => Some("Courier New"),
        "segoeui" => Some("Segoe UI"),
        "trebuchetms" => Some("Trebuchet MS"),
        "comicsansms" => Some("Comic Sans MS"),
        _ => None,
    };
    Some(match known {
        Some(k) => k.to_owned(),
        None => split_camel(base),
    })
}

/// `LiberationSans` -> `Liberation Sans`: a space between a lower-case and an upper-case letter,
/// only in a name of ASCII letters (a name with digits or symbols is kept as it is).
fn split_camel(name: &str) -> String {
    if !name.bytes().all(|b| b.is_ascii_alphabetic()) {
        return name.to_owned();
    }
    let mut out = String::with_capacity(name.len() + 2);
    let mut last_lower = false;
    for c in name.chars() {
        if c.is_ascii_uppercase() && last_lower {
            out.push(' ');
        }
        last_lower = c.is_ascii_lowercase();
        out.push(c);
    }
    out
}

/// The colour a writer puts to the file: `None` for the body text (black and near black), and for
/// a colour that would vanish on the white page (white and near white).
pub fn visible_color(rgb: [u8; 3]) -> Option<[u8; 3]> {
    let (max, min) = (rgb.iter().max(), rgb.iter().min());
    let (Some(max), Some(min)) = (max, min) else {
        return None;
    };
    (*max > 60 && *min < 225).then_some(rgb)
}

#[cfg(test)]
#[path = "textstyle_tests.rs"]
mod tests;
