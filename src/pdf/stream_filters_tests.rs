//! The filters of a stream in the forms a file writes them.

use std::borrow::Cow;
use std::collections::BTreeMap;

use lopdf::{Dictionary, Object, ObjectId, Stream, dictionary};

use super::*;

fn name(n: &str) -> Object {
    Object::Name(n.as_bytes().to_vec())
}

fn flate(data: &[u8]) -> Vec<u8> {
    let mut stream = Stream::new(Dictionary::new(), data.to_vec());
    stream.compress().unwrap();
    assert!(stream.dict.has(b"Filter"), "the data packs");
    stream.content
}

fn text() -> Vec<u8> {
    b"0 0 m 10 10 l S ".repeat(20)
}

fn detached_one(dict: Dictionary) -> Dictionary {
    let mut objects = BTreeMap::from([((1, 0), Object::Stream(Stream::new(dict, Vec::new())))]);
    detach(&mut objects);
    objects[&(1, 0)].as_stream().unwrap().dict.clone()
}

fn entry(dict: &Dictionary, key: &str) -> Option<Object> {
    dict.get(key.as_bytes()).ok().cloned()
}

#[test]
fn a_stream_without_crypt_keeps_its_entries() {
    let dict = dictionary! { "Filter" => vec![name("FlateDecode")], "DecodeParms" => Object::Null };
    let mut objects = BTreeMap::from([((1, 0), Object::Stream(Stream::new(dict, b"x".to_vec())))]);
    let before = objects.clone();
    detach(&mut objects);
    assert_eq!(objects, before);
}

#[test]
fn the_other_filters_and_their_parameters_stay_in_place() {
    let identity = dictionary! { "Name" => "Identity" };
    let predictor = dictionary! { "Predictor" => 12, "Columns" => 4 };
    let out = detached_one(dictionary! {
        "Filter" => vec![name("Crypt"), name("ASCIIHexDecode"), name("FlateDecode")],
        "DecodeParms" => vec![identity.clone().into(), Object::Null, predictor.clone().into()],
    });
    assert_eq!(
        entry(&out, "Filter"),
        Some(vec![name("ASCIIHexDecode"), name("FlateDecode")].into())
    );
    assert_eq!(
        entry(&out, "DecodeParms"),
        Some(vec![Object::Null, predictor.clone().into()].into())
    );
    // One filter left: a name and a dictionary.
    let out = detached_one(dictionary! {
        "Filter" => vec![name("FlateDecode"), name("Crypt")],
        "DecodeParms" => vec![predictor.clone().into()],
    });
    assert_eq!(entry(&out, "Filter"), Some(name("FlateDecode")));
    assert_eq!(entry(&out, "DecodeParms"), Some(predictor.into()));
    // Nothing left: no entries.
    let out = detached_one(dictionary! { "Filter" => "Crypt", "DecodeParms" => identity });
    assert!(
        out.is_empty() || (entry(&out, "Filter").is_none() && entry(&out, "DecodeParms").is_none())
    );
}

#[test]
fn a_dictionary_shared_by_several_filters_loses_only_what_names_the_protection() {
    let out = detached_one(dictionary! {
        "Filter" => vec![name("Crypt"), name("FlateDecode")],
        "DecodeParms" => dictionary! { "Name" => "StdCF", "Predictor" => 12 },
    });
    assert_eq!(entry(&out, "Filter"), Some(name("FlateDecode")));
    assert_eq!(
        entry(&out, "DecodeParms"),
        Some(dictionary! { "Predictor" => 12 }.into())
    );
}

#[test]
fn references_are_followed_and_written_inline() {
    let mut objects: BTreeMap<ObjectId, Object> = BTreeMap::from([
        ((2, 0), Object::Reference((3, 0))),
        (
            (3, 0),
            vec![Object::Reference((4, 0)), name("FlateDecode")].into(),
        ),
        ((4, 0), name("Crypt")),
        ((5, 0), vec![Object::Null, Object::Reference((6, 0))].into()),
        ((6, 0), dictionary! { "Predictor" => 2 }.into()),
        // A cycle: not a name, so it stays as it is written.
        ((7, 0), Object::Reference((7, 0))),
    ]);
    let stream = |dict| Object::Stream(Stream::new(dict, Vec::new()));
    objects.insert(
        (1, 0),
        stream(dictionary! { "Filter" => (2, 0), "DecodeParms" => (5, 0) }),
    );
    objects.insert((8, 0), stream(dictionary! { "Filter" => (7, 0) }));
    let by_reference = |objects: &BTreeMap<ObjectId, Object>| {
        let lookup = |id| objects.get(&id);
        objects
            .values()
            .any(|o| matches!(o, Object::Stream(s) if has_crypt_by_reference(&s.dict, &lookup)))
    };
    assert!(by_reference(&objects));
    detach(&mut objects);
    let dict = &objects[&(1, 0)].as_stream().unwrap().dict;
    assert_eq!(entry(dict, "Filter"), Some(name("FlateDecode")));
    assert_eq!(
        entry(dict, "DecodeParms"),
        Some(dictionary! { "Predictor" => 2 }.into())
    );
    let cycle = &objects[&(8, 0)].as_stream().unwrap().dict;
    assert_eq!(entry(cycle, "Filter"), Some(Object::Reference((7, 0))));
    assert!(!by_reference(&objects));
}

#[test]
fn only_what_lopdf_does_not_follow_counts_as_by_reference() {
    let check = |dict: Dictionary| {
        let other = name("Identity");
        has_crypt_by_reference(&dict, &|_| Some(&other))
    };
    assert!(!check(dictionary! { "Filter" => "Crypt" }));
    assert!(!check(dictionary! {
        "Filter" => vec![name("Crypt"), name("FlateDecode")],
        "DecodeParms" => vec![dictionary! { "Name" => "StdCF" }.into(), Object::Null],
    }));
    assert!(check(
        dictionary! { "Filter" => "Crypt", "DecodeParms" => (9, 0) }
    ));
    assert!(check(dictionary! {
        "Filter" => "Crypt",
        "DecodeParms" => dictionary! { "Name" => (9, 0) },
    }));
}

#[test]
fn a_cross_reference_type_is_dropped() {
    let out = detached_one(dictionary! { "Type" => "XRef", "Length" => 0 });
    assert_eq!(entry(&out, "Type"), None);
    let out = detached_one(dictionary! { "Type" => "XObject" });
    assert_eq!(entry(&out, "Type"), Some(name("XObject")));
}

#[test]
fn content_is_unpacked_within_the_limit() {
    let none = |_| None;
    let data = text();
    let packed = Stream::new(
        dictionary! { "Filter" => vec![name("Crypt"), name("FlateDecode")] },
        flate(&data),
    );
    assert_eq!(
        plain(&packed, &none, data.len()),
        Plain::Read(Cow::Owned(data.clone()))
    );
    assert_eq!(plain(&packed, &none, data.len() - 1), Plain::TooLarge);
    let bare = Stream::new(dictionary! { "Filter" => "Crypt" }, data.clone());
    assert_eq!(
        plain(&bare, &none, data.len()),
        Plain::Read(Cow::Borrowed(&data[..]))
    );
    assert_eq!(plain(&bare, &none, 10), Plain::TooLarge);
    let unknown = Stream::new(dictionary! { "Filter" => "DCTDecode" }, data.clone());
    assert_eq!(plain(&unknown, &none, data.len()), Plain::Unreadable);
    let unnamed = Stream::new(dictionary! { "Filter" => (9, 0) }, data.clone());
    assert_eq!(plain(&unnamed, &none, data.len()), Plain::Unreadable);
}
