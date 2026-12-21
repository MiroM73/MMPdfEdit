//! Runs of the text flow (#194): pieces of text that look alike (bold, italic, family, colour)
//! and lead to the same link. A line and a block of the flow carry their plain text and, beside
//! it, the runs whose texts give exactly the same string; the analysis works on the plain text
//! and keeps the runs in step with it.

use std::sync::Arc;

/// How a run looks. The default is the body text: regular, in the family of the document,
/// black.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    /// The family when it is not the usual one of the document.
    pub family: Option<Arc<str>>,
    /// The colour when it shows on a white page (not black, not white).
    pub color: Option<[u8; 3]>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Run {
    pub text: String,
    pub style: Style,
    /// The address of a web or mail link (already checked, see `links::uri_to_open`).
    pub link: Option<Arc<str>>,
}

impl Run {
    /// A run of the body text.
    pub fn plain(text: &str) -> Run {
        Run {
            text: text.to_owned(),
            ..Run::default()
        }
    }

    fn is_space(&self) -> bool {
        !self.text.is_empty() && self.text.chars().all(|c| c == ' ')
    }

    fn same_look(&self, other: &Run) -> bool {
        self.style == other.style && self.link == other.link
    }
}

/// The plain text of runs.
pub fn plain_text(runs: &[Run]) -> String {
    runs.iter().map(|r| r.text.as_str()).collect()
}

/// Appends a piece to the runs, joining it to the last run when they look alike.
pub fn push_run(runs: &mut Vec<Run>, run: Run) {
    if run.text.is_empty() {
        return;
    }
    match runs.last_mut() {
        Some(last) if last.same_look(&run) => last.text.push_str(&run.text),
        _ => runs.push(run),
    }
}

/// The whitespace of a line as `split_whitespace().join(" ")` makes it: the spaces at the ends go,
/// the others become one. A space is a run of its own without style (`normalize` gives it the
/// look of its neighbours).
pub fn collapse_spaces(runs: Vec<Run>) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::new();
    let mut pending = false;
    for run in runs {
        for (is_space, piece) in segments(&run.text) {
            if is_space {
                pending = !out.is_empty();
                continue;
            }
            if pending {
                out.push(Run::plain(" "));
                pending = false;
            }
            push_run(
                &mut out,
                Run {
                    text: piece.to_owned(),
                    ..run.clone()
                },
            );
        }
    }
    out
}

/// The text cut into stretches of spaces and of other characters.
fn segments(text: &str) -> Vec<(bool, &str)> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut kind = None;
    for (i, c) in text.char_indices() {
        let is_space = c.is_whitespace();
        if kind != Some(is_space) {
            if let Some(k) = kind {
                out.push((k, &text[start..i]));
            }
            start = i;
            kind = Some(is_space);
        }
    }
    if let Some(k) = kind {
        out.push((k, &text[start..]));
    }
    out
}

/// A separator (a space, a hyphen) after the text: it looks like the end of the text before it
/// (without a link), so a bold word divided at the end of a line stays bold.
pub fn push_sep(text: &mut String, runs: &mut Vec<Run>, sep: &str) {
    text.push_str(sep);
    let style = runs
        .iter()
        .rev()
        .find(|r| !r.is_space())
        .map(|r| r.style.clone())
        .unwrap_or_default();
    push_run(
        runs,
        Run {
            text: sep.to_owned(),
            style,
            link: None,
        },
    );
}

/// Appends a piece with its runs to the text and the runs of a paragraph.
pub fn push_part(text: &mut String, runs: &mut Vec<Run>, part: &str, part_runs: &[Run]) {
    text.push_str(part);
    for run in part_runs {
        push_run(runs, run.clone());
    }
}

/// The runs without their first `bytes` bytes of text and without the whitespace after them (the
/// text of an item after its marker).
pub fn drop_prefix(runs: &[Run], bytes: usize) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::new();
    let mut skip = bytes;
    let mut trimming = true;
    for run in runs {
        let mut text = run.text.as_str();
        if skip > 0 {
            let cut = skip.min(text.len());
            skip -= cut;
            text = &text[cut..];
        }
        if skip == 0 && trimming {
            text = text.trim_start();
            if !text.is_empty() {
                trimming = false;
            }
        }
        push_run(
            &mut out,
            Run {
                text: text.to_owned(),
                ..run.clone()
            },
        );
    }
    out
}

/// Gives the spaces between runs the look of their neighbours when both look alike (a space
/// between two bold words is bold, between a link and the plain text it is not part of the link)
/// and joins neighbours that look alike. `bold` is cleared first when `keep_bold` is false (a
/// heading is bold by its style already); a family equal to `usual` is dropped.
pub fn normalize(runs: &[Run], keep_bold: bool, usual: Option<&str>) -> Vec<Run> {
    let mut cleaned: Vec<Run> = runs
        .iter()
        .map(|r| {
            let mut r = r.clone();
            if !keep_bold {
                r.style.bold = false;
            }
            if r.style.family.as_deref() == usual && usual.is_some() {
                r.style.family = None;
            }
            r
        })
        .collect();
    for i in 0..cleaned.len() {
        if !cleaned[i].is_space() || cleaned[i].style != Style::default() {
            continue;
        }
        if i == 0 || i + 1 == cleaned.len() {
            continue;
        }
        let (prev, next) = (&cleaned[i - 1], &cleaned[i + 1]);
        if prev.style == next.style && !prev.is_space() && !next.is_space() {
            let style = prev.style.clone();
            let link = (prev.link == next.link)
                .then(|| prev.link.clone())
                .flatten();
            cleaned[i].style = style;
            cleaned[i].link = link;
        }
    }
    let mut out: Vec<Run> = Vec::with_capacity(cleaned.len());
    for run in cleaned {
        push_run(&mut out, run);
    }
    out
}

#[cfg(test)]
#[path = "textflow_runs_tests.rs"]
mod tests;
