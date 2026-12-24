//! Creating, changing and deleting form fields (#122). A field is an entry of the session like an
//! annotation, so undo, saving and recovery need nothing of their own. What is here: when it is
//! allowed, the rules about names and about the widgets of one field, and what the update writes
//! into the form (`/AcroForm`). The keys of one widget and one field are in `field_design.rs`.
//!
//! Fail closed: nothing is designed in a document that is signed or certified, has an XFA form or
//! a field tree that is not understood, and a field of the file only when the page and the tree
//! list it exactly once.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use lopdf::{Dictionary, Document, Object, ObjectId, dictionary};

use super::sigfield::{self, Holder, Owner, Work, failed};
use super::{AnnotKey, Applied, EditError, EditSession, Entry, FormLock};
use crate::pdf::annot::{Annot, Field, FieldKind};
use crate::pdf::edit_parse as parse;
use crate::pdf::field_design::{self, FormFont};
use crate::pdf::form::{self, OFF};
use crate::pdf::text::TextRect;

/// Field groups made in this session count from here; those of a file are object numbers.
const NEW_GROUP: u64 = 1 << 52;
/// The smallest side of a field, in points.
pub const MIN_FIELD: f32 = 4.0;
const MAX_NAME: usize = 200;

/// Whether the group of a field was made in this session.
pub(super) fn is_new_group(group: u64) -> bool {
    group & NEW_GROUP != 0
}

/// What the form of the file allows; read once, when the first field is designed.
pub(super) struct FormIndex {
    /// The widgets that may be changed.
    widgets: HashSet<ObjectId>,
    /// The full names in the tree with the object number of their node.
    names: Vec<(String, u64)>,
}

fn full_name(doc: &Document, node: &Dictionary) -> String {
    form::chain(doc, node)
        .iter()
        .rev()
        .filter_map(|n| parse::text(doc, n, b"T"))
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(".")
}

/// The field of an entry as it is now.
fn field_now(entry: &Entry) -> Option<&Field> {
    match entry.current.as_ref()? {
        Annot::Field(field) => Some(field),
        _ => None,
    }
}

fn field_before(entry: &Entry) -> Option<&Field> {
    match entry.original.as_ref()? {
        Annot::Field(field) => Some(field),
        _ => None,
    }
}

/// Whether two widgets of one field agree in what belongs to the field.
fn agree(a: &Field, b: &Field) -> bool {
    let kind = match (&a.kind, &b.kind) {
        (FieldKind::Check { .. }, FieldKind::Check { .. }) => true,
        (FieldKind::Radio { clear: x, .. }, FieldKind::Radio { clear: y, .. }) => x == y,
        (x, y) => x == y,
    };
    kind && a.name == b.name
        && a.required == b.required
        && a.default == b.default
        && a.design.read_only == b.design.read_only
        && a.design.tooltip == b.design.tooltip
}

impl EditSession {
    /// Whether the page of an entry is turned and cropped as when the entry was made.
    fn same_frame(&self, entry: &Entry) -> bool {
        self.state.turn_of(entry.page) == entry.turn
            && self.state.crop.get(&entry.page).copied() == entry.crop
    }

    /// The place of a field that a change of the UI names, as the entry keeps it (in the page as it
    /// was when the entry was made). On a page turned or cropped since then the place of a field is
    /// not changed. A value from a time when the page was turned otherwise (an undo) names the same
    /// place in other numbers: no move either.
    pub(super) fn settle_field(&self, entry: Option<&Entry>, now: &mut Field) {
        let Some(entry) = entry else {
            return;
        };
        let page = &self.pages[entry.page];
        let made = page.framed(entry.turn, entry.crop).geometry;
        let near = |a: TextRect, b: TextRect| {
            let pairs = [(a.x0, b.x0), (a.y0, b.y0), (a.x1, b.x1), (a.y1, b.y1)];
            pairs.iter().all(|(a, b)| (a - b).abs() < 0.01)
        };
        let Some(have) = field_now(entry) else {
            // A deleted field comes back (undo): it was seen on the page as it is shown.
            if !self.same_frame(entry) {
                let shown = self.shown_geometry(entry.page);
                now.rect = made.rect_to_view(shown.rect_to_user(now.rect));
            }
            if let Some(was) = field_before(entry).filter(|was| near(was.rect, now.rect)) {
                now.rect = was.rect;
            }
            return;
        };
        let user = made.rect_to_user(have.rect);
        // (Only where a page was turned at all: a move may end in just such a place.)
        let known = near(have.rect, now.rect)
            || (self.turned
                && [0, 90, 180, 270].iter().any(|&turn| {
                    let geometry = page.framed(turn, entry.crop).geometry;
                    near(geometry.rect_to_view(user), now.rect)
                }));
        if known || !self.same_frame(entry) {
            now.rect = have.rect;
        }
    }

