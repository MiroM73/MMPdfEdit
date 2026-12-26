//! The page state of the edit session: the pages as shown and the page operations (moved out of
//! `edit.rs`, #171).
use super::*;

impl EditSession {
    /// The file as it was read.
    pub fn base(&self) -> Arc<Base> {
        self.base.clone()
    }

    /// The pages the document has now.
    pub fn page_count(&self) -> usize {
        self.state.len()
    }

    /// The page structure now.
    pub fn page_state(&self) -> &PageState {
        &self.state
    }

    pub(super) fn set_state(&mut self, state: PageState) {
        self.view = vec![None; self.pages.len()];
        for (at, &slot) in state.order.iter().enumerate() {
            self.view[slot] = Some(at);
        }
        self.turned |= !state.turn.is_empty();
        self.state = state;
    }

    /// The position in the document of a page of the session, `None` when it was deleted.
    pub(super) fn view_of(&self, slot: PageId) -> Option<usize> {
        self.view.get(slot).copied().flatten()
    }

    pub(super) fn slot_at(&self, page: usize) -> Option<PageId> {
        self.state.order.get(page).copied()
    }

    /// The geometry of a page as shown: the file's, cropped and turned further.
    pub(super) fn shown_geometry(&self, slot: PageId) -> PageGeometry {
        let crop = self.state.crop.get(&slot).copied();
        self.pages[slot]
            .framed(self.state.turn_of(slot), crop)
            .geometry
    }

    /// Width and height of a page as shown; must agree with the engine for the page to be edited.
    pub fn view_size(&self, page: usize) -> Option<(f32, f32)> {
        Some(self.shown_geometry(self.slot_at(page)?).view_size())
    }

    /// Width and height of every page as shown.
    pub fn view_sizes(&self) -> Vec<(f32, f32)> {
        (0..self.state.len())
            .filter_map(|page| self.view_size(page))
            .collect()
    }

    /// Whether the pages differ from those of the file.
    #[cfg(test)] // the UI compares with what was saved last (`editing.rs`)
    pub fn pages_changed(&self) -> bool {
        self.state != PageState::identity(self.base_pages)
    }

    /// Changes the pages: the operation is checked first and nothing happens when it is refused.
    /// Applying `before` of the answer undoes it.
    pub fn apply_pages(&mut self, op: &PageOp) -> Result<PageChange, EditError> {
        if let PageOp::SetBox(boxes) = op
            && self.cropped_state(boxes).is_none()
        {
            return Err(EditError::Unchanged);
        }
        if let PageOp::Unmark { pages, kinds } = op
            && self.unmarked_state(pages, *kinds).is_none()
        {
            return Err(EditError::Unchanged);
        }
        if let PageOp::Insert { set, .. } | PageOp::Replace { set, .. } = op
            && set.protected
            && self.streams_are_open_by_default()
        {
            return Err(EditError::AddedReadable);
        }
        let next = match op {
            PageOp::Rotate { pages, quarters } => self.state.rotated(pages, *quarters),
            PageOp::Delete { pages } => self.state.deleted(pages),
            PageOp::Move { pages, to } => self.state.moved(pages, *to),
            PageOp::Insert { set, at } => self.inserted_state(set, *at),
            PageOp::Replace { targets, set } => self.replaced_state(targets, set),
            PageOp::Duplicate { pages, at, prefix } => self.duplicated_state(pages, *at, prefix),
            PageOp::Blank { at } => {
                let from = self.state.order.get(at.saturating_sub(1)).copied();
                let (width, height) = from
                    .and_then(|slot| self.view_size(self.view_of(slot)?))
                    .unwrap_or((595.0, 842.0));
                self.inserted_state(&ImportSet::blank(width, height), *at)
            }
            PageOp::SetLabels(ranges) => self.labelled_state(ranges),
            PageOp::SetBox(boxes) => self.cropped_state(boxes),
            PageOp::Mark { marks, replace } => self.marked_state(marks, *replace),
            PageOp::Unmark { pages, kinds } => self.unmarked_state(pages, *kinds),
            PageOp::Set(state) => self.is_valid(state).then(|| state.clone()),
        }
        .ok_or(EditError::NoSuchTarget)?;
        let before = std::mem::replace(&mut self.state, next.clone());
        self.set_state(next.clone());
        Ok(PageChange {
            before,
            after: next,
        })
    }

    /// The state of a [`PageOp::SetLabels`].
    pub(super) fn labelled_state(&self, ranges: &[LabelRange]) -> Option<PageState> {
        if !labels::is_sane(ranges, self.state.len()) {
            return None;
        }
        let mut next = self.state.clone();
        next.labels = Some(Arc::new(LabelSet {
            order: self.state.order.clone(),
            ranges: if labels::is_plain(ranges) {
                Vec::new()
            } else {
                ranges.to_vec()
            },
        }));
        Some(next)
    }

