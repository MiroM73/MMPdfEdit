//! The report of Compare Documents (#124) as plain text or as one HTML file, and the short texts
//! the window shares with it (summary, pages of an entry, shortened words). Pure.

use crate::compare::{Change, Comparison, Kind, Side};
use crate::t;
use crate::textflow_write::xml_escape;

/// Equal words shown around a change in the report.
const CONTEXT_WORDS: usize = 4;
/// The longest text of one side of an entry in the report (a whole page would fill the file).
const MAX_CHARS: usize = 600;

/// The translation key of a kind.
pub fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::Added => "compare.kind.added",
        Kind::Removed => "compare.kind.removed",
        Kind::Changed => "compare.kind.changed",
        Kind::PagesAdded => "compare.kind.pages_added",
        Kind::PagesRemoved => "compare.kind.pages_removed",
    }
}

/// `Changed: 3 · Pages added: 1`; "no differences" when there are none.
pub fn summary(c: &Comparison) -> String {
    let n = c.counts();
    let parts: Vec<String> = [
        (n.changed, Kind::Changed),
        (n.added, Kind::Added),
        (n.removed, Kind::Removed),
        (n.pages_added, Kind::PagesAdded),
        (n.pages_removed, Kind::PagesRemoved),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, kind)| format!("{}: {count}", t!(kind_label(kind))))
    .collect();
    if parts.is_empty() {
        t!("compare.same")
    } else {
        parts.join(" · ")
    }
}

/// The notes under the summary: pages that were not compared because they have no text.
pub fn notes(c: &Comparison) -> Vec<String> {
    let mut out = Vec::new();
    for (side, name) in [
        (Side::Older, "compare.older"),
        (Side::Newer, "compare.newer"),
    ] {
        let pages = c.doc(side).empty_pages;
        if pages > 0 {
            out.push(t!("compare.empty_pages", which = t!(name), count = pages));
        }
    }
    out
}

/// `3`, `3–4` or `3 → 5`: the pages an entry lies on (only the side that has words, both for a
/// change).
pub fn pages_text(change: &Change) -> String {
    let range = |r: &std::ops::Range<usize>| {
        if r.len() <= 1 {
            format!("{}", r.start + 1)
        } else {
            format!("{}–{}", r.start + 1, r.end)
        }
    };
    match change.kind {
        Kind::Added | Kind::PagesAdded => range(&change.b_pages),
        Kind::Removed | Kind::PagesRemoved => range(&change.a_pages),
        Kind::Changed if change.a_pages == change.b_pages => range(&change.a_pages),
        Kind::Changed => format!("{} → {}", range(&change.a_pages), range(&change.b_pages)),
    }
}

/// The text cut to `max` characters with an ellipsis.
pub fn shorten(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('…');
    out
}

/// A few equal words before and after an entry (taken from the document the entry is mostly about).
fn context(c: &Comparison, change: &Change) -> (String, String) {
    if matches!(change.kind, Kind::PagesAdded | Kind::PagesRemoved) {
        return (String::new(), String::new());
    }
    let (doc, range) = match change.kind {
        Kind::Removed => (&c.older, &change.a),
        _ => (&c.newer, &change.b),
    };
    let join = |from: usize, to: usize| {
        let words: Vec<&str> = doc.words[from.min(doc.words.len())..to.min(doc.words.len())]
            .iter()
            .map(|w| w.text.as_str())
            .collect();
        words.join(" ")
    };
    (
        join(range.start.saturating_sub(CONTEXT_WORDS), range.start),
        join(range.end, range.end + CONTEXT_WORDS),
    )
}

/// The facts the head of a report gives.
fn head(c: &Comparison, older: &str, newer: &str) -> Vec<(String, String)> {
    let mut lines = vec![
        (t!("compare.older"), older.to_owned()),
        (t!("compare.newer"), newer.to_owned()),
        (t!("compare.report.summary"), summary(c)),
    ];
    for note in notes(c) {
        lines.push((t!("compare.report.note"), note));
    }
    let edges = if c.left_out_edges {
        t!("compare.report.edges_left_out")
    } else {
        t!("compare.report.edges_kept")
    };
    lines.push((t!("compare.report.options"), edges));
    lines
}

