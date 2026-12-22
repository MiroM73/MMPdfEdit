//! A document is recovered from the start of its file and the record of its changes (#62): the
//! session read from those bytes is the one that was edited, page operations of #16 included.

use std::path::PathBuf;

use lopdf::Permissions;

use super::insert_tests::{holds, set_of, source, text_of};
use super::tests;
use super::tests::{document, look, note, saved, session, whole};
use super::*;
use crate::recovery;

/// A folder with the file of the document (`name`) and the folder of the records.
struct Place {
    dir: PathBuf,
}

impl Place {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("mmpdfedit-rec-int-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self { dir }
    }

    fn file(&self) -> PathBuf {
        self.dir.join("doc.pdf")
    }

    /// What the program keeps while `tail` is not saved, and what it makes of it at the next start.
    fn recovered(&self, prefix: usize, base: &[u8], tail: &[u8]) -> Vec<u8> {
        let header =
            recovery::Header::new(&self.file(), file_stamp(&self.file()), prefix, 0).unwrap();
        let records = self.dir.join("recovery");
        recovery::write(&records, "r.mmrec", &header, &base.to_vec().into(), tail).unwrap();
        recovery::bytes_of(&records.join("r.mmrec")).unwrap().1
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn texts(s: &EditSession) -> Vec<(usize, String)> {
    let mut found: Vec<_> = s
        .annotations()
        .into_iter()
        .filter_map(|l| match &l.annot {
            Annot::Text(t) => Some((t.page, t.text.clone())),
            _ => None,
        })
        .collect();
    found.sort();
    found
}

fn sizes(s: &EditSession) -> Vec<Option<(f32, f32)>> {
    (0..s.page_count()).map(|p| s.view_size(p)).collect()
}

/// Page operations of every kind and a comment, as a user would make them.
fn edited(base: &[u8], password: Option<&str>) -> EditSession {
    let other = saved(source(false));
    let set = set_of(&other, &[1]);
    let mut s = session(base, password);
    s.apply_pages(&PageOp::Rotate {
        pages: vec![0],
        quarters: 1,
    })
    .unwrap();
    s.apply_pages(&PageOp::Delete { pages: vec![3] }).unwrap();
    s.apply_pages(&PageOp::Move {
        pages: vec![0],
        to: 2,
    })
    .unwrap();
    s.apply_pages(&PageOp::Insert { set, at: 1 }).unwrap();
    s.apply_pages(&PageOp::Blank { at: 0 }).unwrap();
    s.apply(None, Some(note(2, "typed"))).unwrap();
    s
}

#[test]
fn every_page_operation_and_a_comment_come_back() {
    let place = Place::new("all");
    let base = saved(document(4, 0));
    std::fs::write(place.file(), &base).unwrap();
    let mut s = edited(&base, None);
    let tail = s.tail().unwrap().bytes;
    assert!(!tail.is_empty());
    let bytes = place.recovered(base.len(), &base, &tail);
    assert_eq!(bytes, whole(&mut s));
    let again = session(&bytes, None);
    assert_eq!(again.page_count(), s.page_count());
    assert_eq!(sizes(&again), sizes(&s));
    assert_eq!(texts(&again), texts(&s));
    assert_eq!(texts(&again).len(), 1);
    assert!(holds(&bytes, "UNIQUE-2"));
    if let Some(text) = text_of(&bytes, None, 2) {
        assert!(text.contains("UNIQUE-2"), "{text:?}");
    }
    if let Some(seen) = look(&bytes, None, 1) {
        assert_eq!(seen.pages, s.page_count());
    }
}

#[test]
fn a_recovered_document_can_be_changed_and_recovered_again() {
    let place = Place::new("twice");
    let base = saved(document(4, 0));
    std::fs::write(place.file(), &base).unwrap();
    let mut first = edited(&base, None);
    let tail = first.tail().unwrap().bytes;
    let restored = place.recovered(base.len(), &base, &tail);
    // The program opens the recovered bytes; the file on disk is still the old one.
    let mut second = session(&restored, None);
    second.apply(None, Some(note(0, "again"))).unwrap();
    second
        .apply_pages(&PageOp::Delete { pages: vec![1] })
        .unwrap();
    let tail = second.tail().unwrap().bytes;
    let bytes = place.recovered(base.len(), &second.base().read_all(0).unwrap(), &tail);
    assert_eq!(bytes, whole(&mut second));
    let third = session(&bytes, None);
    assert_eq!(third.page_count(), second.page_count());
    assert_eq!(third.page_count(), first.page_count() - 1);
    assert_eq!(texts(&third), texts(&second));
    assert_eq!(texts(&third).len(), 2);
}

#[test]
fn after_a_save_the_file_is_the_base_and_the_old_tail() {
    let place = Place::new("saved");
    let base = saved(document(4, 0));
    std::fs::write(place.file(), &base).unwrap();
    let mut s = edited(&base, None);
    // Save: the file is the base and the whole tail; the session goes on from the same base.
    let saved_bytes = whole(&mut s);
    std::fs::write(place.file(), &saved_bytes).unwrap();
    s.apply_pages(&PageOp::Delete { pages: vec![0] }).unwrap();
    s.apply(None, Some(note(0, "after the save"))).unwrap();
    let tail = s.tail().unwrap().bytes;
    let bytes = place.recovered(base.len(), &base, &tail);
    assert_eq!(bytes, whole(&mut s));
    let again = session(&bytes, None);
    assert_eq!(again.page_count(), s.page_count());
    assert_eq!(texts(&again), texts(&s));
    // Not the file as saved: that one has the first tail, which the second tail replaces.
    assert_ne!(bytes, saved_bytes);
}

#[test]
fn encrypted_files_are_recovered_with_their_password() {
    for aes256 in [false, true] {
        let place = Place::new(if aes256 { "aes256" } else { "rc4" });
        let base = tests::encrypted(aes256, "user", Permissions::all());
        std::fs::write(place.file(), &base).unwrap();
        let mut s = session(&base, Some("user"));
        s.apply_pages(&PageOp::Delete { pages: vec![0] }).unwrap();
        s.apply(None, Some(note(0, "secret text"))).unwrap();
        let tail = s.tail().unwrap().bytes;
        let bytes = place.recovered(base.len(), &base, &tail);
        // The record holds what the file holds: nothing readable that was typed.
        assert!(!holds(&bytes, "secret text"));
        assert_eq!(
            EditSession::load(bytes.clone(), None).map(|_| ()),
            Err(EditError::Encrypted)
        );
        let again = session(&bytes, Some("user"));
        assert_eq!(again.page_count(), 1);
        assert_eq!(texts(&again), texts(&s));
    }
}
