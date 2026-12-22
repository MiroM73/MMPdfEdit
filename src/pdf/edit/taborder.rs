//! The tab order of the widgets of a page (#122): `/Annots` is written with the widgets in the
//! order of their `tab` and the page says `/Tabs /W`. Only the widgets we list change places among
//! the places widgets have in the array; other annotations, popups and widgets we do not list
//! (hidden ones, signatures) stay where they are.

use lopdf::Object;

use super::{AnnotKey, EditSession};
use crate::pdf::annot::{Annot, Field};

fn field_of(annot: Option<&Annot>) -> Option<&Field> {
    match annot? {
        Annot::Field(field) => Some(field),
        _ => None,
    }
}

impl EditSession {
    /// Whether a field of the page `slot` has another place in the order than in the file (a new
    /// field with a number counts). Then the page is written: `/Annots` in the new order, `/Tabs`.
    pub(super) fn tabs_changed(&self, slot: usize) -> bool {
        self.entries
            .iter()
            .filter(|(_, e)| e.page == slot)
            .any(|(&key, e)| {
                let Some(now) = field_of(e.shown(self.hidden == Some(key))) else {
                    return false;
                };
                match field_of(e.original.as_ref()) {
                    Some(was) => was.tab != now.tab,
                    None => now.tab.is_some(),
                }
            })
    }

    /// Puts the widgets of `list` (with the entry each one is, `None` for what is no field of
    /// ours) in the order of their numbers, in the places the widgets have. Fields without a
    /// number keep their order after the numbered ones.
    pub(super) fn sort_widgets(&self, list: &mut [(Object, Option<AnnotKey>)]) {
        let places: Vec<usize> = list
            .iter()
            .enumerate()
            .filter(|(_, (_, owner))| owner.is_some())
            .map(|(at, _)| at)
            .collect();
        let tab_of = |owner: &Option<AnnotKey>| -> Option<u32> {
            let entry = self.entries.get(&(*owner)?)?;
            field_of(entry.current.as_ref())?.tab
        };
        let mut widgets: Vec<(Object, Option<AnnotKey>)> =
            places.iter().map(|&at| list[at].clone()).collect();
        // A stable sort: equal numbers and the fields without one keep their order.
        widgets.sort_by_key(|(_, owner)| {
            let tab = tab_of(owner);
            (tab.is_none(), tab.unwrap_or(0))
        });
        for (&at, widget) in places.iter().zip(widgets) {
            list[at] = widget;
        }
    }
}
