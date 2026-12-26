//! Where the marked words occur elsewhere in the document (#108): on pages, in bookmarks, the
//! document properties, the names of attached files, comments and fields. Redacting an area
//! does not remove them there, so the user is told.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::{Eyes, Failure, HYPHEN, Progress, Stage, under};
use crate::pdf::edit::{self, Areas, Marks, Place};
use crate::pdf::text::{Matcher, PageText, SearchOptions};

/// A marked text longer than this (characters) is looked for line by line.
const PHRASE: usize = 80;
/// A text with fewer letters and digits is found everywhere and says nothing.
const SHORTEST: usize = 3;
/// How many texts are looked for, and how many places outside of the pages are kept.
const MOST: usize = 300;

/// What was found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Repeats {
    /// How often on which page (0-based), without what is in the areas.
    pub pages: Vec<(usize, usize)>,
    pub places: Vec<(Place, String)>,
    /// There was more marked text than is looked for.
    pub limited: bool,
}

/// The texts under the marks, as they are searched for.
pub(super) fn needles(marks: &Marks, texts: &BTreeMap<usize, PageText>) -> BTreeSet<String> {
    let mut all = BTreeSet::new();
    for (page, here) in &marks.pages {
        let Some(text) = texts.get(page) else {
            continue;
        };
        for areas in &here.marks {
            for run in runs(text, &under(&here.geometry, text, areas)) {
                if run.chars().count() <= PHRASE {
                    add(&mut all, &run);
                } else {
                    run.lines().for_each(|line| add(&mut all, line));
                }
            }
        }
    }
    all
}

fn add(all: &mut BTreeSet<String>, text: &str) {
    let text = collapse(text);
    if text.chars().filter(|c| c.is_alphanumeric()).count() >= SHORTEST {
        all.insert(text.to_lowercase());
    }
}

fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The characters `met` as texts; only spaces and line breaks may be between those of one.
fn runs(text: &PageText, met: &[usize]) -> Vec<String> {
    let mut runs: Vec<String> = Vec::new();
    let mut last = None;
    for &i in met {
        let between = last.map(|last: usize| &text.chars[last + 1..i]);
        let joined = between.is_some_and(|b| b.iter().all(|c| c.ch.is_whitespace()));
        if !joined {
            runs.push(String::new());
        }
        if let Some(run) = runs.last_mut() {
            run.extend(
                between
                    .filter(|_| joined)
                    .into_iter()
                    .flatten()
                    .map(|c| c.ch),
            );
            // A word divided at the end of a line is looked for whole.
            run.extend(Some(text.chars[i].ch).filter(|&c| c != HYPHEN));
        }
        last = Some(i);
    }
    runs
}

/// Looks for the texts in the whole document.
pub(super) fn find(
    file: &Arc<Vec<u8>>,
    password: Option<&str>,
    marks: &Marks,
    areas: &Areas,
    needles: BTreeSet<String>,
    eyes: &mut impl Eyes,
    progress: &Progress,
) -> Result<Repeats, Failure> {
    let mut found = Repeats {
        limited: needles.len() > MOST,
        ..Repeats::default()
    };
    let pattern: Vec<String> = needles
        .iter()
        .take(MOST)
        .map(|n| regex::escape(n))
        .collect();
    if pattern.is_empty() {
        return Ok(found);
    }
    let options = SearchOptions {
        regex: true,
        ..SearchOptions::default()
    };
    let pattern = pattern.join("|");
    let (Ok(matcher), Ok(regex)) = (
        Matcher::new(&pattern, options),
        regex::RegexBuilder::new(&pattern)
            .case_insensitive(true)
            .build(),
    ) else {
        found.limited = true;
        return Ok(found);
    };
    for page in 0..marks.count {
        progress.set(Stage::Searching, page, marks.count)?;
        let text = eyes.text(file, page)?;
        let gone: BTreeSet<usize> = match (marks.pages.get(&page), areas.get(&page)) {
            (Some(here), Some(areas)) => under(&here.geometry, &text, areas).into_iter().collect(),
            _ => BTreeSet::new(),
        };
        let (hits, cut) = matcher.find(&text);
        found.limited |= cut;
        let stays =
            |h: &&crate::pdf::text::Hit| gone.range(h.start..h.start + h.len).next().is_none();
        let count = hits.iter().filter(stays).count();
        if count > 0 {
            found.pages.push((page, count));
        }
    }
    let (texts, complete) = edit::texts_of(file, password, areas)?;
    found.limited |= !complete;
    for (place, text) in texts {
        let text = collapse(&text);
        if regex.is_match(&text) {
            found.places.push((place, shortened(&regex, &text)));
        }
    }
    found.places.dedup();
    found.limited |= found.places.len() > MOST;
    found.places.truncate(MOST);
    Ok(found)
}

/// The part of a long text around the first match.
fn shortened(regex: &regex::Regex, text: &str) -> String {
    const AROUND: usize = 40;
    let Some(m) = regex.find(text) else {
        return String::new();
    };
    let (before, rest) = text.split_at(m.start());
    let (hit, after) = rest.split_at(m.end() - m.start());
    let skipped = before.chars().count().saturating_sub(AROUND);
    let mut out = String::new();
    if skipped > 0 {
        out.push('…');
    }
    out.extend(before.chars().skip(skipped));
    out.push_str(hit);
    out.extend(after.chars().take(AROUND));
    if after.chars().count() > AROUND {
        out.push('…');
    }
    out
}