    /// Whether a change creates, deletes or redesigns a field (and does not only fill it). It needs
    /// the permission to change the form.
    pub fn designs(&self, key: Option<AnnotKey>, after: Option<&Annot>) -> bool {
        let entry = key.and_then(|k| self.entries.get(&k));
        let current = entry.and_then(|e| e.current.as_ref());
        match (current, after) {
            (Some(Annot::Field(have)), Some(Annot::Field(now))) => {
                let mut now = now.clone();
                now.page = have.page;
                self.settle_field(entry, &mut now);
                !now.same_widget(have)
            }
            (Some(Annot::Field(_)), None) | (None, Some(Annot::Field(_))) => true,
            _ => false,
        }
    }

    fn form_index(&self) -> Result<&FormIndex, EditError> {
        self.form_index
            .get_or_init(|| self.read_form_index())
            .as_ref()
            .map_err(|lock| EditError::FormLocked(lock.clone()))
    }

    fn read_form_index(&self) -> Result<FormIndex, FormLock> {
        let doc = &self.doc;
        // (Read once for the session, and only when a field is designed.)
        let bytes = self.base.read_all(0).map_err(|_| FormLock::Damaged)?;
        let locked = |e: &Entry| field_before(e).is_some_and(|f| f.design.locked.is_some());
        if sigfield::signed(doc, &bytes) || self.entries.values().any(locked) {
            return Err(FormLock::Signed);
        }
        if form::acro_form(doc).is_some_and(|a| a.has(b"XFA")) {
            return Err(FormLock::Xfa);
        }
        // A form or a list of fields that is something else than it should be.
        let form = doc
            .catalog()
            .ok()
            .and_then(|c| parse::get(doc, c, b"AcroForm"));
        let fields = form::acro_form(doc).and_then(|a| parse::get(doc, a, b"Fields"));
        if form.is_some_and(|f| !f.is_null() && f.as_dict().is_err())
            || fields.is_some_and(|f| !f.is_null() && f.as_array().is_err())
        {
            return Err(FormLock::Damaged);
        }
        let held = sigfield::holders(doc).ok_or(FormLock::Damaged)?;
        let mut listed: HashMap<ObjectId, usize> = HashMap::new();
        for page in &self.pages[..self.base_pages] {
            for id in page.annots.iter().filter_map(|o| o.as_reference().ok()) {
                *listed.entry(id).or_default() += 1;
            }
        }
        let mut widgets = HashSet::new();
        let mut names = Vec::new();
        for (&id, &(times, holder)) in &held {
            let Ok(dict) = doc.get_dictionary(id) else {
                continue;
            };
            if dict.has(b"T") {
                names.push((full_name(doc, dict), u64::from(id.0)));
            }
            let expected = match dict.get(b"Parent") {
                Ok(parent) => parent.as_reference().ok().map(Holder::Kids),
                Err(_) => Some(Holder::Form),
            };
            if times == 1
                && listed.get(&id) == Some(&1)
                && Some(holder) == expected
                && !dict.has(b"Kids")
            {
                widgets.insert(id);
            }
        }
        Ok(FormIndex { widgets, names })
    }

