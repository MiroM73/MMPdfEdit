//! The comment summary as a PDF (#136): *Comment -> Print Summary...* lays the list of
//! `xfdf::summary_html` out on pages in memory and prints that file through the ordinary Print
//! window. Pure: text in, PDF bytes out; the font is embedded (`pdf/appearance.rs`), so Slovak
//! letters print, and the colours are black and grey only.
//!
//! Three steps: [`lines`] turns the entries into lines of one size and indent (the text is wrapped
//! with the widths of the font), [`paginate`] puts the lines on pages (pure on heights, so it is
//! tested without a font), [`write`] makes the content streams and the file.

use lopdf::{Document, Object, dictionary};

use crate::pdf::appearance::{Font, FontUse, number};
use crate::pdf::xfdf::{self, Entry, Labels};

/// A4 in points, every page of a summary.
pub(crate) const PAGE: (f32, f32) = (595.28, 841.89);
/// About 20 mm.
const MARGIN: f32 = 56.7;
const TITLE_SIZE: f32 = 16.0;
const DOCUMENT_SIZE: f32 = 10.0;
const HEADING_SIZE: f32 = 12.0;
const HEADER_SIZE: f32 = 9.5;
const BODY_SIZE: f32 = 10.0;
const FOOTER_SIZE: f32 = 8.0;
/// The indent of a reply (and of its text) against its comment.
const REPLY_INDENT: f32 = 20.0;
/// The text of a comment is set in a little from the margin, under its header.
const BODY_INDENT: f32 = 10.0;
/// The grey of the secondary text (a part of `g`, 0 is black).
const GREY: f32 = 0.38;
/// Rounding in the sums of heights must not push a line that fits exactly to the next page.
const TOLERANCE: f32 = 0.01;

/// The words around the entries.
pub struct Words<'a> {
    pub labels: &'a Labels,
    /// The name of the document, under the title (empty: no line).
    pub document: &'a str,
    /// "page / pages" of the footer.
    pub footer: fn(usize, usize) -> String,
}

/// A line of the summary, before it has a place.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Line {
    pub text: String,
    pub size: f32,
    pub indent: f32,
    pub grey: bool,
    /// Space above it (dropped at the top of a page).
    pub before: f32,
    /// It must be on the same page as the next line: a heading is never alone at the bottom of a
    /// page, and a header of a comment stays with the first line of its text.
    pub keep_next: bool,
}

/// Where a line goes on a page: its index in the list and the distance of its top from the top of
/// the text area.
pub(crate) type Placed = (usize, f32);

/// The made file.
pub struct Summary {
    pub bytes: Vec<u8>,
    pub pages: usize,
}

/// Makes the PDF of the entries (`xfdf::entries` of the comments). The error is the text of what
/// went wrong (the font cannot be embedded, the file cannot be written).
pub(crate) fn from_entries(
    entries: &[Entry],
    words: &Words,
    font: &Font,
) -> Result<Summary, String> {
    let lines = lines(entries, words, font, PAGE.0 - 2.0 * MARGIN);
    let slots: Vec<Slot> = lines
        .iter()
        .map(|l| Slot {
            height: font.line_height(l.size),
            before: l.before,
            keep_next: l.keep_next,
        })
        .collect();
    let pages = paginate(&slots, text_height(font));
    write(&lines, &pages, words, font)
}

/// The room for the lines of a page: the footer takes the lower margin.
fn text_height(font: &Font) -> f32 {
    PAGE.1 - 2.0 * MARGIN - font.line_height(FOOTER_SIZE)
}

/// What a character the font does not have is shown as: a question mark, else a space.
fn substitute(font: &Font, text: &str) -> String {
    let missing = font.missing(text);
    if missing.is_empty() {
        return text.to_owned();
    }
    let mark = if font.missing("?").is_empty() {
        '?'
    } else {
        ' '
    };
    text.chars()
        .map(|c| if missing.contains(&c) { mark } else { c })
        .collect()
}

/// The lines of the summary for text areas `width` points wide.
pub(crate) fn lines(entries: &[Entry], words: &Words, font: &Font, width: f32) -> Vec<Line> {
    let mut out = Vec::new();
    let wrapped = |text: &str, size: f32, width: f32| -> Vec<String> {
        let text = substitute(font, text);
        let mut parts: Vec<String> = font
            .layout(&text, size, width.max(size))
            .iter()
            .map(|l| text[l.start..l.end].to_owned())
            .collect();
        if parts.is_empty() {
            parts.push(String::new());
        }
        parts
    };
    let mut push = |parts: Vec<String>, size: f32, indent: f32, grey: bool, before: f32, keep| {
        for (i, text) in parts.into_iter().enumerate() {
            out.push(Line {
                text,
                size,
                indent,
                grey,
                before: if i == 0 { before } else { 0.0 },
                keep_next: keep,
            });
        }
    };
    push(
        wrapped(&words.labels.title, TITLE_SIZE, width),
        TITLE_SIZE,
        0.0,
        false,
        0.0,
        true,
    );
    if !words.document.trim().is_empty() {
        push(
            wrapped(words.document, DOCUMENT_SIZE, width),
            DOCUMENT_SIZE,
            0.0,
            true,
            2.0,
            false,
        );
    }
    let mut page = None;
    for e in entries {
        if page != Some(e.page) {
            page = Some(e.page);
            let heading = format!("{} {}", words.labels.page, e.page + 1);
            push(
                wrapped(&heading, HEADING_SIZE, width),
                HEADING_SIZE,
                0.0,
                false,
                16.0,
                true,
            );
        }
        let indent = if e.reply { REPLY_INDENT } else { 0.0 };
        let kind = (words.labels.word)(e.kind);
        let header = if e.author.trim().is_empty() {
            format!("[{kind}]")
        } else {
            format!("[{kind}] {}", e.author.trim())
        };
        let text = xfdf::shown(e, words.labels);
        let text = text.trim_end();
        let body = if text.is_empty() {
            Vec::new()
        } else {
            wrapped(text, BODY_SIZE, width - indent - BODY_INDENT)
        };
        push(
            wrapped(&header, HEADER_SIZE, width - indent),
            HEADER_SIZE,
            indent,
            true,
            8.0,
            !body.is_empty(),
        );
        push(body, BODY_SIZE, indent + BODY_INDENT, false, 0.0, false);
    }
    out
}

