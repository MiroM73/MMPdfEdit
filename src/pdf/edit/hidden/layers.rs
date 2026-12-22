//! Which layers a viewer hides on the screen (#184): the state of every optional content group by the
//! default configuration, and what a membership (`/OCMD`) makes of it.
//!
//! What readers decide in different ways is [`Sight::Unsure`], never a guess: the removal is refused
//! when content depends on it.

use std::collections::{BTreeSet, HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId};

use crate::pdf::edit_parse::{get, resolve};

/// How deep an expression of visibility (`/VE`) may be, and how many parts one may have.
const MAX_DEPTH: usize = 32;
const MAX_PARTS: usize = 10_000;

/// Whether content is seen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sight {
    Shown,
    Hidden,
    /// It cannot be told, or not every program tells the same.
    Unsure,
}

impl From<Option<bool>> for Sight {
    fn from(shown: Option<bool>) -> Self {
        match shown {
            Some(true) => Sight::Shown,
            Some(false) => Sight::Hidden,
            None => Sight::Unsure,
        }
    }
}

struct Group {
    /// On or off by the configuration; `None`: not certain.
    on: Option<bool>,
    /// It is made for another purpose than viewing: its content is always shown.
    aside: bool,
}

/// The layers of a document.
pub struct Layers {
    groups: HashMap<ObjectId, Group>,
    /// Named by the lists of the configuration as off, whether they are groups or not.
    off: HashSet<ObjectId>,
    /// What is in no list is off, or nobody knows.
    base_on: bool,
}

/// The groups in a list of the configuration. `None`: it is there and is no list.
fn listed(doc: &Document, dict: &Dictionary, key: &[u8]) -> Option<HashSet<ObjectId>> {
    match get(doc, dict, key) {
        None => Some(HashSet::new()),
        Some(Object::Array(list)) => Some(references(list)),
        Some(_) => None,
    }
}

fn references(list: &[Object]) -> HashSet<ObjectId> {
    list.iter().filter_map(|o| o.as_reference().ok()).collect()
}

/// What a group or a configuration is for. Without an entry: viewing.
fn is_for_view(doc: &Document, dict: &Dictionary) -> bool {
    let is = |o: &Object| matches!(o.as_name(), Ok(b"View" | b"All"));
    match get(doc, dict, b"Intent") {
        None => true,
        Some(Object::Array(list)) => list.iter().filter_map(|o| resolve(doc, o)).any(is),
        Some(other) => is(other),
    }
}

/// The properties of the layers of a document, when it has any.
pub fn properties(doc: &Document) -> Option<&Dictionary> {
    get(doc, doc.catalog().ok()?, b"OCProperties")?
        .as_dict()
        .ok()
}

impl Layers {
    /// `None`: the document has no layers, so everything is shown whatever the pages say.
    pub fn read(doc: &Document) -> Option<Self> {
        let all = properties(doc)?;
        let ids = get(doc, all, b"OCGs").and_then(|o| o.as_array().ok());
        let ids = ids.map(|list| references(list)).unwrap_or_default();
        let config = get(doc, all, b"D").and_then(|o| o.as_dict().ok());
        let base = config.and_then(|config| match get(doc, config, b"BaseState") {
            None => Some(true),
            Some(state) => match state.as_name().ok()? {
                b"ON" | b"Unchanged" => Some(true),
                b"OFF" => Some(false),
                _ => None,
            },
        });
        let lists = config.and_then(|c| Some((listed(doc, c, b"ON")?, listed(doc, c, b"OFF")?)));
        // A configuration for another purpose decides nothing about viewing.
        let certain = config.is_some_and(|c| is_for_view(doc, c));
        let usage = config.map(|c| automatic(doc, c)).unwrap_or_default();
        let groups = ids
            .iter()
            .map(|&id| {
                let dict = doc.get_dictionary(id).ok();
                let mut on = lists.as_ref().and_then(|(on, off)| {
                    if off.contains(&id) {
                        Some(false)
                    } else if on.contains(&id) {
                        Some(true)
                    } else {
                        base
                    }
                });
                match (&usage, dict.map(|d| view_state(doc, d))) {
                    (Some(usage), Some(Some(state))) if usage.contains(&id) => on = state,
                    // Nobody can read which groups it is about, and this one has something to say.
                    (None, Some(Some(state))) if state != on => on = None,
                    _ => {}
                }
                // PDFium, which draws the pages here and in some browsers, goes another way. What it
                // hides must not be told to be nothing, and what it shows must not go unseen.
                if dict.is_some_and(|d| as_pdfium(doc, all, id, d) != on) {
                    on = None;
                }
                let aside = dict.is_some_and(|d| !is_for_view(doc, d));
                (
                    id,
                    Group {
                        on: on.filter(|_| certain),
                        aside,
                    },
                )
            })
            .collect();
        Some(Layers {
            groups,
            off: lists.map(|(_, off)| off).unwrap_or_default(),
            base_on: certain && base == Some(true),
        })
    }