/// The report as plain text (UTF-8, `\n` line ends).
pub fn text_report(c: &Comparison, older: &str, newer: &str) -> String {
    let mut out = format!("{}\n\n", t!("compare.report.title"));
    for (name, value) in head(c, older, newer) {
        out.push_str(&format!("{name}: {value}\n"));
    }
    out.push('\n');
    for (n, change) in c.changes.iter().enumerate() {
        out.push_str(&format!(
            "{}. {} ({} {})\n",
            n + 1,
            t!(kind_label(change.kind)),
            t!("compare.report.pages"),
            pages_text(change)
        ));
        let (before, after) = context(c, change);
        if !before.is_empty() || !after.is_empty() {
            out.push_str(&format!("   … {before} | {after} …\n"));
        }
        let old = shorten(&c.text_of(change, Side::Older), MAX_CHARS);
        let new = shorten(&c.text_of(change, Side::Newer), MAX_CHARS);
        if !old.is_empty() {
            out.push_str(&format!("   - {old}\n"));
        }
        if !new.is_empty() {
            out.push_str(&format!("   + {new}\n"));
        }
        out.push('\n');
    }
    out
}

/// The report as one HTML file with its own style (no script, everything escaped).
pub fn html_report(c: &Comparison, older: &str, newer: &str) -> String {
    let e = xml_escape;
    let mut out = String::from("<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\">\n");
    out.push_str(&format!(
        "<title>{}</title>\n",
        e(&t!("compare.report.title"))
    ));
    out.push_str(
        "<style>body{font-family:Segoe UI,Arial,sans-serif;margin:24px;color:#222}\
         h1{font-size:20px}table{border-collapse:collapse;width:100%}\
         th,td{border:1px solid #ccc;padding:6px 8px;vertical-align:top;text-align:left}\
         th{background:#f0f0f0}.ctx{color:#777;font-size:90%}\
         del{background:#fdd;color:#900}ins{background:#dfd;color:#060;text-decoration:none}\
         dl{display:grid;grid-template-columns:max-content 1fr;gap:2px 12px}dt{font-weight:bold}\
         dd{margin:0}</style>\n</head><body>\n",
    );
    out.push_str(&format!(
        "<h1>{}</h1>\n<dl>\n",
        e(&t!("compare.report.title"))
    ));
    for (name, value) in head(c, older, newer) {
        out.push_str(&format!("<dt>{}</dt><dd>{}</dd>\n", e(&name), e(&value)));
    }
    out.push_str("</dl>\n<table>\n<tr>");
    for key in [
        "compare.report.number",
        "compare.report.pages",
        "compare.report.kind",
        "compare.older",
        "compare.newer",
    ] {
        out.push_str(&format!("<th>{}</th>", e(&t!(key))));
    }
    out.push_str("</tr>\n");
    for (n, change) in c.changes.iter().enumerate() {
        let (before, after) = context(c, change);
        let side = |side: Side, tag: &str| {
            let text = shorten(&c.text_of(change, side), MAX_CHARS);
            let body = if text.is_empty() {
                String::new()
            } else {
                format!("<{tag}>{}</{tag}>", e(&text))
            };
            let around = if text.is_empty() || (before.is_empty() && after.is_empty()) {
                String::new()
            } else {
                format!(
                    "<div class=\"ctx\">… {} | {} …</div>",
                    e(&before),
                    e(&after)
                )
            };
            body + &around
        };
        out.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>\n",
            n + 1,
            e(&pages_text(change)),
            e(&t!(kind_label(change.kind))),
            side(Side::Older, "del"),
            side(Side::Newer, "ins"),
        ));
    }
    out.push_str("</table>\n</body></html>\n");
    out
}
