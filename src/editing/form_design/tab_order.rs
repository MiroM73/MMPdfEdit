//! The tab order of the fields of a page (#122, step 3): the number every field shows, the tool
//! that numbers them by clicking, and numbering a page by rows or columns. The order itself (what
//! filling goes by) is `pdf::field_order`; a number is `Field::tab`, written as the order of the
//! widgets in `/Annots`.

use std::collections::BTreeMap;

use super::*;
use crate::pdf::field_order::{Sweep, sweep, tab_order};

impl DocEdit {
    /// The number a new field of `page` gets: the next one when the page has an order, else none.
    pub fn next_tab(&self, page: usize) -> Option<u32> {
        let tabs = self
            .form_fields()
            .into_iter()
            .filter(|(_, f)| f.page == page)
            .filter_map(|(_, f)| f.tab);
        tabs.max().map(|top| top + 1)
    }

    /// The keys of the fields of `page` in the order Tab goes through them now.
    fn page_order(&self, page: usize) -> Vec<AnnotKey> {
        let fields = self.form_fields();
        tab_order(
            fields
                .iter()
                .filter(|(_, f)| f.page == page)
                .map(|(key, f)| (*key, *f)),
        )
    }

    /// The number (from 1) of every field of `page` in the order Tab goes through them now.
    pub fn form_tab_numbers(&self, page: usize) -> BTreeMap<AnnotKey, usize> {
        let order = self.page_order(page);
        order
            .into_iter()
            .enumerate()
            .map(|(at, key)| (key, at + 1))
            .collect()
    }

    /// How many fields of `page` have their place in this round of numbering (0 for another page).
    pub fn form_order_placed_on(&self, page: usize) -> usize {
        if self.form.order_page == page {
            self.form.order_next
        } else {
            0
        }
    }

    /// Starts numbering again from 1 (Escape, the tool chosen again, Start again).
    pub fn form_order_restart(&mut self) {
        self.form.order_next = 0;
    }

    /// The field numbers are asked for in the order of `keys`: only those that change are sent.
    fn set_tab_order(&mut self, keys: &[AnnotKey]) {
        let changes: Vec<Change> = keys
            .iter()
            .enumerate()
            .filter_map(|(at, &key)| {
                let field = self.design_field(key)?;
                (field.tab != Some(at as u32)).then(|| {
                    // Nothing is drawn again: no font is named (as `design_change` does).
                    let mut field = field.clone();
                    field.tab = Some(at as u32);
                    Change {
                        key: Some(key),
                        after: Some(Annot::Field(field)),
                    }
                })
            })
            .collect();
        self.apply_form_changes(changes);
    }

    /// A click of the Tab Order tool: the field there gets the next number and the others keep
    /// their order; with `after` (Shift) the numbering goes on after the field, which stays.
    /// `true`: a field was hit.
    pub fn form_order_click(&mut self, page: usize, x: f32, y: f32, after: bool) -> bool {
        self.form.gesture = None;
        if self.phase != Phase::Ready {
            return false;
        }
        let Some(hit) = self.form_hit(page, x, y) else {
            return false;
        };
        let Some(field_page) = self.design_field(hit).map(|f| f.page) else {
            return false;
        };
        let mut order = self.page_order(field_page);
        let Some(at) = order.iter().position(|&k| k == hit) else {
            return false;
        };
        // The numbering belongs to one page: another page starts again.
        if self.form.order_page != field_page {
            self.form.order_page = field_page;
            self.form.order_next = 0;
        }
        if after {
            self.form.order_next = at + 1;
            return true;
        }
        // A field that was placed already moves behind the last one placed.
        let placed = self.form.order_next.min(order.len());
        let to = if at < placed { placed - 1 } else { placed };
        order.remove(at);
        order.insert(to, hit);
        self.form.order_next = if at < placed { placed } else { placed + 1 };
        self.set_tab_order(&order);
        true
    }

    /// Numbers the fields of `page` by rows or by columns, as one step.
    pub fn form_order_by(&mut self, page: usize, way: Sweep) {
        if self.phase != Phase::Ready {
            return;
        }
        let items: Vec<(AnnotKey, TextRect)> = self
            .form_fields()
            .into_iter()
            .filter(|(_, f)| f.page == page)
            .map(|(key, f)| (key, f.rect))
            .collect();
        let keys = sweep(&items, way);
        self.form.order_next = 0;
        self.set_tab_order(&keys);
    }
}
