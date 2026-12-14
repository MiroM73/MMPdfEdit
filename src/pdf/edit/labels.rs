//! Page labels (`/PageLabels`, "i, ii, iii, 1, 2 …") that travel with their pages (#71).
//!
//! The catalog keeps the labels as a number tree keyed by the **0-based index of the page**, so
//! every operation that changes which pages there are or in which order (delete, move, insert,
//! extract) would hand a page the label of its old neighbour. [`relabel`] computes the tree for the
//! new order from the old one. Pure: the lopdf side is [`read`] and [`write`].
//!
//! A page that came from another file has no label here; it continues the label of the page before
//! it (a decimal 1 when it is the first page), so a tree never has a hole.

use std::collections::HashSet;

use lopdf::{Dictionary, Document, Object, ObjectId, StringFormat};

/// How deep a number tree may be before it counts as damaged (a cycle).
const MAX_DEPTH: usize = 16;
/// How many ranges a tree may have before it counts as damaged.
const MAX_RANGES: usize = 100_000;

/// The numbering style of a range (`/S`); a range without one has the prefix only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Decimal,
    UpperRoman,
    LowerRoman,
    UpperLetters,
    LowerLetters,
}

impl Style {
    fn from_name(name: &[u8]) -> Option<Self> {
        match name {
            b"D" => Some(Self::Decimal),
            b"R" => Some(Self::UpperRoman),
            b"r" => Some(Self::LowerRoman),
            b"A" => Some(Self::UpperLetters),
            b"a" => Some(Self::LowerLetters),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Decimal => "D",
            Self::UpperRoman => "R",
            Self::LowerRoman => "r",
            Self::UpperLetters => "A",
            Self::LowerLetters => "a",
        }
    }
}

/// A range of pages that are numbered one after the other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Range {
    /// The index of the first page of the range.
    pub start: usize,
    pub style: Option<Style>,
    /// The prefix (`/P`) as the bytes of the PDF string, kept as they are.
    pub prefix: Vec<u8>,
    /// The number of the first page (`/St`, at least 1).
    pub first: i64,
}

/// What one page is called: the style and prefix of its range and its number in it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Label {
    style: Option<Style>,
    prefix: Vec<u8>,
    number: i64,
}

impl Label {
    /// The label of the page that follows a page with this one.
    fn next(&self) -> Self {
        Self {
            number: self.number.saturating_add(1),
            ..self.clone()
        }
    }

    /// Whether the page after `prev` with this label can stay in the range of `prev`.
    fn continues(&self, prev: &Self) -> bool {
        self.style == prev.style
            && self.prefix == prev.prefix
            && (self.style.is_none() || self.number == prev.number.saturating_add(1))
    }
}

/// The label of the page with index `page`, `ranges` sorted by start.
fn label_of(ranges: &[Range], page: usize) -> Label {
    match ranges.iter().rev().find(|range| range.start <= page) {
        Some(range) => Label {
            style: range.style,
            prefix: range.prefix.clone(),
            number: range.first.saturating_add((page - range.start) as i64),
        },
        // A tree without an entry for the first page: those pages are numbered like a file without
        // labels.
        None => Label {
            style: Some(Style::Decimal),
            prefix: Vec::new(),
            number: page as i64 + 1,
        },
    }
}

/// The ranges for pages in the order `order`, each the index of the page in the file the `old`
/// ranges belong to (`None`: a page that came from elsewhere). Every page keeps its label.
pub fn relabel(old: &[Range], order: &[Option<usize>]) -> Vec<Range> {
    let mut old = old.to_vec();
    old.sort_by_key(|range| range.start);
    let mut out: Vec<Range> = Vec::new();
    let mut prev: Option<Label> = None;
    for (at, page) in order.iter().enumerate() {
        let label = match (page, &prev) {
            (Some(page), _) => label_of(&old, *page),
            (None, Some(prev)) => prev.next(),
            (None, None) => Label {
                style: Some(Style::Decimal),
                prefix: Vec::new(),
                number: 1,
            },
        };
        if !prev.as_ref().is_some_and(|prev| label.continues(prev)) {
            out.push(Range {
                start: at,
                style: label.style,
                prefix: label.prefix.clone(),
                first: if label.style.is_some() {
                    label.number
                } else {
                    1
                },
            });
        }
        prev = Some(label);
    }
    out
}