    /// Whether the field `after` may take the place of `entry` (`None`: it is new). Gives a new
    /// field its group.
    pub(super) fn check_design(
        &self,
        entry: Option<&Entry>,
        key: AnnotKey,
        after: Option<&mut Field>,
    ) -> Result<(), EditError> {
        let index = self.form_index()?;
        let doc = &self.doc;
        // Only another place in the tab order of the page (#122): it is the order of `/Annots`,
        // so it does not depend on the tree of the fields or on the page being turned. The
        // form must not be signed (checked by `form_index`).
        if let (Some(have), Some(after)) = (entry.and_then(field_now), after.as_deref())
            && have.same_but_tab(after)
        {
            return Ok(());
        }
        if let Some(slot) = entry.and_then(|e| e.slot.as_ref()) {
            let known = slot.id.is_some_and(|id| index.widgets.contains(&id));
            // Export values that a node above gives to several fields cannot be kept in step.
            let chain = form::chain(doc, &slot.dict);
            let node = usize::from(form::parent_node(&slot.dict).is_some());
            let shared = chain
                .get(node)
                .is_some_and(|n| !n.has(b"Opt") && form::inherited(doc, &chain, b"Opt").is_some());
            if !known || shared {
                return Err(EditError::NotEditable);
            }
        }
        let Some(after) = after else {
            return Ok(());
        };
        let was = entry.and_then(field_before);
        // Back to what the file has, whatever that is (undo).
        if was == Some(&*after) {
            return Ok(());
        }
        let before = entry.and_then(field_now).or(was);
        // (A deleted field comes back also to a page that was turned since it was made.)
        if entry.is_some_and(|e| e.current.is_some() && !self.same_frame(e)) {
            return Err(EditError::NotEditable);
        }
        if before
            .is_some_and(|b| std::mem::discriminant(&b.kind) != std::mem::discriminant(&after.kind))
        {
            return Err(EditError::NotEditable);
        }
        // Only what changes has to be right: a file may have what a new field cannot.
        let (w, h) = (after.rect.x1 - after.rect.x0, after.rect.y1 - after.rect.y0);
        let size_ok = w.is_finite() && h.is_finite() && w >= MIN_FIELD && h >= MIN_FIELD;
        let same_size = before.is_some_and(|b| {
            (b.rect.x1 - b.rect.x0 - w).abs() < 0.01 && (b.rect.y1 - b.rect.y0 - h).abs() < 0.01
        });
        if !size_ok && !same_size {
            return Err(EditError::NotEditable);
        }
        if before.is_none_or(|b| b.name != after.name) {
            // The parts above the last one belong to other nodes.
            let above = entry
                .and_then(|e| e.slot.as_ref())
                .map_or(String::new(), |slot| {
                    let chain = form::chain(doc, &slot.dict);
                    let node = usize::from(form::parent_node(&slot.dict).is_some());
                    chain
                        .get(node)
                        .map_or(String::new(), |n| form::name_above(doc, n))
                });
            let part = after.name.strip_prefix(&above).unwrap_or_default();
            if part.trim().is_empty()
                || part.contains('.')
                || part.chars().any(char::is_control)
                || part.chars().count() > MAX_NAME
            {
                return Err(EditError::FieldName(after.name.clone()));
            }
        }
        if before.is_none_or(|b| b.kind != after.kind) {
            let sound = match &after.kind {
                FieldKind::Check { on } | FieldKind::Radio { on, .. } => {
                    !on.is_empty() && on != OFF && !on.chars().any(char::is_control)
                }
                FieldKind::Text { comb, max_len, .. } => !comb || max_len.is_some_and(|n| n > 0),
                _ => true,
            };
            if !sound {
                return Err(EditError::NotEditable);
            }
            // The export value goes with the name of the state.
            if let (
                Some(FieldKind::Check { on: old } | FieldKind::Radio { on: old, .. }),
                FieldKind::Check { on } | FieldKind::Radio { on, .. },
                Some(export),
            ) = (before.map(|b| &b.kind), &after.kind, &mut after.export)
                && old != on
            {
                export.clone_from(on);
            }
        }
        let design = &after.design;
        let old = before.map(|b| &b.design);
        let in_range = |n: f32| (0.0..=1000.0).contains(&n);
        let uri = match &design.action {
            field_design::ButtonAction::Uri(uri) => uri.is_ascii() && !uri.is_empty(),
            _ => true,
        };
        if (!in_range(design.size) && old.is_none_or(|o| o.size != design.size))
            || (!in_range(design.border_width)
                && old.is_none_or(|o| o.border_width != design.border_width))
            || (!uri && old.is_none_or(|o| o.action != design.action))
        {
            return Err(EditError::NotEditable);
        }
        // A value we cannot show would be gone from the page.
        if was.is_some_and(|w| w.design.foreign_value && !after.same_picture(w)) {
            return Err(EditError::NotEditable);
        }
        // The picture on a button would be lost.
        if let Some((slot, was)) = entry.and_then(|e| Some((e.slot.as_ref()?, field_before(e)?)))
            && matches!(after.kind, FieldKind::Button)
            && !after.same_picture(was)
            && field_design::has_icon(doc, &slot.dict)
        {
            return Err(EditError::NotEditable);
        }
        if entry.is_none() {
            after.group = NEW_GROUP | key;
            // A font of the file (a copy of a field) must be in the form's resources, or the `/DA`
            // would name nothing. A check box or radio button is always drawn with ZapfDingbats.
            if let FormFont::Other(name) = &after.design.font
                && !matches!(
                    after.kind,
                    FieldKind::Check { .. } | FieldKind::Radio { .. }
                )
                && !field_design::form_has_font(doc, name)
            {
                let design = Arc::make_mut(&mut after.design);
                design.font = FormFont::Helvetica;
                design.base_font = None;
            }
            if matches!(after.kind, FieldKind::Radio { .. })
                && let Some((sibling, field)) = self.live().find(|(_, f)| f.name == after.name)
                && matches!(field.kind, FieldKind::Radio { .. })
            {
                // The buttons of a group hang from a node; one that is the field itself has none.
                let joins = sibling.slot.as_ref().is_none_or(|s| {
                    s.id.is_some_and(|id| index.widgets.contains(&id))
                        && form::parent_node(&s.dict).is_some()
                });
                if !joins {
                    return Err(EditError::FieldName(after.name.clone()));
                }
                after.group = field.group;
            }
        }
        Ok(())
    }