    pub fn is_group(&self, id: ObjectId) -> bool {
        self.groups.contains_key(&id)
    }

    /// The groups a viewer has switched off.
    pub fn hidden_groups(&self) -> impl Iterator<Item = ObjectId> + '_ {
        let hidden = self.groups.iter();
        let hidden = hidden.filter(|(_, group)| !group.aside && group.on == Some(false));
        hidden.map(|(&id, _)| id)
    }

    /// Whether content that belongs to `value` (`/OC`, an entry of `/Properties`) is seen.
    pub fn sight(&self, doc: &Document, value: &Object) -> Sight {
        let id = value.as_reference().ok();
        let dict = match resolve(doc, value) {
            None | Some(Object::Null) => return Sight::Shown,
            Some(Object::Dictionary(dict)) => dict,
            Some(_) => return Sight::Unsure,
        };
        if let Some(group) = id.and_then(|id| self.groups.get(&id)) {
            return if group.aside {
                Sight::Shown
            } else {
                group.on.into()
            };
        }
        let kind = get(doc, dict, b"Type").and_then(|o| o.as_name().ok());
        if kind == Some(b"OCMD") {
            return self.membership(doc, dict).into();
        }
        let odd = dict.has(b"OCGs") || dict.has(b"VE");
        // A group the document does not list has no state, so it is shown – unless a list says
        // that it is off all the same.
        let named_off = id.is_some_and(|id| self.off.contains(&id));
        if odd || named_off || !self.base_on {
            Sight::Unsure
        } else {
            Sight::Shown
        }
    }

    /// The state of a group in a membership.
    fn state(&self, doc: &Document, value: &Object) -> Option<bool> {
        match value
            .as_reference()
            .ok()
            .and_then(|id| self.groups.get(&id))
        {
            // To take it for on, or as if it were not there: programs differ.
            Some(group) if group.aside => None,
            Some(group) => group.on,
            None => {
                let dict = resolve(doc, value)?.as_dict().ok()?;
                let kind = get(doc, dict, b"Type").and_then(|o| o.as_name().ok());
                let known = kind == Some(b"OCG") && self.sight(doc, value) == Sight::Shown;
                known.then_some(true)
            }
        }
    }

    fn membership(&self, doc: &Document, dict: &Dictionary) -> Option<bool> {
        if let Some(expression) = get(doc, dict, b"VE") {
            let list = expression.as_array().ok()?;
            return self.expression(doc, list, 0, &mut { MAX_PARTS });
        }
        let policy = match get(doc, dict, b"P") {
            None => &b"AnyOn"[..],
            Some(name) => name.as_name().ok()?,
        };
        let states: Vec<Option<bool>> = match get(doc, dict, b"OCGs") {
            None => return Some(true),
            Some(Object::Array(list)) => list
                .iter()
                // Groups that are not there do not count.
                .filter(|o| !matches!(resolve(doc, o), None | Some(Object::Null)))
                .map(|o| self.state(doc, o))
                .collect(),
            Some(_) => {
                // For a single group written without a list some programs do not look at the
                // policy.
                if !matches!(policy, b"AnyOn" | b"AllOn") {
                    return None;
                }
                vec![self.state(doc, dict.get(b"OCGs").ok()?)]
            }
        };
        if states.is_empty() {
            return Some(true);
        }
        let not = |states: Vec<Option<bool>>| states.into_iter().map(|s| s.map(|s| !s)).collect();
        match policy {
            b"AnyOn" => any(states),
            b"AllOn" => all(states),
            b"AnyOff" => any(not(states)),
            b"AllOff" => all(not(states)),
            _ => None,
        }
    }

    fn expression(
        &self,
        doc: &Document,
        list: &[Object],
        depth: usize,
        left: &mut usize,
    ) -> Option<bool> {
        if depth > MAX_DEPTH {
            return None;
        }
        let (operator, operands) = list.split_first()?;
        let operator = resolve(doc, operator)?.as_name().ok()?;
        let mut states = Vec::new();
        for operand in operands {
            *left = left.checked_sub(1)?;
            states.push(match resolve(doc, operand) {
                Some(Object::Array(list)) => self.expression(doc, list, depth + 1, left),
                Some(Object::Dictionary(_)) => self.state(doc, operand),
                _ => None,
            });
        }
        match operator {
            b"Not" if states.len() == 1 => states[0].map(|s| !s),
            b"And" if !states.is_empty() => all(states),
            b"Or" if !states.is_empty() => any(states),
            _ => None,
        }
    }

    /// What is to blame when `value` hides something: the groups that are off, or the membership
    /// itself when it hides because groups are on.
    pub fn causes(&self, doc: &Document, value: &Object, into: &mut BTreeSet<ObjectId>) {
        let id = value.as_reference().ok();
        if let Some(id) = id.filter(|id| self.is_group(*id)) {
            into.insert(id);
            return;
        }
        let mut found = HashSet::new();
        if let Some(Object::Dictionary(dict)) = resolve(doc, value) {
            for key in [&b"OCGs"[..], b"VE"] {
                if let Ok(value) = dict.get(key) {
                    named(doc, value, 0, &mut { MAX_PARTS }, &mut found);
                }
            }
        }
        let hidden: HashSet<ObjectId> = self.hidden_groups().collect();
        into.extend(found.intersection(&hidden));
        if found.is_disjoint(&hidden) {
            into.insert(id.unwrap_or((0, 0)));
        }
    }
}

