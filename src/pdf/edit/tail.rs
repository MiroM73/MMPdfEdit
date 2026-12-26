//! Building the incremental update of the edit session: the tail (moved out of `edit.rs`, #171).
use lopdf::IncrementalDocument;

use super::*;

impl EditSession {
    /// The new `/Annots` of a page and whether it differs from the base. `ids` are the objects of
    /// the annotations that are written in the update.
    pub(super) fn annots_of(
        &self,
        page: usize,
        ids: &BTreeMap<AnnotKey, ObjectId>,
    ) -> Option<(Vec<Object>, bool)> {
        let base = &self.pages.get(page)?.annots;
        let here = || self.entries.iter().filter(|(_, e)| e.page == page);
        let mut removed = HashSet::new();
        let mut popups = HashSet::new();
        let mut replaced = BTreeMap::new();
        // The fields of the file by their place in the array (for the tab order, #122).
        let mut owners: BTreeMap<usize, AnnotKey> = BTreeMap::new();
        let mut promoted = false;
        for (&key, entry) in here() {
            let Some(slot) = &entry.slot else {
                continue;
            };
            if entry.shown(self.hidden == Some(key)).is_none() {
                removed.insert(slot.index);
                popups.extend(entry.popup());
            } else if slot.id.is_none() && entry.rewritten() {
                // A changed dictionary inside the array becomes an object of its own.
                promoted = true;
                if let Some(&id) = ids.get(&key) {
                    replaced.insert(slot.index, id);
                }
            }
            if matches!(entry.current, Some(Annot::Field(_))) {
                owners.insert(slot.index, key);
            }
        }
        let mut changed = !removed.is_empty() || promoted;
        let mut list: Vec<(Object, Option<AnnotKey>)> = base
            .iter()
            .enumerate()
            .filter(|(index, object)| {
                !removed.contains(index)
                    && !object.as_reference().is_ok_and(|id| popups.contains(&id))
            })
            .map(|(index, object)| {
                let object = match replaced.get(&index) {
                    Some(&id) => Object::Reference(id),
                    None => object.clone(),
                };
                (object, owners.get(&index).copied())
            })
            .collect();
        for (&key, entry) in here() {
            if entry.slot.is_none() && entry.shown(self.hidden == Some(key)).is_some() {
                changed = true;
                let id = ids.get(&key).copied().unwrap_or_default();
                let owner = matches!(entry.current, Some(Annot::Field(_))).then_some(key);
                list.push((Object::Reference(id), owner));
            }
        }
        // Another order of the widgets (#122).
        if self.tabs_changed(page) {
            changed = true;
            self.sort_widgets(&mut list);
        }
        let list = list.into_iter().map(|(object, _)| object).collect();
        Some((list, changed))
    }

