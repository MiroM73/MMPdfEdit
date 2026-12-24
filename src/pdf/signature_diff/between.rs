//! New objects nothing leads to (#212): the look of a field before it was filled in once more, a
//! comment that was deleted again. They change nothing, but an object that only *seems* unused is how
//! a forged page would get past the comparison. So one is left out only when the revision that wrote
//! it explains it: there the trailer led to it, and everything that revision had changed is allowed.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use lopdf::{Document, ObjectId};

use super::super::field_lock::Restriction;
use super::super::signature;
use super::readers::{Update, orphans, plain_table};
use super::strict::Plain;
use super::table::Table;
use super::work::Work;
use super::{Side, Usage, compare_within};

/// How much of the revisions is kept for the next signature, in values, rows of tables and pieces of
/// 64 bytes.
const MAX_HELD: usize = 1_000_000;

struct Read {
    doc: Document,
    usage: Usage,
    table: Table,
}

/// The revisions between the signed ones and the whole file, as far as they were needed.
#[derive(Default)]
pub struct Between {
    revisions: HashMap<usize, Arc<Read>>,
    held: usize,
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
        (update, whole): (&Update, &Table),
        work: &mut Work,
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
            let read = self.revision(&bytes[..end], password, work)?;
            let there = Side {
                doc: &read.doc,
                usage: &read.usage,
            };
            // (Also when the revision was read for another signature.)
            work.spend(read.table.rows)?;
            let unused = orphans(signed, there, &read.table);
            let changes = compare_within(signed, there, rules.lock, work)?;
            let fine = changes.all_allowed(rules.docmdp);
            left.extend(ids.into_iter().filter(|id| !fine || unused.contains(id)));
            if !left.is_empty() {
                break;
            }
        }
        Ok(left)
    }

    fn revision(
        &mut self,
        bytes: &[u8],
        password: Option<&str>,
        work: &mut Work,
    ) -> Plain<Arc<Read>> {
        const UNREAD: &str = "a revision after the signature cannot be read";
        if let Some(read) = self.revisions.get(&bytes.len()) {
            return Ok(read.clone());
        }
        let paid = work.before_reading(bytes)?;
        let loaded = signature::load(bytes, password).map_err(|_| UNREAD)?;
        if loaded.damaged || loaded.doc.is_encrypted() {
            return Err(UNREAD);
        }
        let doc = loaded.doc;
        let values = work.was_read(paid, bytes, &doc)?;
        let table = plain_table(bytes, &doc)?;
        let tree = signature::field_tree(&doc);
        if tree.cut {
            return Err(UNREAD);
        }
        let usage = Usage::new(&doc, Arc::new(tree), work)?;
        let size = values + table.rows + bytes.len() / 64;
        let read = Arc::new(Read { doc, usage, table });
        if self.held + size > MAX_HELD {
            self.revisions.clear();
            self.held = 0;
        }
        self.held += size;
        self.revisions.insert(bytes.len(), read.clone());
        Ok(read)
    }
}