fn named(
    doc: &Document,
    value: &Object,
    depth: usize,
    left: &mut usize,
    into: &mut HashSet<ObjectId>,
) {
    if depth > MAX_DEPTH || *left == 0 {
        return;
    }
    *left -= 1;
    match resolve(doc, value) {
        Some(Object::Array(list)) => {
            for item in list {
                named(doc, item, depth + 1, left, into);
            }
        }
        Some(Object::Dictionary(_)) => into.extend(value.as_reference().ok()),
        _ => {}
    }
}

fn any(states: Vec<Option<bool>>) -> Option<bool> {
    if states.contains(&Some(true)) {
        return Some(true);
    }
    (!states.contains(&None)).then_some(false)
}

fn all(states: Vec<Option<bool>>) -> Option<bool> {
    if states.contains(&Some(false)) {
        return Some(false);
    }
    (!states.contains(&None)).then_some(true)
}

/// The groups that take their state from what they are used for when the document is viewed.
/// `None`: the entry cannot be read.
fn automatic(doc: &Document, config: &Dictionary) -> Option<HashSet<ObjectId>> {
    let Some(list) = get(doc, config, b"AS") else {
        return Some(HashSet::new());
    };
    let mut found = HashSet::new();
    for entry in list.as_array().ok()? {
        let entry = resolve(doc, entry)?.as_dict().ok()?;
        if get(doc, entry, b"Event")?.as_name().ok()? != b"View" {
            continue;
        }
        let categories = get(doc, entry, b"Category")?.as_array().ok()?;
        let categories = categories.iter().filter_map(|o| resolve(doc, o));
        if categories
            .filter_map(|o| o.as_name().ok())
            .any(|n| n == b"View")
        {
            found.extend(references(get(doc, entry, b"OCGs")?.as_array().ok()?));
        }
    }
    Some(found)
}

/// The state of a group as PDFium has it: the viewing state of the group itself counts without
/// `/AS`, and a configuration of `/Configs` made for viewing before the default one.
fn as_pdfium(doc: &Document, all: &Dictionary, id: ObjectId, group: &Dictionary) -> Option<bool> {
    if let Some(state) = view_state(doc, group) {
        return state;
    }
    let configs = get(doc, all, b"Configs").and_then(|o| o.as_array().ok());
    let configs = configs.into_iter().flatten();
    let mut configs = configs.filter_map(|o| resolve(doc, o)?.as_dict().ok());
    let config = configs.find(|c| c.has(b"Intent") && is_for_view(doc, c));
    let config = config.or_else(|| get(doc, all, b"D")?.as_dict().ok())?;
    if listed(doc, config, b"OFF")?.contains(&id) {
        return Some(false);
    }
    if listed(doc, config, b"ON")?.contains(&id) {
        return Some(true);
    }
    let base = get(doc, config, b"BaseState").and_then(|o| o.as_name().ok());
    Some(base != Some(b"OFF"))
}

/// `/Usage /View /ViewState` of a group; the inner `None`: it is no state.
fn view_state(doc: &Document, group: &Dictionary) -> Option<Option<bool>> {
    let usage = get(doc, group, b"Usage")?.as_dict().ok()?;
    let view = get(doc, usage, b"View")?.as_dict().ok()?;
    let state = get(doc, view, b"ViewState")?;
    Some(match state.as_name() {
        Ok(b"ON") => Some(true),
        Ok(b"OFF") => Some(false),
        _ => None,
    })
}