    /// The fields on the pages that are shown.
    fn live(&self) -> impl Iterator<Item = (&Entry, &Field)> {
        self.entries
            .values()
            .filter(|e| self.view_of(e.page).is_some())
            .filter_map(|e| Some((e, field_now(e)?)))
    }

    /// The rules about several fields, checked when all changes of one step are made: the names
    /// are unique and the widgets of one field agree.
    pub(super) fn check_groups(&self, applied: &[Applied]) -> Result<(), EditError> {
        let index = self.form_index()?;
        let touched: BTreeSet<u64> = applied
            .iter()
            .filter_map(|a| Some(field_now(self.entries.get(&a.key)?)?.group))
            .collect();
        // The fields that have another name than before this step.
        let renamed: HashSet<u64> = applied
            .iter()
            .filter_map(|a| {
                let now = field_now(self.entries.get(&a.key)?)?;
                let same = matches!(&a.before, Some(Annot::Field(was)) if was.name == now.name);
                (!same).then_some(now.group)
            })
            .collect();
        // The nodes that entries stand for: their names are those of the entries.
        let ours: HashSet<u64> = self
            .entries
            .values()
            .filter_map(|e| Some(field_before(e)?.group))
            .collect();
        for group in touched {
            let members: Vec<(&Entry, &Field)> =
                self.live().filter(|(_, f)| f.group == group).collect();
            let Some((_, first)) = members.first() else {
                continue;
            };
            if members.iter().any(|(_, f)| !agree(first, f)) {
                return Err(EditError::NotEditable);
            }
            let mut states = HashSet::new();
            let repeated = members.iter().any(|(_, f)| match &f.kind {
                FieldKind::Radio { on, .. } => !states.insert(on),
                _ => false,
            });
            // (Two buttons of a file may share a state on purpose.)
            if repeated && members.iter().any(|(e, _)| e.original.is_none()) {
                return Err(EditError::NotEditable);
            }
            // Only one new button of a group can be on.
            let on = members.iter().filter(|(_, f)| f.checked).count();
            if matches!(first.kind, FieldKind::Radio { .. })
                && on > 1
                && members
                    .iter()
                    .any(|(e, f)| e.original.is_none() && f.checked)
            {
                return Err(EditError::NotEditable);
            }
            if !renamed.contains(&group) {
                continue;
            }
            let name = &first.name;
            let inside = format!("{name}.");
            let taken = |other: &str| other == name || other.starts_with(&inside);
            // Fields that have the same name in the file may have it again (undo).
            let of_file = |e: &Entry, f: &Field| field_before(e).is_some_and(|b| b.name == f.name);
            let ours_of_file = members.iter().all(|(e, f)| of_file(e, f));
            let by_field = self.entries.values().any(|e| {
                field_now(e).is_some_and(|f| {
                    f.group != group && taken(&f.name) && !(ours_of_file && of_file(e, f))
                })
            });
            let by_node = !ours_of_file
                && index
                    .names
                    .iter()
                    .any(|(other, id)| !ours.contains(id) && taken(other));
            if by_field || by_node {
                return Err(EditError::FieldName(name.clone()));
            }
        }
        Ok(())
    }