/// The size of a line as the layout needs it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Slot {
    pub height: f32,
    pub before: f32,
    pub keep_next: bool,
}

/// Puts the slots on pages `available` points high: a run of lines joined by `keep_next` moves to
/// the next page as a whole when it does not fit in what is left (a run that is higher than a
/// page is split), a long text flows over the pages line by line, and a page is never empty
/// (a line higher than a page is placed alone on one). Always at least one page.
pub(crate) fn paginate(slots: &[Slot], available: f32) -> Vec<Vec<Placed>> {
    let mut pages: Vec<Vec<Placed>> = vec![Vec::new()];
    let mut used = 0.0_f32;
    let mut start = 0;
    while start < slots.len() {
        let mut end = start;
        while slots[end].keep_next && end + 1 < slots.len() {
            end += 1;
        }
        let at_top = pages.last().is_some_and(Vec::is_empty);
        // The run as high as it is where it would stand.
        let need: f32 = (start..=end)
            .map(|k| {
                slots[k].height
                    + if k == start && at_top {
                        0.0
                    } else {
                        slots[k].before
                    }
            })
            .sum();
        if !at_top && used + need > available + TOLERANCE {
            pages.push(Vec::new());
            used = 0.0;
        }
        for (k, slot) in slots.iter().enumerate().take(end + 1).skip(start) {
            let top = pages.last().is_some_and(Vec::is_empty);
            let mut gap = if top { 0.0 } else { slot.before };
            if !top && used + gap + slot.height > available + TOLERANCE {
                pages.push(Vec::new());
                used = 0.0;
                gap = 0.0;
            }
            if let Some(page) = pages.last_mut() {
                page.push((k, used + gap));
            }
            used += gap + slot.height;
        }
        start = end + 1;
    }
    pages
}

/// The content streams and the file.
fn write(
    lines: &[Line],
    pages: &[Vec<Placed>],
    words: &Words,
    font: &Font,
) -> Result<Summary, String> {
    let footers: Vec<String> = (1..=pages.len())
        .map(|n| substitute(font, &(words.footer)(n, pages.len())))
        .collect();
    let mut used = FontUse::new(font);
    lines.iter().for_each(|l| used.add(&l.text));
    footers.iter().for_each(|f| used.add(f));
    let mut doc = Document::with_version("1.5");
    let embedded = used
        .embed(&mut doc)
        .map_err(|e| format!("the font cannot be embedded: {e:?}"))?;
    let face = font.face();
    let ascent = |size: f32| f32::from(face.ascender()) / f32::from(face.units_per_em()) * size;
    let tree = doc.new_object_id();
    let mut kids = Vec::new();
    for (n, page) in pages.iter().enumerate() {
        let mut content = String::from("BT\n");
        let mut text = |x: f32, baseline: f32, size: f32, grey: bool, shown: &str| {
            let hex = embedded.encode(&face, shown);
            if hex.is_empty() {
                return;
            }
            let colour = if grey { GREY } else { 0.0 };
            content.push_str(&format!(
                "/F1 {} Tf {} g 1 0 0 1 {} {} Tm <{hex}> Tj\n",
                number(size),
                number(colour),
                number(x),
                number(baseline)
            ));
        };
        for &(index, top) in page {
            let line = &lines[index];
            let baseline = PAGE.1 - MARGIN - top - ascent(line.size);
            text(
                MARGIN + line.indent,
                baseline,
                line.size,
                line.grey,
                &line.text,
            );
        }
        // "page / pages" in the middle of the lower margin.
        let footer = &footers[n];
        let width = font.widest_line(footer, FOOTER_SIZE, PAGE.0);
        text(
            (PAGE.0 - width) / 2.0,
            MARGIN / 2.0,
            FOOTER_SIZE,
            true,
            footer,
        );
        content.push_str("ET\n");
        let stream =
            crate::pdf::appearance::compressed(lopdf::Dictionary::new(), content.into_bytes());
        let content = doc.add_object(stream);
        let page = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => tree,
            "MediaBox" => vec![0.into(), 0.into(), number_object(PAGE.0), number_object(PAGE.1)],
            "Contents" => content,
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => embedded.id } },
        });
        kids.push(Object::Reference(page));
    }
    doc.objects.insert(
        tree,
        Object::Dictionary(dictionary! {
            "Type" => "Pages",
            "Count" => kids.len() as i64,
            "Kids" => kids,
        }),
    );
    let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => tree });
    doc.trailer.set("Root", Object::Reference(root));
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).map_err(|e| e.to_string())?;
    Ok(Summary {
        bytes,
        pages: pages.len(),
    })
}

fn number_object(v: f32) -> Object {
    Object::Real(f64::from(v))
}

/// The font that comes with the program, for a computer where no usable font was found.
pub fn fallback_font() -> Option<Font> {
    let fonts = eframe::egui::FontDefinitions::default();
    let data = fonts
        .font_data
        .get("Ubuntu-Light")?
        .font
        .as_ref()
        .as_ref()
        .to_vec();
    Font::new(std::sync::Arc::new(data), 0).ok()
}

#[cfg(test)]
#[path = "summary_pdf_tests.rs"]
mod tests;
