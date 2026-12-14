//! The outline in the edit session (#94): replacing it, settling new targets, the items the
//! Bookmarks pane shows. Reading and writing the file is in `outline_io.rs`.

use super::outline::{self, OutlineChange, OutlineNode, OutlineTarget};
use super::{EditError, EditSession, PageId};

impl EditSession {
    /// The outline as it is now (#94).
    pub fn outline(&self) -> &[OutlineNode] {
        &self.outline
    }

    /// Replaces the outline (#94). A target given as a place on the page as shown (`At`) becomes
    /// an `/XYZ` destination (zoom inherited); applying `before` of the answer undoes it.
    pub fn apply_outline(&mut self, new: &[OutlineNode]) -> Result<OutlineChange, EditError> {
        let mut after = new.to_vec();
        self.settle_targets(&mut after)?;
        let before = std::mem::replace(&mut self.outline, after.clone());
        Ok(OutlineChange {
            base: self.base_outline.clone(),
            before,
            after,
        })
    }

    fn settle_targets(&self, nodes: &mut [OutlineNode]) -> Result<(), EditError> {
        for node in nodes {
            match node.target {
                OutlineTarget::At { slot, y } => {
                    node.target = OutlineTarget::Page {
                        slot,
                        view: self.settle_at(slot, y)?,
                    };
                }
                OutlineTarget::Page { slot, .. } if slot >= self.pages.len() => {
                    return Err(EditError::NoSuchTarget);
                }
                _ => {}
            }
            self.settle_targets(&mut node.children)?;
        }
        Ok(())
    }

    /// A place of a page as shown (`y` view points from its top) as the `/XYZ` view of a
    /// destination (zoom inherited); shared by bookmarks and links (#94, #96).
    pub(super) fn settle_at(&self, slot: PageId, y: f32) -> Result<outline::DestView, EditError> {
        if slot >= self.pages.len() {
            return Err(EditError::NoSuchTarget);
        }
        let geometry = self.shown_geometry(slot);
        let (x, top) = geometry.to_user(0.0, y.max(0.0));
        // On a page turned by a quarter the top of the view is an edge of x.
        let left = matches!(
            geometry.rotate,
            crate::pdf::annot::Rotation::Quarter | crate::pdf::annot::Rotation::ThreeQuarters
        )
        .then_some(x);
        Ok(outline::DestView::Xyz {
            left,
            top: Some(top),
            zoom: None,
        })
    }

    /// The page a slot stands for now: itself while it is shown, else the page that replaced it
    /// (#90); `None` when it was deleted.
    pub(super) fn slot_shown(&self, slot: PageId) -> Option<PageId> {
        if self.view_of(slot).is_some() {
            return Some(slot);
        }
        self.replaced
            .iter()
            .find(|&(&new, &old)| old == slot && self.view_of(new).is_some())
            .map(|(&new, _)| new)
    }

    /// The outline for the Bookmarks pane: page numbers as shown now, the place on the page in
    /// view coordinates.
    pub fn outline_items(&self) -> Vec<crate::pdf::OutlineItem> {
        fn go(s: &EditSession, nodes: &[OutlineNode]) -> Vec<crate::pdf::OutlineItem> {
            nodes
                .iter()
                .map(|n| {
                    let (page, top, zoom) = match &n.target {
                        OutlineTarget::Page { slot, view } => match s.slot_shown(*slot) {
                            Some(shown) => {
                                let geometry = s.shown_geometry(shown);
                                // On a page turned by a quarter the view's y comes from the user x.
                                let sideways = matches!(
                                    geometry.rotate,
                                    crate::pdf::annot::Rotation::Quarter
                                        | crate::pdf::annot::Rotation::ThreeQuarters
                                );
                                let b = geometry.visible;
                                let (left, top) = (view.left(), view.top());
                                let known = if sideways { left } else { top };
                                let y = known.map(|_| {
                                    geometry
                                        .to_view(left.unwrap_or(b.x0), top.unwrap_or(b.y1))
                                        .1
                                });
                                (s.view_of(shown), y, view.zoom())
                            }
                            None => (None, None, None),
                        },
                        _ => (None, None, None),
                    };
                    crate::pdf::OutlineItem {
                        title: n.title.clone(),
                        page,
                        top,
                        zoom,
                        open: n.open,
                        kept: n.target == OutlineTarget::Kept,
                        children: go(s, &n.children),
                    }
                })
                .collect()
        }
        go(self, &self.outline)
    }
}