    /// The node every group of radio buttons hangs from that gets a new button.
    pub(super) fn group_nodes(
        &self,
        update: &mut Document,
        written: &[AnnotKey],
    ) -> BTreeMap<u64, ObjectId> {
        let mut nodes = BTreeMap::new();
        for key in written {
            let entry = &self.entries[key];
            let Some(field) = field_now(entry) else {
                continue;
            };
            if entry.slot.is_some()
                || !matches!(field.kind, FieldKind::Radio { .. })
                || nodes.contains_key(&field.group)
            {
                continue;
            }
            let of_file = self
                .entries
                .values()
                .filter(|e| field_before(e).is_some_and(|f| f.group == field.group))
                .find_map(|e| form::parent_node(&e.slot.as_ref()?.dict));
            let id = of_file.unwrap_or_else(|| update.new_object_id());
            nodes.insert(field.group, id);
        }
        nodes
    }

    /// Writes what the new and changed fields need in the form: the `/AcroForm` when there is none,
    /// the new fields in `/Fields`, the fonts their `/DA` names. Reads what `update` has already.
    pub(super) fn write_form(
        &self,
        update: &mut Document,
        written: &[AnnotKey],
        ids: &BTreeMap<AnnotKey, ObjectId>,
        groups: &BTreeMap<u64, ObjectId>,
    ) -> Result<(), EditError> {
        let mut roots: Vec<ObjectId> = Vec::new();
        let mut fonts: BTreeSet<(&str, &str)> = BTreeSet::new();
        for key in written {
            let entry = &self.entries[key];
            let Some(field) = field_now(entry) else {
                continue;
            };
            if field_before(entry).is_some_and(|was| was.design == field.design) {
                continue;
            }
            match &field.kind {
                FieldKind::Check { .. } | FieldKind::Radio { .. } => {
                    fonts.insert(("ZaDb", "ZapfDingbats"));
                }
                _ => {
                    let name = field.design.font.resource();
                    fonts.extend(FormFont::STANDARD.iter().filter(|(n, _)| *n == name));
                }
            }
            if entry.slot.is_none() {
                let root = groups.get(&field.group).copied().unwrap_or(ids[key]);
                // A group of the file is in the tree already.
                if is_new_group(field.group) && !roots.contains(&root) {
                    roots.push(root);
                }
            }
        }
        if fonts.is_empty() && roots.is_empty() {
            return Ok(());
        }
        fonts.insert(FormFont::STANDARD[0]);
        let prev = &self.doc;
        let root = prev
            .trailer
            .get(b"Root")
            .ok()
            .and_then(|r| r.as_reference().ok())
            .ok_or_else(|| failed("no catalog"))?;
        let mut work = Work { prev, update };
        let nothing = |work: &Work<'_>, value: Option<Object>| match value {
            // A reference to nothing is no value.
            Some(Object::Reference(id))
                if work
                    .target(id)
                    .and_then(|id| work.peek(id))
                    .is_none_or(Object::is_null) =>
            {
                None
            }
            Some(Object::Null) => None,
            value => value,
        };
        let place = work
            .peek(root)
            .and_then(|c| c.as_dict().ok())
            .ok_or_else(|| failed("no catalog"))?
            .get(b"AcroForm")
            .ok()
            .cloned();
        let place = nothing(&work, place);
        let owner = match place {
            Some(Object::Reference(id)) if work.dict(Owner::Object(id)).is_some() => {
                Owner::Object(id)
            }
            Some(Object::Dictionary(_)) => Owner::InCatalog(root),
            None => {
                let id = work.update.add_object(dictionary! {
                    "Fields" => Vec::<Object>::new(),
                });
                work.load(root)
                    .and_then(|c| c.as_dict_mut().ok())
                    .ok_or_else(|| failed("no catalog"))?
                    .set("AcroForm", id);
                Owner::Object(id)
            }
            Some(_) => return Err(failed("no /AcroForm")),
        };
        // The new fields go to the end of the list.
        let list = work
            .dict(owner)
            .ok_or_else(|| failed("no /AcroForm"))?
            .get(b"Fields")
            .ok()
            .cloned();
        let list = nothing(&work, list);
        let added = roots.iter().map(|&id| Object::Reference(id));
        match list {
            Some(Object::Reference(id)) => work
                .load(id)
                .and_then(|o| o.as_array_mut().ok())
                .ok_or_else(|| failed("/Fields"))?
                .extend(added),
            list => {
                let mut list = match list {
                    Some(Object::Array(list)) => list,
                    _ => Vec::new(),
                };
                list.extend(added);
                work.dict_mut(owner)
                    .ok_or_else(|| failed("no /AcroForm"))?
                    .set("Fields", list);
            }
        }
        // `/DR` and its `/Font` may be objects of their own that others share: they become direct
        // copies, what they name stays.
        let copy = |work: &Work<'_>, value: Option<&Object>| -> Dictionary {
            let value = match value {
                Some(Object::Reference(id)) => work.peek(*id),
                other => other,
            };
            value
                .and_then(|o| o.as_dict().ok())
                .cloned()
                .unwrap_or_default()
        };
        let mut resources = copy(&work, work.dict(owner).and_then(|a| a.get(b"DR").ok()));
        let mut named = copy(&work, resources.get(b"Font").ok());
        for (name, base) in fonts {
            if named.has(name.as_bytes()) {
                continue;
            }
            let mut font = dictionary! {
                "Type" => "Font", "Subtype" => "Type1", "BaseFont" => base, "Name" => name,
            };
            if name != "ZaDb" {
                font.set("Encoding", "WinAnsiEncoding");
            }
            named.set(name, work.update.add_object(font));
        }
        resources.set("Font", named);
        let acro = work.dict_mut(owner).ok_or_else(|| failed("no /AcroForm"))?;
        acro.set("DR", resources);
        if !acro.has(b"DA") {
            acro.set("DA", Object::string_literal("/Helv 0 Tf 0 g"));
        }
        Ok(())
    }

    /// Before widgets of buttons are taken out of their field: the export values in `/Opt` go by
    /// the place of the widget in `/Kids`, so theirs go too, and the field is off when the widget
    /// that was on goes.
    pub(super) fn drop_button_values(&self, update: &mut Document) -> Result<(), EditError> {
        let prev = &self.doc;
        let mut work = Work { prev, update };
        type Gone = (u64, Vec<ObjectId>, Vec<Vec<u8>>);
        let mut by_node: BTreeMap<ObjectId, Gone> = BTreeMap::new();
        for entry in self.entries.values().filter(|e| e.current.is_none()) {
            let (Some(field), Some(slot)) = (field_before(entry), &entry.slot) else {
                continue;
            };
            if let (FieldKind::Check { .. } | FieldKind::Radio { .. }, Some(node), Some(id)) =
                (&field.kind, form::parent_node(&slot.dict), slot.id)
            {
                let gone = by_node
                    .entry(node)
                    .or_insert((field.group, Vec::new(), Vec::new()));
                gone.1.push(id);
                if let FieldKind::Check { on } | FieldKind::Radio { on, .. } = &field.kind {
                    gone.2.push(on.clone().into_bytes());
                }
            }
        }
        for (id, (group, gone, states)) in by_node {
            let follow = |object: Option<&Object>| -> Vec<Object> {
                let object = match object {
                    Some(Object::Reference(id)) => work.peek(*id),
                    other => other,
                };
                object
                    .and_then(|o| o.as_array().ok())
                    .cloned()
                    .unwrap_or_default()
            };
            let node = work
                .dict(Owner::Object(id))
                .ok_or_else(|| failed("/Parent"))?;
            let kids = follow(node.get(b"Kids").ok());
            let options = follow(node.get(b"Opt").ok());
            let left: Vec<Object> = options
                .iter()
                .enumerate()
                .filter(|(at, _)| {
                    !kids
                        .get(*at)
                        .and_then(|k| k.as_reference().ok())
                        .is_some_and(|k| gone.contains(&k))
                })
                .map(|(_, option)| option.clone())
                .collect();
            let state = self.group_state(group);
            let node = work
                .dict_mut(Owner::Object(id))
                .ok_or_else(|| failed("/Parent"))?;
            if !options.is_empty() {
                node.set("Opt", left);
            }
            // (Another button may be on that the program does not list: a hidden one.)
            let named = node.get(b"V").and_then(Object::as_name).ok();
            if named.is_some_and(|v| states.iter().any(|s| s == v)) {
                node.set("V", state);
            }
        }
        Ok(())
    }
}
