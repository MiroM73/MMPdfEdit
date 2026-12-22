//! The order Tab goes through the fields of a page (#122): the numbers the file gives them
//! (`Field::tab`, from `/Annots` with `/Tabs /W`) or, where the page has none, from top to bottom
//! and left to right. Pure: used by filling, by the Tab Order tool and by Edit Form.

use std::cmp::Ordering;
use std::collections::BTreeSet;

use crate::pdf::annot::Field;
use crate::pdf::text::TextRect;

fn rows_key(f: &Field) -> (f32, f32) {
    (f.rect.y0, f.rect.x0)
}

fn compare(a: (f32, f32), b: (f32, f32)) -> Ordering {
    a.partial_cmp(&b).unwrap_or(Ordering::Equal)
}

/// The keys of `fields` in the order Tab goes through them: by page, then by the numbers of the
/// page where any field has one (a field without a number after them), else from top to bottom
/// and left to right.
pub fn tab_order<'a, K: Copy>(fields: impl IntoIterator<Item = (K, &'a Field)>) -> Vec<K> {
    let mut all: Vec<(K, &Field)> = fields.into_iter().collect();
    let numbered: BTreeSet<usize> = all
        .iter()
        .filter(|(_, f)| f.tab.is_some())
        .map(|(_, f)| f.page)
        .collect();
    all.sort_by(|(_, a), (_, b)| {
        a.page.cmp(&b.page).then_with(|| {
            if numbered.contains(&a.page) {
                let number = |f: &Field| (f.tab.is_none(), f.tab.unwrap_or(0));
                number(a)
                    .cmp(&number(b))
                    .then_with(|| compare(rows_key(a), rows_key(b)))
            } else {
                compare(rows_key(a), rows_key(b))
            }
        })
    });
    all.into_iter().map(|(key, _)| key).collect()
}

/// Which way a page is numbered by hand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sweep {
    /// Left to right along a row, the rows from top to bottom.
    Rows,
    /// Top to bottom along a column, the columns from left to right.
    Columns,
}

/// How much of the thinner of two fields must lie beside the other for them to be in one row (or
/// column).
const SHARED: f32 = 0.5;

/// The keys of the fields of one page in the order of its rows or columns: fields whose extent
/// across overlaps by half of the thinner one are one row (column), taken one after the other.
pub fn sweep<K: Copy>(fields: &[(K, TextRect)], way: Sweep) -> Vec<K> {
    // `across` is the extent that tells which row a field is in, `along` the way inside it.
    let across = |r: &TextRect| match way {
        Sweep::Rows => (r.y0, r.y1),
        Sweep::Columns => (r.x0, r.x1),
    };
    let along = |r: &TextRect| match way {
        Sweep::Rows => r.x0,
        Sweep::Columns => r.y0,
    };
    let mut sorted: Vec<&(K, TextRect)> = fields.iter().collect();
    sorted.sort_by(|a, b| compare((across(&a.1).0, along(&a.1)), (across(&b.1).0, along(&b.1))));
    // The extent of a line (its first field) and its fields.
    type Line<'a, K> = ((f32, f32), Vec<&'a (K, TextRect)>);
    let mut lines: Vec<Line<'_, K>> = Vec::new();
    for item in sorted {
        let (low, high) = across(&item.1);
        let joined = lines.last_mut().filter(|(extent, _)| {
            let shared = high.min(extent.1) - low.max(extent.0);
            shared >= SHARED * (high - low).min(extent.1 - extent.0)
        });
        match joined {
            Some((_, line)) => line.push(item),
            None => lines.push(((low, high), vec![item])),
        }
    }
    lines
        .into_iter()
        .flat_map(|(_, mut line)| {
            line.sort_by(|a, b| {
                along(&a.1)
                    .partial_cmp(&along(&b.1))
                    .unwrap_or(Ordering::Equal)
            });
            line.into_iter().map(|(key, _)| *key)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(page: usize, x: f32, y: f32, tab: Option<u32>) -> Field {
        Field {
            page,
            rect: TextRect {
                x0: x,
                y0: y,
                x1: x + 50.0,
                y1: y + 10.0,
            },
            name: String::new(),
            group: 0,
            kind: crate::pdf::annot::FieldKind::Button,
            value: String::new(),
            selected: Vec::new(),
            checked: false,
            font: String::new(),
            default: Vec::new(),
            required: false,
            export: None,
            design: Default::default(),
            tab,
        }
    }

    #[test]
    fn a_page_without_numbers_goes_top_to_bottom_left_to_right() {
        let fields = [
            field(1, 10.0, 10.0, None),
            field(0, 10.0, 50.0, None),
            field(0, 80.0, 10.0, None),
            field(0, 10.0, 10.0, None),
        ];
        let order = tab_order(fields.iter().enumerate());
        assert_eq!(order, vec![3, 2, 1, 0]);
    }

    #[test]
    fn numbers_win_where_a_page_has_them_and_the_unnumbered_come_last() {
        let fields = [
            field(0, 10.0, 10.0, Some(7)),
            field(0, 10.0, 50.0, Some(2)),
            field(0, 80.0, 10.0, None),
            field(0, 10.0, 90.0, None),
            // Another page without numbers keeps the rows order.
            field(1, 80.0, 10.0, None),
            field(1, 10.0, 10.0, None),
        ];
        let order = tab_order(fields.iter().enumerate());
        assert_eq!(order, vec![1, 0, 2, 3, 5, 4]);
    }

    fn at(x0: f32, y0: f32, x1: f32, y1: f32) -> TextRect {
        TextRect { x0, y0, x1, y1 }
    }

    #[test]
    fn rows_and_columns_tolerate_a_little_misalignment() {
        // Two rows of two fields; the right ones are a bit lower and one is much taller.
        let fields = [
            (1, at(10.0, 10.0, 60.0, 30.0)),
            (2, at(100.0, 13.0, 160.0, 33.0)),
            (3, at(10.0, 50.0, 60.0, 70.0)),
            (4, at(100.0, 52.0, 160.0, 120.0)),
        ];
        assert_eq!(sweep(&fields, Sweep::Rows), vec![1, 2, 3, 4]);
        assert_eq!(sweep(&fields, Sweep::Columns), vec![1, 3, 2, 4]);
        assert_eq!(sweep::<u8>(&[], Sweep::Rows), Vec::<u8>::new());
    }
}