/// The labels the user gave the pages (#107). They are kept against the pages as they were then
/// (by slot), so that they travel with their pages like those of the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LabelSet {
    /// The slots in the order they had when the labels were set.
    pub order: Vec<usize>,
    /// The ranges for that order; empty: the document has no labels.
    pub ranges: Vec<Range>,
}

/// Whether `ranges` can be written for a document of `pages` pages: the first starts at the first
/// page, they are in order without two at one page, and every number is at least 1.
pub fn is_sane(ranges: &[Range], pages: usize) -> bool {
    ranges.first().is_none_or(|range| range.start == 0)
        && ranges.windows(2).all(|pair| pair[0].start < pair[1].start)
        && ranges
            .iter()
            .all(|range| range.start < pages && range.first >= 1)
}

/// Whether the ranges say what a file without labels says.
pub fn is_plain(ranges: &[Range]) -> bool {
    matches!(
        ranges,
        [] | [Range {
            start: 0,
            style: Some(Style::Decimal),
            first: 1,
            ..
        }]
    ) && ranges.iter().all(|range| range.prefix.is_empty())
}

/// What page `page` (0-based) is called with `ranges` (sorted by start), as PDFium writes it.
pub fn format(ranges: &[Range], page: usize) -> String {
    let label = label_of(ranges, page);
    let number = label
        .style
        .map(|style| numeral(style, label.number))
        .unwrap_or_default();
    super::info::decode_text(&label.prefix) + &number
}

/// `number` (at least 1) in a style. Letters go A … Z, AA … ZZ, AAA … (PDF 1.7, 12.4.2).
fn numeral(style: Style, number: i64) -> String {
    let n = u64::try_from(number).unwrap_or(1);
    match style {
        Style::Decimal => n.to_string(),
        Style::LowerRoman => roman(n),
        Style::UpperRoman => roman(n).to_uppercase(),
        Style::LowerLetters => letters(n),
        Style::UpperLetters => letters(n).to_uppercase(),
    }
}

