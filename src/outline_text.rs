//! Bookmarks as text (#95): one bookmark per line, its level as the indentation, the page after a
//! tab – `Title<TAB>page`. The export writes it, the import reads it back (and what people type or
//! copy from a table of contents: `Chapter 3 ........ 45`). Pure, unit tested.

use crate::pdf::OutlineItem;

/// One bookmark read from text: the page is 1-based as written, `None` when the line has none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextBookmark {
    pub title: String,
    pub page: Option<usize>,
    pub children: Vec<TextBookmark>,
}

/// Why a line was not taken.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// The page field is not a number.
    NotANumber(String),
    /// The document has no such page (`pages` = how many it has).
    NoSuchPage { page: usize, pages: usize },
}

/// What an import found: the bookmarks and the lines it left out (1-based line numbers).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Parsed {
    pub bookmarks: Vec<TextBookmark>,
    pub problems: Vec<(usize, Problem)>,
}

impl Parsed {
    pub fn count(&self) -> usize {
        fn go(list: &[TextBookmark]) -> usize {
            list.iter().map(|b| 1 + go(&b.children)).sum()
        }
        go(&self.bookmarks)
    }
}

/// The outline as text: a tab per level, the title, a tab and the page (1-based; nothing after the
/// tab for a bookmark without a page of this document).
pub fn export(items: &[OutlineItem]) -> String {
    fn go(items: &[OutlineItem], depth: usize, out: &mut String) {
        for item in items {
            for _ in 0..depth {
                out.push('\t');
            }
            // A title is one line without tabs in the file it goes into.
            let title: String = item
                .title
                .chars()
                .map(|c| if c == '\t' || c.is_control() { ' ' } else { c })
                .collect();
            out.push_str(title.trim());
            out.push('\t');
            if let Some(page) = item.page {
                out.push_str(&(page + 1).to_string());
            }
            out.push('\n');
            go(&item.children, depth + 1, out);
        }
    }
    let mut out = String::new();
    go(items, 0, &mut out);
    out
}

/// The text of a file: UTF-8 (a byte order mark is dropped), or UTF-16 with its byte order mark
/// (what Notepad's "Unicode" and the `>` of Windows PowerShell 5.1 write). Bad sequences become
/// U+FFFD instead of failing.
pub fn text_of_file(bytes: &[u8]) -> String {
    let utf16 = |rest: &[u8], big: bool| {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| {
                if big {
                    u16::from_be_bytes(*c)
                } else {
                    u16::from_le_bytes(*c)
                }
            })
            .collect();
        String::from_utf16_lossy(&units)
    };
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        utf16(rest, false)
    } else if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        utf16(rest, true)
    } else {
        let rest = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
        String::from_utf8_lossy(rest).into_owned()
    }
}

/// How far a line is indented (a tab counts as four spaces).
fn indent_of(line: &str) -> usize {
    line.chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum()
}

/// Characters that lead from a title to its page in a table of contents.
fn is_leader(c: char) -> bool {
    // Not dashes: "COVID-19" is a title, not "COVID" on page 19.
    c.is_whitespace() || matches!(c, '.' | '·' | '…' | '_')
}

/// Splits a line (without its indentation) into title and page text: the part after the last tab,
/// else a number at the end that dots or at least two spaces lead to.
fn split(line: &str) -> (&str, Option<&str>) {
    if let Some((title, page)) = line.rsplit_once('\t') {
        return (title.trim_end(), Some(page.trim()));
    }
    let digits = line
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_ascii_digit())
        .last()
        .map(|(i, _)| i);
    if let Some(at) = digits
        && at > 0
        && line[..at].ends_with(is_leader)
    {
        let title = line[..at].trim_end_matches(is_leader);
        let leader = &line[title.len()..at];
        // Dots, or a wide gap: one space before a number is part of a title ("Windows 11").
        let leads = leader.chars().any(|c| !c.is_whitespace())
            || leader.chars().filter(|c| c.is_whitespace()).count() >= 2;
        if !title.is_empty() && leads {
            return (title, Some(&line[at..]));
        }
    }
    (line.trim_end(), None)
}