    /// The dictionary of a page of the file, to be rewritten in the update.
    pub(super) fn page_dict<'a>(
        &self,
        dicts: &'a mut BTreeMap<PageId, Dictionary>,
        slot: PageId,
    ) -> Result<&'a mut Dictionary, EditError> {
        use std::collections::btree_map::Entry as Map;
        match dicts.entry(slot) {
            Map::Occupied(found) => Ok(found.into_mut()),
            Map::Vacant(empty) if slot >= self.base_pages => {
                let dict = self.inserted.get(&slot).ok_or(EditError::NoSuchTarget)?;
                Ok(empty.insert(dict.clone()))
            }
            Map::Vacant(empty) => {
                let dict = self
                    .doc
                    .get_dictionary(self.pages[slot].id)
                    .map_err(|e| EditError::Write(e.to_string()))?;
                Ok(empty.insert(dict.clone()))
            }
        }
    }

    /// Builds the update that turns the base into the current state.
    pub fn tail(&mut self) -> Result<Tail, EditError> {
        // The annotations that are written: new ones and changed ones, on pages that are there.
        let written: Vec<AnnotKey> = self
            .entries
            .iter()
            .filter(|&(&key, e)| {
                let shown = e.shown(self.hidden == Some(key));
                shown.is_some() && e.rewritten() && self.view_of(e.page).is_some()
            })
            .map(|(&key, _)| key)
            .collect();
        let touched: Vec<PageId> = self
            .state
            .order
            .iter()
            .copied()
            .filter(|&slot| {
                self.annots_of(slot, &BTreeMap::new())
                    .is_some_and(|(_, changed)| changed)
            })
            .collect();
        // The pages differ from the file: another set or order needs a new tree, a turn only the
        // page.
        let rebuilt_tree = !self.state.order.iter().copied().eq(0..self.base_pages);
        let info_changed = self.info != self.base_info;
        // Fields taken out (#187, #122): the form changes even when no page does.
        let removed_fields = self.removed_fields();
        // A bookmark of a page that was deleted or replaced needs the outline written again.
        let outline_changed = self.outline != self.base_outline || {
            let mut slots = Vec::new();
            outline::slots(&self.outline, &mut slots);
            // A destination that names its page by number names another page once they move.
            let numbered = self.base_items.values().any(|b| b.numbered);
            rebuilt_tree && (numbered || slots.iter().any(|&s| self.view_of(s).is_none()))
        };
        if written.is_empty()
            && touched.is_empty()
            && !rebuilt_tree
            && self.state.turn.is_empty()
            && self.state.crop.is_empty()
            && !info_changed
            && !outline_changed
            && self.state.labels.is_none()
            && self.state.marks.is_empty()
            && self.state.stripped.is_empty()
            && removed_fields.is_empty()
        {
            return Ok(Tail::default());
        }

        let mut update = Document::new_from_prev(&self.doc);
        // The numbers of the inserted pages are taken; what is made now comes after them.
        update.max_id = update.max_id.max(self.reserved);
        // A hybrid file's extra table belongs to its own section only.
        update.trailer.remove(b"XRefStm");
        // What the inserted pages need (a set whose pages are all away is not written). First: a
        // comment of theirs that was changed is written over its object from here on.
        for pool in &self.pools {
            if pool.slots.iter().any(|&slot| self.view_of(slot).is_some()) {
                for (&id, object) in &pool.objects {
                    update.set_object(id, object.clone());
                }
            }
        }
        let fonts = self.embed_fonts(&mut update, &written)?;
        let mut ids = BTreeMap::new();
        let mut images = stamp_ap::Images::new();
        let mut files = attach::Files::new();
        // The field nodes a widget's `/V` is written to.
        let mut nodes: BTreeMap<ObjectId, Dictionary> = BTreeMap::new();
        for &key in &written {
            let entry = &self.entries[&key];
            let id = match entry.slot.as_ref().and_then(|s| s.id) {
                Some(id) => id,
                None => update.new_object_id(),
            };
            ids.insert(key, id);
        }
        let groups = self.group_nodes(&mut update, &written);
        for &key in &written {
            let entry = &self.entries[&key];
            let annot = entry.current.as_ref().ok_or(EditError::NoSuchTarget)?;
            let page = &self.pages[entry.page].framed(entry.turn, entry.crop);
            // Compared with the base: the update is built against it.
            let redraw = entry.original.as_ref().is_none_or(|o| !o.same_look(annot));
            let dict = match annot {
                Annot::Field(field) => {
                    let group = groups.get(&field.group).copied();
                    let place = super::fields::Place {
                        id: ids[&key],
                        group: group.filter(|_| entry.slot.is_none()),
                    };
                    self.field_dictionary(&mut update, entry, field, &fonts, &mut nodes, place)?
                }
                Annot::Text(note) => {
                    let font = &self.fonts[&note.font];
                    let rotate = page.geometry.rotate;
                    let ap = appearance(&mut update, note, font, &fonts[&note.font], rotate);
                    dictionary_of(entry, note, page, ap)
                }
                _ if !redraw => comment_dictionary(entry, page, annot.comment()),
                Annot::Markup(markup) => {
                    let rect = markup::markup_rect(page.geometry, &markup.quads);
                    let ap = markup::markup_appearance(&mut update, markup, page.geometry, rect);
                    markup_dictionary(entry, markup, page, ap, rect)
                }
                Annot::Note(note) => {
                    // A reply is not drawn (readers list it); its parent is named by object.
                    let parent = entry
                        .meta
                        .parent
                        .filter(|_| entry.slot.is_none())
                        .and_then(|p| {
                            ids.get(&p)
                                .copied()
                                .or_else(|| self.entries.get(&p)?.slot.as_ref()?.id)
                        });
                    let ap = if parent.is_some() {
                        markup::empty_appearance(&mut update)
                    } else {
                        markup::note_appearance(&mut update, note)
                    };
                    note_dictionary(entry, note, page, ap, parent)
                }
                Annot::Shape(shape) => {
                    let rect = shape_ap::rect(page.geometry, shape);
                    let ap = shape_ap::appearance(&mut update, shape, page.geometry, rect);
                    shape_dictionary(entry, shape, page, ap, rect)
                }
                Annot::Stamp(stamp) => {
                    // What is turned fills the box that holds it.
                    let rect = page.geometry.rect_to_user(stamp.bounds());
                    let font = match &stamp.look {
                        StampLook::Text { font, .. } => Some((&self.fonts[font], &fonts[font])),
                        _ => None,
                    };
                    let original = match &entry.original {
                        Some(Annot::Stamp(o)) => Some(o),
                        _ => None,
                    };
                    let ap = stamp_ap::appearance(
                        &mut update,
                        &self.doc,
                        stamp,
                        original,
                        page.geometry,
                        font,
                        &mut images,
                    );
                    stamp_dictionary(entry, stamp, page, ap, rect)
                }
                Annot::Redact(mark) => {
                    let rect = markup::markup_rect(page.geometry, &mark.quads);
                    let ap = redactmark::appearance(&mut update, page.geometry, mark, rect);
                    redact_dictionary(entry, mark, page, ap, rect)
                }
                Annot::Attachment(file) => {
                    attachment_dictionary(&mut update, entry, file, page, &mut files)
                }
                // `apply` lets only its comment change.
                Annot::Other(_) | Annot::EmptySignature(_) => return Err(EditError::NotEditable),
                Annot::Link(link) => self.link_dictionary(entry, link, page),
            };
            update.set_object(ids[&key], dict);
        }
        for (id, node) in nodes {
            update.set_object(id, node);
        }

        // The page dictionaries that change, by slot.
        let mut dicts: BTreeMap<PageId, Dictionary> = BTreeMap::new();
        for slot in touched {
            let (list, _) = self.annots_of(slot, &ids).ok_or(EditError::NoSuchTarget)?;
            match self.pages[slot].array {
                Some(array) => update.set_object(array, Object::Array(list)),
                None => {
                    self.page_dict(&mut dicts, slot)?.set("Annots", list);
                }
            }
            // The page tabs through its widgets in that order (a page that says `/A` keeps it:
            // the widgets are in their places among the annotations).
            if self.tabs_changed(slot) {
                let page = self.page_dict(&mut dicts, slot)?;
                let named = page.get(b"Tabs").and_then(Object::as_name).ok();
                if !matches!(named, Some(b"W" | b"A")) {
                    page.set("Tabs", Object::Name(b"W".to_vec()));
                }
            }
        }
        if rebuilt_tree {
            self.write_tree(&mut update, &mut dicts)?;
        }
        let layers = self.write_marks(&mut update, &mut dicts)?;
        let relabelled = rebuilt_tree || self.state.labels.is_some();
        // The layers of the inserted pages that are shown (#207).
        let inserted_layers: Vec<&merge_layers::LayerPart> = self
            .pools
            .iter()
            .filter(|p| p.slots.iter().any(|&slot| self.view_of(slot).is_some()))
            .map(|p| &p.layers)
            .filter(|l| !l.is_empty())
            .collect();
        if relabelled || outline_changed || !layers.is_empty() || !inserted_layers.is_empty() {
            self.write_catalog(
                &mut update,
                relabelled,
                outline_changed,
                &layers,
                &inserted_layers,
            );
        }
        // After everything that writes the catalog, the field nodes and the arrays: it merges.
        self.write_form(&mut update, &written, &ids, &groups)?;
        if !removed_fields.is_empty() {
            self.drop_button_values(&mut update)?;
            self.cut_fields(&mut update, &removed_fields)?;
        }
        for (&slot, &turn) in &self.state.turn {
            let degrees = self.pages[slot].geometry.rotate.plus(turn).degrees();
            self.page_dict(&mut dicts, slot)?.set("Rotate", degrees);
        }
        for (&slot, &crop) in &self.state.crop {
            self.page_dict(&mut dicts, slot)?
                .set("CropBox", crop.object());
        }
        for (slot, dict) in dicts {
            update.set_object(self.pages[slot].id, dict);
        }
        if info_changed {
            info::write(&mut update, &self.doc, &self.info)?;
        }

        if let Some(state) = &self.doc.encryption_state {
            // Appended, what was decrypted wrong would be encrypted once more.
            if update
                .objects
                .keys()
                .any(|id| self.wrongly_read.contains(id))
            {
                return Err(EditError::Unreadable(
                    "the file could not be decrypted completely".into(),
                ));
            }
            // An attached file would be written with the filter of the other streams.
            if crate::pdf::stream_filters::attachments_differ(state)
                && crate::pdf::stream_filters::attached_files(&update.objects)
                    .iter()
                    .any(|id| update.objects.contains_key(id))
            {
                return Err(EditError::AttachmentReadable);
            }
        }

        // A stream of the file is named by an update, never repeated: its data is not here.
        if slim::has_dropped(&update) {
            return Err(EditError::Write("a stream has no data".into()));
        }
        // `lopdf` writes the base again and counts the positions from its start. It gets zeros of
        // the same length (memory the system does not provide until it is touched) and the last
        // byte, which decides about a line break; of the parsed file it needs only the trailer,
        // the kind of the cross-reference table and the encryption.
        let mut zeros = vec![0; self.base.len()];
        if let (Some(end), Some(last)) = (zeros.last_mut(), self.base.last()) {
            *end = last;
        }
        let mut prev = Document::new_from_prev(&self.doc);
        prev.encryption_state.clone_from(&self.doc.encryption_state);
        let mut inc = IncrementalDocument::create_from(zeros, prev);
        inc.new_document = update;
        let mut out = SkipWriter {
            skip: self.base.len(),
            out: Vec::new(),
        };
        inc.save_to(&mut out)
            .map_err(|e| EditError::Write(e.to_string()))?;
        Ok(Tail {
            bytes: out.out,
            ids,
            text_readable: self.text_readable,
        })
    }

    /// Writes the page tree for the pages as they are now: the root takes every page as its child
    /// (same object, so the catalog stays), a page that hung from another node gets what it
    /// inherited from the nodes it leaves.
    pub(super) fn write_tree(
        &self,
        update: &mut Document,
        dicts: &mut BTreeMap<PageId, Dictionary>,
    ) -> Result<(), EditError> {
        let prev = &self.doc;
        fn damaged<E>(_: E) -> EditError {
            EditError::Unreadable("the page tree cannot be read".into())
        }
        let root = tree_root(prev).ok_or_else(|| damaged(()))?;
        let mut kids = Vec::with_capacity(self.state.order.len());
        for &slot in &self.state.order {
            let id = self.pages[slot].id;
            kids.push(Object::Reference(id));
            if slot >= self.base_pages {
                self.page_dict(dicts, slot)?.set("Parent", root);
                continue;
            }
            let old = prev.get_dictionary(id).map_err(damaged)?;
            if old.get(b"Parent").and_then(Object::as_reference).ok() == Some(root) {
                continue;
            }
            let dict = self.page_dict(dicts, slot)?;
            for key in [&b"Resources"[..], b"MediaBox", b"CropBox", b"Rotate"] {
                if !dict.has(key)
                    && let Some(value) = inherited_raw(prev, old, key)
                {
                    dict.set(key, value);
                }
            }
            dict.set("Parent", root);
        }
        let mut dict = prev.get_dictionary(root).map_err(damaged)?.clone();
        dict.set("Kids", kids);
        dict.set("Count", self.state.order.len() as i64);
        update.set_object(root, dict);
        Ok(())
    }

    /// Writes the catalog once with what changed in it: the page labels of a new page order,
    /// the outline (#94).
    pub(super) fn write_catalog(
        &self,
        update: &mut Document,
        labels: bool,
        outline: bool,
        layers: &[ObjectId],
        inserted_layers: &[&merge_layers::LayerPart],
    ) {
        let prev = &self.doc;
        let Some(root) = prev
            .trailer
            .get(b"Root")
            .ok()
            .and_then(|root| root.as_reference().ok())
        else {
            return;
        };
        let Ok(mut catalog) = prev.get_dictionary(root).cloned() else {
            return;
        };
        if labels {
            self.write_labels(&mut catalog);
        }
        merge_layers::add_to_catalog(prev, &mut catalog, inserted_layers);
        marks::add_layers(prev, &mut catalog, layers);
        if outline {
            let page_ref = |slot: PageId| self.slot_shown(slot).map(|s| self.pages[s].id);
            let unchanged = |slot: PageId| self.view_of(slot).is_some();
            let same_place = |slot: PageId| self.view_of(slot) == Some(slot);
            let pages = outline_io::Pages {
                page_ref: &page_ref,
                unchanged: &unchanged,
                same_place: &same_place,
            };
            outline_io::write(
                update,
                prev,
                &self.outline,
                &self.base_items,
                &pages,
                &mut catalog,
            );
        }
        update.set_object(root, catalog);
    }

    /// Writes the page labels for the pages as they are now (#71): every page keeps the label it
    /// had (the one the user gave it, #107, else the file's), a page that is new since then
    /// continues the one before it. A file without labels stays without; a tree that cannot be
    /// read is dropped (labels that are wrong are worse than none).
    pub(super) fn write_labels(&self, catalog: &mut Dictionary) {
        match self.ranges_now() {
            Ok(None) => {}
            Ok(Some(ranges)) if !ranges.is_empty() => {
                catalog.set("PageLabels", labels::write(&ranges));
            }
            _ => {
                catalog.remove(b"PageLabels");
            }
        }
    }

    /// The ranges of the page labels for the pages as they are now: `Ok(None)` when the document
    /// never had any, an empty list when the user took them away.
    pub(super) fn ranges_now(&self) -> Result<Option<Vec<LabelRange>>, ()> {
        // A page that replaced another stands for it.
        let origin = |slot: PageId| self.replaced.get(&slot).copied().unwrap_or(slot);
        let (old, order): (_, Vec<Option<usize>>) = match &self.state.labels {
            Some(set) if set.ranges.is_empty() => return Ok(Some(Vec::new())),
            Some(set) => {
                let at: HashMap<PageId, usize> = set
                    .order
                    .iter()
                    .enumerate()
                    .map(|(at, &slot)| (origin(slot), at))
                    .collect();
                let order = self.state.order.iter();
                let order = order.map(|&slot| at.get(&origin(slot)).copied());
                (set.ranges.clone(), order.collect())
            }
            None => {
                let Some(old) = labels::read(&self.doc)? else {
                    return Ok(None);
                };
                let order = self.state.order.iter();
                let order = order.map(|&slot| Some(origin(slot)).filter(|&s| s < self.base_pages));
                (old, order.collect())
            }
        };
        Ok(Some(labels::relabel(&old, &order)))
    }

    /// The ranges of the labels now (#107), for Number Pages.
    pub fn label_ranges(&self) -> Vec<LabelRange> {
        self.ranges_now().ok().flatten().unwrap_or_default()
    }

    /// One subset per font, shared by the annotations that use it.
    pub(super) fn embed_fonts(
        &self,
        update: &mut Document,
        written: &[AnnotKey],
    ) -> Result<HashMap<String, EmbeddedFont>, EditError> {
        let mut uses: BTreeMap<&str, FontUse> = BTreeMap::new();
        for key in written {
            if let Some(Annot::Field(field)) = &self.entries[key].current {
                if !super::fields::is_redrawn(&self.entries[key], field) {
                    continue;
                }
                let font = self
                    .fonts
                    .get(&field.font)
                    .ok_or_else(|| EditError::UnknownFont(field.font.clone()))?;
                uses.entry(&field.font)
                    .or_insert_with(|| FontUse::new(font))
                    .add(&form_ap::drawn_text(field));
                continue;
            }
            if let Some(Annot::Stamp(stamp)) = &self.entries[key].current
                && let StampLook::Text {
                    font: name,
                    label,
                    line,
                    ..
                } = &stamp.look
            {
                let font = self
                    .fonts
                    .get(name)
                    .ok_or_else(|| EditError::UnknownFont(name.clone()))?;
                let used = uses.entry(name).or_insert_with(|| FontUse::new(font));
                used.add(label);
                used.add(line);
                continue;
            }
            let Some(Annot::Text(note)) = &self.entries[key].current else {
                continue;
            };
            let font = self
                .fonts
                .get(&note.font)
                .ok_or_else(|| EditError::UnknownFont(note.font.clone()))?;
            uses.entry(&note.font)
                .or_insert_with(|| FontUse::new(font))
                .add(&note.text);
        }
        uses.into_iter()
            .map(|(name, used)| {
                let embedded = used.embed(update).map_err(EditError::Font)?;
                Ok((name.to_owned(), embedded))
            })
            .collect()
    }
}