    /// The state of a [`PageOp::Replace`]: the new pages take the places of the old ones.
    pub(super) fn replaced_state(
        &mut self,
        targets: &[(PageId, usize)],
        set: &ImportSet,
    ) -> Option<PageState> {
        let shown = self.state.len();
        let target_of = |slot: PageId| targets.iter().find(|t| t.0 == slot).map(|t| t.1);
        // Nothing to do (every page is gone) or a page of the set that does not exist.
        if !targets.iter().any(|t| self.state.order.contains(&t.0))
            || targets.iter().any(|t| t.1 >= set.pages.len())
        {
            return None;
        }
        let mut next = self.inserted_state(set, shown)?;
        let fresh: Vec<PageId> = next.order.split_off(shown);
        for place in &mut next.order {
            if let Some(k) = target_of(*place) {
                let old = *place;
                *place = fresh[k];
                next.turn.remove(&old);
                next.crop.remove(&old);
                next.marks.remove(&old);
                next.stripped.remove(&old);
                // A page that stands for a page of the file has its label; a replaced
                // replacement stands for the same one.
                let origin = self.replaced.get(&old).copied().unwrap_or(old);
                self.replaced.insert(*place, origin);
            }
        }
        Some(next)
    }

    /// The state with the pages of `set` before page `at`; the set is taken into the session.
    pub(super) fn inserted_state(&mut self, set: &ImportSet, at: usize) -> Option<PageState> {
        if at > self.state.len() || set.is_empty() {
            return None;
        }
        let offset = self.reserved;
        self.reserved += set.size;
        let mut slots = Vec::new();
        let mut objects = BTreeMap::new();
        for (&(number, generation), object) in &set.objects {
            objects.insert(
                (number + offset, generation),
                import::shifted(object.clone(), offset),
            );
        }
        // The annotations that came with the pages are numbered like those of a file (#72): the
        // walk reads them from a little document of the set's own objects.
        let mut reading = Document::new();
        reading.objects = std::mem::take(&mut objects);
        let mut scanner = Scanner::new(self.next_key);
        for page in &set.pages {
            let slot = self.pages.len();
            let dict = import::shifted_dict(page.dict.clone(), offset);
            let annots: Vec<Object> = dict
                .get(b"Annots")
                .ok()
                .and_then(|o| o.as_array().ok())
                .cloned()
                .unwrap_or_default();
            let ordered = super::scan::ordered_tabs(&reading, &dict);
            scanner.page(&reading, slot, page.geometry, &annots, ordered);
            let media = parse::media_box(&reading, &dict);
            self.pages.push(Page {
                id: (page.id.0 + offset, page.id.1),
                geometry: page.geometry,
                media,
                annots,
                array: None,
                viewports: crate::pdf::measure::user_viewports(&reading, &dict),
            });
            self.inserted.insert(slot, dict);
            slots.push(slot);
        }
        objects = std::mem::take(&mut reading.objects);
        self.next_key = scanner.next_key;
        self.entries.extend(scanner.finish());
        let mut next = self.state.clone();
        next.order.splice(at..at, slots.iter().copied());
        self.pools.push(Pool {
            slots,
            objects,
            layers: set.layers.shifted(offset),
        });
        Some(next)
    }

    /// Whether `state` names pages of this session only, each once.
    pub(super) fn is_valid(&self, state: &PageState) -> bool {
        let mut seen = HashSet::new();
        !state.order.is_empty()
            && state
                .order
                .iter()
                .all(|&slot| slot < self.pages.len() && seen.insert(slot))
            && state
                .turn
                .iter()
                .all(|(slot, turn)| seen.contains(slot) && matches!(turn, 90 | 180 | 270))
            && state.crop.keys().all(|slot| seen.contains(slot))
            && state.marks.keys().all(|slot| seen.contains(slot))
            && state.stripped.keys().all(|slot| seen.contains(slot))
            && state.labels.as_ref().is_none_or(|set| {
                set.order.iter().all(|&slot| slot < self.pages.len())
                    && labels::is_sane(&set.ranges, set.order.len())
            })
    }

    /// What the UI needs after the pages changed from `before`.
    pub fn reorganised(&self, change: PageChange) -> Reorganised {
        Reorganised {
            sizes: self.view_sizes(),
            from: change.after.same_pictures(&change.before),
            annots: self.annotations(),
            labels: Vec::new(),
            label_ranges: self.label_ranges(),
            viewports: self.viewports(),
            change,
        }
    }
}