/// Reads bookmarks from text. A line indented more than the one before is its child; a line
/// indented as an earlier one is that one's sibling. `pages` is how many pages the document has.
pub fn parse(text: &str, pages: usize) -> Parsed {
    let mut parsed = Parsed::default();
    // The way to the last bookmark: its indentation and its place in the tree, level by level.
    let mut stack: Vec<(usize, usize)> = Vec::new();
    for (number, raw) in text.lines().enumerate() {
        let number = number + 1;
        if raw.trim().is_empty() {
            continue;
        }
        let indent = indent_of(raw);
        let (title, page) = split(raw.trim_start_matches([' ', '\t']));
        let page = match page.filter(|p| !p.is_empty()) {
            None => None,
            Some(text) => match text.parse::<usize>() {
                Ok(p) if p >= 1 && p <= pages => Some(p),
                Ok(p) => {
                    parsed
                        .problems
                        .push((number, Problem::NoSuchPage { page: p, pages }));
                    continue;
                }
                Err(_) => {
                    parsed
                        .problems
                        .push((number, Problem::NotANumber(text.to_string())));
                    continue;
                }
            },
        };
        // Not empty: the line is not blank and `split` never takes all of it as the page.
        let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
        // Back to the level this indentation belongs to.
        while stack.last().is_some_and(|&(i, _)| i >= indent) {
            stack.pop();
        }
        let mut list = &mut parsed.bookmarks;
        for &(_, index) in &stack {
            list = &mut list[index].children;
        }
        list.push(TextBookmark {
            title,
            page,
            children: Vec::new(),
        });
        stack.push((indent, list.len() - 1));
    }
    parsed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(title: &str, page: Option<usize>, children: Vec<OutlineItem>) -> OutlineItem {
        OutlineItem {
            title: title.into(),
            page,
            children,
            ..OutlineItem::default()
        }
    }

    fn b(title: &str, page: Option<usize>, children: Vec<TextBookmark>) -> TextBookmark {
        TextBookmark {
            title: title.into(),
            page,
            children,
        }
    }

    #[test]
    fn export_and_import_give_the_same_outline() {
        let items = vec![
            item(
                "Úvod",
                Some(0),
                vec![
                    item("Prečo", Some(1), vec![item("Detail", Some(1), vec![])]),
                    item("Bez strany", None, vec![]),
                ],
            ),
            item("Kapitola 2 – koniec", Some(4), vec![]),
        ];
        let text = export(&items);
        assert_eq!(
            text,
            "Úvod\t1\n\tPrečo\t2\n\t\tDetail\t2\n\tBez strany\t\nKapitola 2 – koniec\t5\n"
        );
        let parsed = parse(&text, 5);
        assert!(parsed.problems.is_empty(), "{:?}", parsed.problems);
        assert_eq!(
            parsed.bookmarks,
            vec![
                b(
                    "Úvod",
                    Some(1),
                    vec![
                        b("Prečo", Some(2), vec![b("Detail", Some(2), vec![])]),
                        b("Bez strany", None, vec![]),
                    ]
                ),
                b("Kapitola 2 – koniec", Some(5), vec![]),
            ]
        );
        assert_eq!(parsed.count(), 5);
        // Exporting what was imported gives the same text again.
        fn back(list: &[TextBookmark]) -> Vec<OutlineItem> {
            list.iter()
                .map(|b| item(&b.title, b.page.map(|p| p - 1), back(&b.children)))
                .collect()
        }
        assert_eq!(export(&back(&parsed.bookmarks)), text);
    }

    #[test]
    fn a_table_of_contents_and_spaces_are_read_too() {
        let text = "Chapter 1 ........ 1\n  Section 1.1 . . . 2\n  Section 1.2    3\n\
                    Chapter 2 …… 4\nAppendix\n";
        let parsed = parse(text, 9);
        assert!(parsed.problems.is_empty(), "{:?}", parsed.problems);
        assert_eq!(
            parsed.bookmarks,
            vec![
                b(
                    "Chapter 1",
                    Some(1),
                    vec![
                        b("Section 1.1", Some(2), vec![]),
                        b("Section 1.2", Some(3), vec![])
                    ]
                ),
                b("Chapter 2", Some(4), vec![]),
                b("Appendix", None, vec![]),
            ]
        );
        // A number that is part of the title is not a page.
        let parsed = parse("Windows 11\nTop 10\tx\nCOVID-19\n", 50);
        assert_eq!(
            parsed.bookmarks,
            vec![b("Windows 11", None, vec![]), b("COVID-19", None, vec![])]
        );
        assert_eq!(parsed.problems, vec![(2, Problem::NotANumber("x".into()))]);
    }

    #[test]
    fn bad_lines_are_reported_and_left_out() {
        // A lone number is a title (the page of `Title<TAB>page` follows a tab).
        let text = "A\t1\n\t\t7\n\tB\t99\nC\t0\nD\t2\n";
        let parsed = parse(text, 3);
        assert_eq!(
            parsed.problems,
            vec![
                (3, Problem::NoSuchPage { page: 99, pages: 3 }),
                (4, Problem::NoSuchPage { page: 0, pages: 3 }),
            ]
        );
        assert_eq!(
            parsed.bookmarks,
            vec![
                b("A", Some(1), vec![b("7", None, vec![])]),
                b("D", Some(2), vec![])
            ]
        );
    }

    #[test]
    fn files_in_utf8_and_utf16_are_read() {
        let text = "Úvod\t1\n";
        let mut bom = vec![0xEF, 0xBB, 0xBF];
        bom.extend(text.as_bytes());
        assert_eq!(text_of_file(&bom), text);
        assert_eq!(text_of_file(text.as_bytes()), text);
        let mut le = vec![0xFF, 0xFE];
        le.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(text_of_file(&le), text);
        let mut be = vec![0xFE, 0xFF];
        be.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
        assert_eq!(text_of_file(&be), text);
        assert_eq!(parse(&text_of_file(&le), 1).bookmarks[0].title, "Úvod");
    }

    #[test]
    fn indentation_finds_its_level() {
        // A deeper jump is one level; going back to an earlier indentation is its level; an
        // indentation between two levels belongs under the shallower one.
        let text = "A\n\t\t\tB\n\t\t\t\tC\nD\n  E\n    F\n   G\n";
        let parsed = parse(text, 1);
        assert_eq!(
            parsed.bookmarks,
            vec![
                b("A", None, vec![b("B", None, vec![b("C", None, vec![])])]),
                b(
                    "D",
                    None,
                    vec![b(
                        "E",
                        None,
                        vec![b("F", None, vec![]), b("G", None, vec![])]
                    )]
                ),
            ]
        );
    }
}