fn roman(number: u64) -> String {
    const PARTS: [(u64, &str); 13] = [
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
    // PDFium's limit; it keeps a silly start number from making a huge string.
    let mut left = number % 1_000_000;
    let mut out = String::new();
    for (value, part) in PARTS {
        while left >= value {
            out.push_str(part);
            left -= value;
        }
    }
    out
}

fn letters(number: u64) -> String {
    let at = number.saturating_sub(1);
    let letter = char::from(b'a' + (at % 26) as u8);
    // PDFium's limit, as for the roman numbers.
    std::iter::repeat_n(letter, ((at / 26 + 1) % 1000) as usize).collect()
}

/// The ranges of the catalog's `/PageLabels`: `Ok(None)` when it has none, `Err` when the tree
/// cannot be read.
pub fn read(doc: &Document) -> Result<Option<Vec<Range>>, ()> {
    let catalog = doc.catalog().map_err(|_| ())?;
    let Ok(root) = catalog.get(b"PageLabels") else {
        return Ok(None);
    };
    let mut entries: Vec<(i64, Dictionary)> = Vec::new();
    collect(doc, root, 0, &mut HashSet::new(), &mut entries)?;
    entries.sort_by_key(|(index, _)| *index);
    entries.dedup_by_key(|(index, _)| *index);
    let mut ranges = Vec::with_capacity(entries.len());
    for (index, dict) in entries {
        let style = match dict.get(b"S") {
            Ok(name) => {
                let name = deref(doc, name)?.as_name().map_err(|_| ())?;
                Some(Style::from_name(name).ok_or(())?)
            }
            Err(_) => None,
        };
        let prefix = match dict.get(b"P") {
            Ok(text) => deref(doc, text)?.as_str().map_err(|_| ())?.to_vec(),
            Err(_) => Vec::new(),
        };
        let first = match dict.get(b"St") {
            Ok(number) => deref(doc, number)?.as_i64().map_err(|_| ())?.max(1),
            Err(_) => 1,
        };
        ranges.push(Range {
            start: usize::try_from(index).map_err(|_| ())?,
            style,
            prefix,
            first,
        });
    }
    Ok(Some(ranges))
}

fn deref<'a>(doc: &'a Document, object: &'a Object) -> Result<&'a Object, ()> {
    doc.dereference(object)
        .map(|(_, object)| object)
        .map_err(|_| ())
}

/// The (index, dictionary) pairs of a number tree node, with its `/Kids` below it.
fn collect(
    doc: &Document,
    node: &Object,
    depth: usize,
    seen: &mut HashSet<ObjectId>,
    out: &mut Vec<(i64, Dictionary)>,
) -> Result<(), ()> {
    if depth > MAX_DEPTH {
        return Err(());
    }
    // A number tree is a tree: a node that is reached twice (a cycle, or a file that makes the walk
    // exponential) is damaged.
    if let Object::Reference(id) = node
        && !seen.insert(*id)
    {
        return Err(());
    }
    let node = deref(doc, node)?.as_dict().map_err(|_| ())?;
    if let Ok(nums) = node.get(b"Nums") {
        let nums = deref(doc, nums)?.as_array().map_err(|_| ())?;
        if nums.len() % 2 != 0 {
            return Err(());
        }
        for pair in nums.chunks(2) {
            let index = deref(doc, &pair[0])?.as_i64().map_err(|_| ())?;
            let dict = deref(doc, &pair[1])?.as_dict().map_err(|_| ())?.clone();
            out.push((index, dict));
            if out.len() > MAX_RANGES {
                return Err(());
            }
        }
    }
    if let Ok(kids) = node.get(b"Kids") {
        for kid in deref(doc, kids)?.as_array().map_err(|_| ())? {
            collect(doc, kid, depth + 1, seen, out)?;
        }
    }
    Ok(())
}

/// The `/PageLabels` value for `ranges`: one number tree node that holds them all.
pub fn write(ranges: &[Range]) -> Dictionary {
    let mut nums: Vec<Object> = Vec::with_capacity(ranges.len() * 2);
    for range in ranges {
        let mut dict = Dictionary::new();
        if let Some(style) = range.style {
            dict.set("S", Object::Name(style.name().into()));
        }
        if !range.prefix.is_empty() {
            dict.set(
                "P",
                Object::String(range.prefix.clone(), StringFormat::Literal),
            );
        }
        if range.first != 1 {
            dict.set("St", range.first);
        }
        nums.push(Object::Integer(range.start as i64));
        nums.push(Object::Dictionary(dict));
    }
    let mut tree = Dictionary::new();
    tree.set("Nums", nums);
    tree
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::dictionary;

    fn run(start: usize, style: Option<Style>, prefix: &str, first: i64) -> Range {
        Range {
            start,
            style,
            prefix: prefix.into(),
            first,
        }
    }

    /// i, ii, iii, 1, 2, 3 (a front matter of three pages, then the body).
    fn book() -> Vec<Range> {
        vec![
            run(0, Some(Style::LowerRoman), "", 1),
            run(3, Some(Style::Decimal), "", 1),
        ]
    }

    fn all(n: usize) -> Vec<Option<usize>> {
        (0..n).map(Some).collect()
    }

    #[test]
    fn numbers_are_written_in_every_style() {
        let at = |style, first| format(&[run(0, Some(style), "", first)], 0);
        assert_eq!(at(Style::Decimal, 12), "12");
        assert_eq!(at(Style::LowerRoman, 1949), "mcmxlix");
        assert_eq!(at(Style::UpperRoman, 4), "IV");
        assert_eq!(at(Style::LowerLetters, 26), "z");
        assert_eq!(at(Style::LowerLetters, 27), "aa");
        assert_eq!(at(Style::UpperLetters, 53), "AAA");
        assert_eq!(format(&[run(0, None, "Cover", 1)], 3), "Cover");
        assert_eq!(format(&book(), 4), "2");
    }

    #[test]
    fn ranges_that_cannot_be_written_are_refused() {
        assert!(is_sane(&book(), 6));
        assert!(is_sane(&[], 1));
        assert!(!is_sane(&book(), 3), "a range beyond the last page");
        assert!(!is_sane(&book()[1..], 6), "the first page has no range");
        assert!(!is_sane(&[book()[0].clone(), book()[0].clone()], 6));
        assert!(!is_sane(&[run(0, None, "", 0)], 6));
        assert!(is_plain(&[run(0, Some(Style::Decimal), "", 1)]));
        assert!(!is_plain(&[run(0, Some(Style::Decimal), "A-", 1)]));
        assert!(!is_plain(&book()));
    }

    #[test]
    fn the_same_order_gives_the_same_ranges() {
        assert_eq!(relabel(&book(), &all(6)), book());
    }

    #[test]
    fn deleting_in_the_middle_of_a_range_leaves_a_gap_in_the_numbers() {
        // i, ii, iii, 1, 2, 3 without ii: i, iii, 1, 2, 3.
        let order = [Some(0), Some(2), Some(3), Some(4), Some(5)];
        assert_eq!(
            relabel(&book(), &order),
            vec![
                run(0, Some(Style::LowerRoman), "", 1),
                run(1, Some(Style::LowerRoman), "", 3),
                run(2, Some(Style::Decimal), "", 1),
            ]
        );
    }

    #[test]
    fn a_page_moved_across_a_range_boundary_keeps_its_label() {
        // The page "1" (index 3) moves to the front: 1, i, ii, iii, 2, 3.
        let order = [Some(3), Some(0), Some(1), Some(2), Some(4), Some(5)];
        assert_eq!(
            relabel(&book(), &order),
            vec![
                run(0, Some(Style::Decimal), "", 1),
                run(1, Some(Style::LowerRoman), "", 1),
                run(4, Some(Style::Decimal), "", 2),
            ]
        );
    }

    #[test]
    fn a_range_that_is_cut_in_two_by_a_deleted_page_starts_again_at_its_number() {
        let old = vec![run(0, Some(Style::Decimal), "A-", 5)];
        // A-5 A-6 A-7 A-8 without A-6 and A-7.
        let order = [Some(0), Some(3)];
        assert_eq!(
            relabel(&old, &order),
            vec![
                run(0, Some(Style::Decimal), "A-", 5),
                run(1, Some(Style::Decimal), "A-", 8),
            ]
        );
    }

    #[test]
    fn a_prefix_only_range_is_one_range_whatever_its_length() {
        let old = vec![
            run(0, None, "Cover", 1),
            run(2, Some(Style::Decimal), "", 1),
        ];
        // Cover, Cover, 1, 2 without the second cover page.
        assert_eq!(
            relabel(&old, &[Some(0), Some(2), Some(3)]),
            vec![
                run(0, None, "Cover", 1),
                run(1, Some(Style::Decimal), "", 1)
            ]
        );
        assert_eq!(relabel(&old, &[Some(0), Some(1), Some(2), Some(3)]), old);
    }

    #[test]
    fn a_page_from_elsewhere_continues_the_label_before_it() {
        // 1 2 3 with a new page after "2": 1 2 3(new) 3.
        let old = vec![run(0, Some(Style::Decimal), "", 1)];
        assert_eq!(
            relabel(&old, &[Some(0), Some(1), None, Some(2)]),
            vec![
                run(0, Some(Style::Decimal), "", 1),
                run(3, Some(Style::Decimal), "", 3),
            ]
        );
        // A new page in front of everything starts a decimal numbering.
        assert_eq!(
            relabel(&old, &[None, Some(0)]),
            vec![
                run(0, Some(Style::Decimal), "", 1),
                run(1, Some(Style::Decimal), "", 1),
            ]
        );
    }

    #[test]
    fn pages_before_the_first_entry_are_numbered_like_a_file_without_labels() {
        let old = vec![run(2, Some(Style::UpperLetters), "", 1)];
        assert_eq!(
            relabel(&old, &all(4)),
            vec![
                run(0, Some(Style::Decimal), "", 1),
                run(2, Some(Style::UpperLetters), "", 1),
            ]
        );
    }

    fn catalog_with(labels: Object) -> Document {
        let mut doc = Document::with_version("1.7");
        let pages = doc.add_object(
            dictionary! { "Type" => "Pages", "Kids" => Vec::<Object>::new(), "Count" => 0 },
        );
        let root = doc.add_object(dictionary! {
            "Type" => "Catalog", "Pages" => pages, "PageLabels" => labels,
        });
        doc.trailer.set("Root", root);
        doc
    }

    #[test]
    fn a_tree_is_read_and_written_back_the_same() {
        let tree = write(&book());
        let doc = catalog_with(Object::Dictionary(tree));
        assert_eq!(read(&doc), Ok(Some(book())));
    }

    #[test]
    fn nested_unsorted_and_indirect_trees_are_read() {
        let mut doc = catalog_with(Object::Null);
        let second = doc.add_object(dictionary! { "S" => "D" });
        let leaf_a = doc.add_object(dictionary! {
            "Nums" => vec![3.into(), Object::Reference(second)],
            "Limits" => vec![3.into(), 3.into()],
        });
        let leaf_b = doc.add_object(dictionary! {
            "Nums" => vec![0.into(), dictionary! { "S" => "r", "P" => Object::string_literal("x") }.into()],
        });
        let top =
            dictionary! { "Kids" => vec![Object::Reference(leaf_a), Object::Reference(leaf_b)] };
        let catalog = doc.catalog().unwrap().clone();
        let mut catalog = catalog;
        catalog.set("PageLabels", top);
        let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
        doc.objects.insert(root, Object::Dictionary(catalog));
        assert_eq!(
            read(&doc),
            Ok(Some(vec![
                run(0, Some(Style::LowerRoman), "x", 1),
                run(3, Some(Style::Decimal), "", 1),
            ]))
        );
    }

    #[test]
    fn a_file_without_labels_has_none_and_a_broken_tree_is_an_error() {
        let mut doc = catalog_with(Object::Null);
        let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
        let mut catalog = doc.catalog().unwrap().clone();
        catalog.remove(b"PageLabels");
        doc.objects
            .insert(root, Object::Dictionary(catalog.clone()));
        assert_eq!(read(&doc), Ok(None));
        // An odd number of entries.
        catalog.set("PageLabels", dictionary! { "Nums" => vec![0.into()] });
        doc.objects
            .insert(root, Object::Dictionary(catalog.clone()));
        assert_eq!(read(&doc), Err(()));
        // A cycle.
        let looped = doc.new_object_id();
        doc.objects.insert(
            looped,
            Object::Dictionary(dictionary! { "Kids" => vec![Object::Reference(looped)] }),
        );
        catalog.set("PageLabels", Object::Reference(looped));
        doc.objects.insert(root, Object::Dictionary(catalog));
        assert_eq!(read(&doc), Err(()));
    }

    #[test]
    fn a_node_that_is_reached_twice_is_damaged() {
        let mut doc = catalog_with(Object::Null);
        let leaf = doc.add_object(dictionary! { "Nums" => Vec::<Object>::new() });
        let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
        let mut catalog = doc.catalog().unwrap().clone();
        let twice = vec![Object::Reference(leaf), Object::Reference(leaf)];
        catalog.set("PageLabels", dictionary! { "Kids" => twice });
        doc.objects.insert(root, Object::Dictionary(catalog));
        assert_eq!(read(&doc), Err(()));
    }
}
