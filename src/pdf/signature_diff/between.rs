//! New objects nothing leads to (#212): the look of a field before it was filled in once more, a
//! comment that was deleted again. They change nothing, but an object that only *seems* unused is how
//! a forged page would get past the comparison. So one is left out only when the revision that wrote
//! it explains it: there the trailer led to it, and everything that revision had changed is allowed.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use lopdf::{Document, Object, ObjectId};

use super::super::field_lock::Restriction;
use super::super::signature;
use super::readers::{Update, orphans, plain_table};
use super::strict::Plain;
use super::table::Table;
use super::{Side, Usage, compare};

/// This many revisions are read and compared in any case, more until they were this much work together:
/// every value in an object counts as one, and so do `BYTES` of the file (the data of streams is only
/// copied). Counted and not timed, so that the answer is the same on every computer.
///
/// Measured in a release build (#215), for each save after the signature: 0.7 ms in a small file, 2 ms in
/// one of 3.5 MB of page content (15,000 units), 140 ms in one of 4.5 MB with 60,000 small objects
/// (440,000 units). So the bound is about 13 s of ordinary objects, on a thread of its own.
const FREE: usize = 8;
const MAX_WORK: usize = 40_000_000;
const BYTES: usize = 256;
/// How much of them is kept for the next signature; here 64 bytes count as one.
const MAX_HELD: usize = 1_000_000;

struct Read {
    doc: Document,
    usage: Usage,
    table: Table,
    /// The values in its objects.
    values: usize,
}

/// How many values the objects hold, one inside another; 64 characters of a text count as one more.
fn values(doc: &Document) -> usize {
    let mut open: Vec<&Object> = doc.objects.values().collect();
    let mut count = 0;
    while let Some(object) = open.pop() {
        count += 1;
        match object {
            Object::Array(items) => open.extend(items),
            Object::Dictionary(d) => open.extend(d.iter().map(|(_, value)| value)),
            Object::Stream(s) => open.extend(s.dict.iter().map(|(_, value)| value)),
            Object::String(text, _) | Object::Name(text) => count += text.len() / 64,
            _ => {}
        }
    }
    count
}

/// The revisions between the signed ones and the whole file, as far as they were needed.
#[derive(Default)]
pub struct Between {
    revisions: HashMap<usize, Arc<Read>>,
    held: usize,
    steps: usize,
    work: usize,
}

/// What a signature allows.
#[derive(Clone, Copy)]
pub struct Rules<'a> {
    pub lock: &'a Restriction,
    pub docmdp: Option<u8>,
}

impl Between {
    /// Those of the new, unused objects of `full` that no revision explains. The error: it cannot be
    /// told.
    pub fn unexplained(
        &mut self,
        (bytes, password): (&[u8], Option<&str>),
        (signed, full): (Side, Side),
        rules: Rules,
        update: &Update,
        whole: &Table,
    ) -> Plain<Vec<ObjectId>> {
        let mut left = Vec::new();
        let mut by_revision: BTreeMap<usize, Vec<ObjectId>> = BTreeMap::new();
        for id in orphans(signed, full, whole) {
            match update.revision_of(id) {
                Some(end) if end < bytes.len() => by_revision.entry(end).or_default().push(id),
                _ => left.push(id),
            }
        }
        // One that no revision explains is enough.
        if !left.is_empty() {
            return Ok(left);
        }
        for (end, ids) in by_revision {
            let read = self.revision(&bytes[..end], password)?;
            self.step(read.values)?;
            let there = Side {
                doc: &read.doc,
                usage: &read.usage,
            };
            let unused = orphans(signed, there, &read.table);
            let fine = compare(signed, there, rules.lock).all_allowed(rules.docmdp);
            left.extend(ids.into_iter().filter(|id| !fine || unused.contains(id)));
            if !left.is_empty() {
                break;
            }
        }
        Ok(left)
    }

    fn step(&mut self, work: usize) -> Plain {
        self.steps += 1;
        self.work += work;
        if self.steps > 2 * FREE && self.work > MAX_WORK {
            return Err("the file has too many revisions with unused objects");
        }
        Ok(())
    }

    fn revision(&mut self, bytes: &[u8], password: Option<&str>) -> Plain<Arc<Read>> {
        const UNREAD: &str = "a revision after the signature cannot be read";
        if let Some(read) = self.revisions.get(&bytes.len()) {
            return Ok(read.clone());
        }
        self.step(bytes.len() / BYTES)?;
        let loaded = signature::load(bytes, password).map_err(|_| UNREAD)?;
        if loaded.damaged || loaded.doc.is_encrypted() {
            return Err(UNREAD);
        }
        let doc = loaded.doc;
        let values = values(&doc);
        let table = plain_table(bytes, &doc)?;
        let tree = signature::field_tree(&doc);
        if tree.cut {
            return Err(UNREAD);
        }
        let usage = Usage::new(&doc, Arc::new(tree));
        let size = values + bytes.len() / 64;
        let read = Arc::new(Read {
            doc,
            usage,
            table,
            values,
        });
        if self.held + size > MAX_HELD {
            self.revisions.clear();
            self.held = 0;
        }
        self.held += size;
        self.revisions.insert(bytes.len(), read.clone());
        Ok(read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_work_ends() {
        let mut between = Between::default();
        // Some revisions are looked at in any case, however large.
        for _ in 0..2 * FREE {
            assert!(between.step(MAX_WORK).is_ok());
        }
        assert!(between.step(1).is_err());
        let mut between = Between::default();
        let steps = (0..).take_while(|_| between.step(MAX_WORK / 100).is_ok());
        assert_eq!(steps.count(), 100);
    }

    #[test]
    fn values_are_counted_but_not_the_data_of_streams() {
        let mut doc = Document::new();
        let count = |doc: &Document| values(doc);
        assert_eq!(count(&doc), 0);
        let list = Object::Array(vec![1.into(), Object::string_literal("a".repeat(200))]);
        doc.add_object(list);
        assert_eq!(count(&doc), 3 + 3);
        let data = vec![0; 100_000];
        doc.add_object(lopdf::Stream::new(lopdf::dictionary! { "A" => 1 }, data));
        assert!(count(&doc) <= 6 + 3);
    }
}
