//! Tests of what a signature locks (#188): every way a rule can be written, and every way it can fail
//! to be understood.

use lopdf::{Dictionary, Document, Object, ObjectId, dictionary};

use super::*;

fn s(text: &str) -> Object {
    Object::string_literal(text)
}

fn utf16(text: &str) -> Object {
    let mut bytes = vec![0xFE, 0xFF];
    text.encode_utf16()
        .for_each(|u| bytes.extend(u.to_be_bytes()));
    Object::String(bytes, lopdf::StringFormat::Hexadecimal)
}

fn lock(action: &str, names: Vec<Object>) -> Dictionary {
    dictionary! { "Type" => "SigFieldLock", "Action" => action, "Fields" => names }
}

/// A form being built: top level fields are listed when the document is asked for.
struct Form {
    doc: Document,
    top: Vec<Object>,
}

impl Form {
    fn new() -> Self {
        Self {
            doc: Document::new(),
            top: Vec::new(),
        }
    }

    fn node(&mut self, name: Object, parent: Option<ObjectId>) -> ObjectId {
        let id = self.doc.add_object(dictionary! { "T" => name });
        match parent {
            None => self.top.push(id.into()),
            Some(parent) => {
                self.set(id, "Parent", parent);
                let node = self.doc.get_dictionary_mut(parent).unwrap();
                let mut kids = node
                    .get(b"Kids")
                    .map_or(Vec::new(), |k| k.as_array().unwrap().clone());
                kids.push(id.into());
                node.set("Kids", kids);
            }
        }
        id
    }

    fn set(&mut self, id: ObjectId, key: &str, value: impl Into<Object>) {
        self.doc.get_dictionary_mut(id).unwrap().set(key, value);
    }

    /// A signed signature field with this signature dictionary.
    fn signed(&mut self, name: &str, mut value: Dictionary) -> ObjectId {
        value.set("Type", "Sig");
        let value = self.doc.add_object(value);
        let id = self.node(s(name), None);
        self.set(id, "FT", "Sig");
        self.set(id, "V", value);
        id
    }

    fn done(mut self) -> Document {
        let form = dictionary! { "Fields" => self.top };
        let root = self
            .doc
            .add_object(dictionary! { "Type" => "Catalog", "AcroForm" => form });
        self.doc.trailer.set("Root", root);
        self.doc
    }

    fn locks(self) -> DocumentLocks {
        DocumentLocks::read(&self.done())
    }
}

fn blocked(locks: &DocumentLocks, id: ObjectId) -> Option<Blocked> {
    locks.field(Some(id), &Dictionary::new())
}

fn by_signature(field: &str) -> Option<Blocked> {
    Some(Blocked::Field {
        field: field.into(),
        by: "S".into(),
    })
}

/// A form with the fields `a`, `a.x`, `a.x.y`, `b` and a signature `S` with this `/Lock`.
fn with_lock(lock: impl Into<Object>) -> (DocumentLocks, [ObjectId; 4]) {
    let mut f = Form::new();
    let a = f.node(s("a"), None);
    let x = f.node(s("x"), Some(a));
    let y = f.node(s("y"), Some(x));
    let b = f.node(s("b"), None);
    let sig = f.signed("S", Dictionary::new());
    f.set(sig, "Lock", lock);
    (f.locks(), [a, x, y, b])
}

#[test]
fn the_actions_lock_what_they_name() {
    let names = ["a", "a.x", "a.x.y", "b"];
    let check = |lock: Dictionary, expected: [bool; 4]| {
        let (locks, ids) = with_lock(lock.clone());
        for ((id, name), locked) in ids.into_iter().zip(names).zip(expected) {
            let found = blocked(&locks, id);
            let wanted = locked.then(|| by_signature(name)).flatten();
            assert_eq!(found, wanted, "{name} {lock:?}");
        }
    };
    check(lock("All", vec![]), [true; 4]);
    check(lock("Include", vec![s("a")]), [true, true, true, false]);
    // The value of `a` and `a.x` is inherited by `a.x.y`.
    check(lock("Include", vec![s("a.x.y")]), [true, true, true, false]);
    check(lock("Include", vec![s("b")]), [false, false, false, true]);
    check(lock("Include", vec![]), [false; 4]);
    check(lock("Exclude", vec![s("b")]), [true, true, true, false]);
    // A named field is free with everything below it, one below a locked field alone.
    check(lock("Exclude", vec![s("a")]), [false, false, false, true]);
    check(lock("Exclude", vec![s("a.x")]), [true, false, false, true]);
    // A name that only starts like it.
    check(lock("Include", vec![s("a.")]), [false; 4]);
}

#[test]
fn names_are_compared_as_text_whatever_their_encoding() {
    for (field, listed) in [
        (utf16("Čiastka"), utf16("Čiastka")),
        (s("total"), utf16("total")),
        (utf16("total"), s("total")),
        // PDFDocEncoding and UTF-8 with a byte order mark (PDF 2.0).
        (
            Object::string_literal(b"\xE9t\xE9".to_vec()),
            Object::string_literal(b"\xEF\xBB\xBF\xC3\xA9t\xC3\xA9".to_vec()),
        ),
    ] {
        let mut f = Form::new();
        let id = f.node(field, None);
        let other = f.node(s("other"), None);
        let sig = f.signed("S", Dictionary::new());
        f.set(sig, "Lock", lock("Include", vec![listed]));
        let locks = f.locks();
        assert!(matches!(blocked(&locks, id), Some(Blocked::Field { .. })));
        assert_eq!(blocked(&locks, other), None);
    }
}

#[test]
fn a_rule_that_is_not_understood_locks_everything() {
    let unclear: Vec<(&str, Object)> = vec![
        ("no action", dictionary! { "Fields" => vec![s("b")] }.into()),
        ("empty", Dictionary::new().into()),
        ("unknown action", lock("Some", vec![s("b")]).into()),
        (
            "an action that is a string",
            dictionary! { "Action" => s("Include"), "Fields" => vec![s("b")] }.into(),
        ),
        ("no names", dictionary! { "Action" => "Include" }.into()),
        ("no names", dictionary! { "Action" => "Exclude" }.into()),
        (
            "names are no array",
            dictionary! { "Action" => "Include", "Fields" => s("b") }.into(),
        ),
        (
            "a name that is a name object",
            lock("Include", vec!["b".into()]).into(),
        ),
        ("an empty name", lock("Include", vec![s("")]).into()),
        (
            "a character no table has",
            lock("Include", vec![Object::string_literal(b"b\x7F".to_vec())]).into(),
        ),
        (
            "half a UTF-16 unit",
            lock(
                "Include",
                vec![Object::string_literal(b"\xFE\xFF\0b\0".to_vec())],
            )
            .into(),
        ),
        (
            "a reference to nothing",
            lock("Include", vec![Object::Reference((99, 0))]).into(),
        ),
        (
            "another type",
            dictionary! { "Type" => "Lock", "Action" => "Include", "Fields" => vec![s("b")] }
                .into(),
        ),
        ("no dictionary", Object::Integer(1)),
        ("a lock that is gone", Object::Reference((98, 0))),
    ];
    for (what, lock) in unclear {
        let (locks, ids) = with_lock(lock);
        for id in ids {
            assert!(blocked(&locks, id).is_some(), "{what}");
        }
        assert!(locks.new_field().is_some(), "{what}");
    }
    // Null is no lock.
    let (locks, ids) = with_lock(Object::Null);
    assert!(ids.into_iter().all(|id| blocked(&locks, id).is_none()));
    assert_eq!(locks.new_field(), None);
}

#[test]
fn the_level_of_a_lock() {
    let with_p = |p: Object| {
        let mut lock = lock("Include", vec![s("b")]);
        lock.set("P", p);
        with_lock(lock)
    };
    let closed = Some(Blocked::NoChanges { by: "S".into() });
    for p in [
        1.into(),
        0.into(),
        4.into(),
        Object::Real(2.0),
        s("2"),
        Object::Reference((99, 0)),
    ] {
        let (locks, ids) = with_p(p);
        assert_eq!(blocked(&locks, ids[0]), closed);
        assert_eq!(locks.new_field(), closed);
    }
    for p in [2.into(), 3.into(), Object::Null] {
        let (locks, ids) = with_p(p);
        assert_eq!(blocked(&locks, ids[0]), None);
        assert_eq!(blocked(&locks, ids[3]), by_signature("b"));
        assert_eq!(locks.new_field(), None);
    }
}

fn field_mdp(params: impl Into<Object>) -> Dictionary {
    dictionary! { "Type" => "SigRef", "TransformMethod" => "FieldMDP", "TransformParams" => params }
}

fn params(action: &str, name: &str) -> Dictionary {
    dictionary! { "Type" => "TransformParams", "Action" => action, "Fields" => vec![s(name)], "V" => "1.2" }
}

/// The fields `a` and `b` and a signature with these references: which of the two are locked.
fn with_references(references: impl Into<Object>) -> [bool; 2] {
    let mut f = Form::new();
    let a = f.node(s("a"), None);
    let b = f.node(s("b"), None);
    f.signed("S", dictionary! { "Reference" => references });
    let locks = f.locks();
    [a, b].map(|id| blocked(&locks, id).is_some())
}

#[test]
fn all_references_of_a_signature_count() {
    let list = |items: Vec<Dictionary>| -> Vec<Object> {
        items.into_iter().map(Object::Dictionary).collect()
    };
    let doc_mdp = || dictionary! { "TransformMethod" => "DocMDP" };
    assert_eq!(with_references(list(vec![doc_mdp()])), [false, false]);
    assert_eq!(
        with_references(list(vec![doc_mdp(), field_mdp(params("Include", "a"))])),
        [true, false]
    );
    assert_eq!(
        with_references(list(vec![
            field_mdp(params("Include", "a")),
            field_mdp(params("Include", "b"))
        ])),
        [true, true]
    );
    assert_eq!(
        with_references(list(vec![
            field_mdp(params("Exclude", "a")),
            field_mdp(params("Exclude", "b"))
        ])),
        [true, true]
    );
    let mut later = params("Include", "a");
    later.set("V", "1.3");
    let broken: Vec<Object> = vec![
        list(vec![field_mdp(later)]).into(),
        list(vec![field_mdp(Object::Null)]).into(),
        list(vec![field_mdp(Object::Reference((99, 0)))]).into(),
        list(vec![dictionary! { "TransformMethod" => "Other" }]).into(),
        list(vec![Dictionary::new()]).into(),
        vec![Object::Integer(1)].into(),
        Object::Dictionary(field_mdp(params("Include", "a"))),
        Object::Reference((99, 0)),
    ];
    for references in broken {
        assert_eq!(
            with_references(references.clone()),
            [true, true],
            "{references:?}"
        );
    }
}

#[test]
fn the_lock_of_the_field_and_the_reference_add_up() {
    let mut f = Form::new();
    let ids = ["a", "b", "c"].map(|n| f.node(s(n), None));
    let reference: Vec<Object> = vec![field_mdp(params("Include", "a")).into()];
    let sig = f.signed("S", dictionary! { "Reference" => reference });
    f.set(sig, "Lock", lock("Include", vec![s("b")]));
    let locks = f.locks();
    assert_eq!(
        ids.map(|id| blocked(&locks, id).is_some()),
        [true, true, false]
    );
    assert!(locks.allows_name("Signature1") && !locks.allows_name("a.new"));
}

#[test]
fn the_certification_of_the_catalog_locks_too() {
    let mut f = Form::new();
    let a = f.node(s("a"), None);
    let reference: Vec<Object> = vec![field_mdp(params("Include", "a")).into()];
    let value = f
        .doc
        .add_object(dictionary! { "Type" => "Sig", "Reference" => reference });
    let mut doc = f.done();
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    doc.get_dictionary_mut(root)
        .unwrap()
        .set("Perms", dictionary! { "DocMDP" => value });
    let locks = DocumentLocks::read(&doc);
    assert_eq!(
        blocked(&locks, a),
        Some(Blocked::Field {
            field: "a".into(),
            by: String::new()
        })
    );
    // One that is not there, or a `/Perms` that cannot be read.
    for perms in [
        Object::Dictionary(dictionary! { "DocMDP" => Object::Reference((99, 0)) }),
        Object::Reference((99, 0)),
    ] {
        doc.get_dictionary_mut(root).unwrap().set("Perms", perms);
        assert!(blocked(&DocumentLocks::read(&doc), a).is_some());
    }
}

#[test]
fn a_reference_that_no_signature_leads_to_locks_everything() {
    let mut f = Form::new();
    let a = f.node(s("a"), None);
    f.signed("S", Dictionary::new());
    let doc = f.done();
    assert_eq!(blocked(&DocumentLocks::read(&doc), a), None);
    // Nested in some object, also in the dictionary of a stream.
    let nested = dictionary! { "X" => vec![Object::Dictionary(field_mdp(params("Include", "z")))] };
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    let objects = [
        Object::Dictionary(nested.clone()),
        Object::Stream(lopdf::Stream::new(nested, Vec::new())),
    ];
    for object in objects {
        let mut doc = doc.clone();
        let id = doc.add_object(object);
        // Left over in the file, as when a signature was taken out: nothing leads to it.
        let locks = DocumentLocks::read(&doc);
        assert_eq!((blocked(&locks, a), locks.new_field()), (None, None));
        let way = doc.add_object(vec![Object::from(id)]);
        doc.get_dictionary_mut(root).unwrap().set("Other", way);
        let locks = DocumentLocks::read(&doc);
        assert_eq!(blocked(&locks, a), Some(Blocked::Unclear));
        assert_eq!(locks.new_field(), Some(Blocked::Unclear));
    }
}

/// A signature in `S` and `change` made to the finished document: what blocks the field `a`, first when
/// the document speaks of no lock, then when a field that is not signed has one.
fn changed(change: &dyn Fn(&mut Document, ObjectId)) -> [Option<Blocked>; 2] {
    [false, true].map(|with_lock| {
        let mut f = Form::new();
        let a = f.node(s("a"), None);
        f.signed("S", Dictionary::new());
        let empty = f.node(s("T"), None);
        if with_lock {
            f.set(empty, "Lock", lock("Include", vec![s("z")]));
        }
        let mut doc = f.done();
        change(&mut doc, a);
        blocked(&DocumentLocks::read(&doc), a)
    })
}

#[test]
fn a_tree_that_is_not_read_to_its_end_locks_everything_once_a_signature_and_a_lock_are_there() {
    let kids = |doc: &mut Document, a: ObjectId, kids: Object| {
        doc.get_dictionary_mut(a).unwrap().set("Kids", kids);
    };
    let unclear = [None, Some(Blocked::Unclear)];
    assert_eq!(changed(&|_, _| {}), [None, None]);
    // A field written directly into the array.
    let direct: Object = vec![Object::Dictionary(dictionary! { "T" => s("d") })].into();
    assert_eq!(changed(&|d, a| kids(d, a, direct.clone())), unclear);
    assert_eq!(changed(&|d, a| kids(d, a, Object::Integer(1))), unclear);
    // Deeper than the program reads.
    assert_eq!(
        changed(&|d, a| {
            let mut at = a;
            for _ in 0..40 {
                let next = d.add_object(dictionary! { "T" => s("d"), "Parent" => at });
                kids(d, at, vec![next.into()].into());
                at = next;
            }
        }),
        unclear
    );
    // An object that is gone is nothing.
    assert_eq!(
        changed(&|d, a| kids(d, a, vec![Object::Reference((99, 0))].into())),
        [None, None]
    );
    // The same without any signature: nothing is locked.
    let mut f = Form::new();
    let a = f.node(s("a"), None);
    let mut doc = f.done();
    kids(&mut doc, a, direct.clone());
    assert_eq!(blocked(&DocumentLocks::read(&doc), a), None);
    // The signature may be in the part that was not read, with its lock or with a level.
    let mut level = doc.clone();
    doc.add_object(dictionary! { "Type" => "Sig" });
    assert_eq!(blocked(&DocumentLocks::read(&doc), a), None);
    doc.add_object(dictionary! { "Lock" => lock("All", vec![]) });
    let none = dictionary! { "TransformMethod" => "DocMDP", "TransformParams" => dictionary! { "P" => 1 } };
    level.add_object(dictionary! { "Type" => "Sig", "Reference" => vec![Object::from(none)] });
    assert_eq!(
        blocked(&DocumentLocks::read(&level), a),
        Some(Blocked::Unclear)
    );
    assert_eq!(
        blocked(&DocumentLocks::read(&doc), a),
        Some(Blocked::Unclear)
    );
}

#[test]
fn a_field_with_two_places_is_locked_by_any_lock() {
    let build = |with_lock: bool| {
        let mut f = Form::new();
        let a = f.node(s("a"), None);
        f.top.push(a.into());
        let sig = f.signed("S", Dictionary::new());
        if with_lock {
            f.set(sig, "Lock", lock("Include", vec![s("z")]));
        }
        blocked(&f.locks(), a)
    };
    assert_eq!(build(false), None);
    assert_eq!(build(true), Some(Blocked::Unclear));
}

#[test]
fn a_name_in_doubt_is_locked_by_any_lock() {
    type Change = &'static dyn Fn(&mut Form, ObjectId);
    let doubtful: [(&str, Change); 5] = [
        ("a dot in the name", &|f, a| f.set(a, "T", s("a.b"))),
        ("a name of its own that is no text", &|f, a| {
            f.set(a, "T", Object::Integer(1))
        }),
        ("no way up", &|f, a| {
            f.doc.get_dictionary_mut(a).unwrap().remove(b"Parent");
        }),
        ("another parent", &|f, a| {
            let q = f.doc.add_object(dictionary! { "T" => s("q") });
            f.set(a, "Parent", q);
        }),
        ("its own parent", &|f, a| f.set(a, "Parent", a)),
    ];
    for (what, change) in doubtful {
        let mut f = Form::new();
        let p = f.node(s("p"), None);
        let a = f.node(s("a"), Some(p));
        let sig = f.signed("S", Dictionary::new());
        f.set(sig, "Lock", lock("Include", vec![s("z")]));
        change(&mut f, a);
        assert!(blocked(&f.locks(), a).is_some(), "{what}");
    }
}

#[test]
fn a_lock_above_the_signed_field_is_not_understood_and_an_inherited_value_is_found() {
    // The signature is inherited by the kid: the `/Lock` of both counts.
    let mut f = Form::new();
    let a = f.node(s("a"), None);
    let b = f.node(s("b"), None);
    let sig = f.signed("S", Dictionary::new());
    let widget = f.doc.add_object(dictionary! { "Parent" => sig });
    f.set(sig, "Kids", vec![Object::from(widget)]);
    f.set(widget, "Lock", lock("Include", vec![s("a")]));
    let locks = f.locks();
    assert_eq!(
        [a, b].map(|id| blocked(&locks, id).is_some()),
        [true, false]
    );
    // Above it, on a node that is not signed.
    let mut f = Form::new();
    let a = f.node(s("a"), None);
    let group = f.node(s("g"), None);
    let sig = f.node(s("S"), Some(group));
    let value = f.doc.add_object(dictionary! { "Type" => "Sig" });
    f.set(sig, "FT", "Sig");
    f.set(sig, "V", value);
    f.set(group, "Lock", lock("Include", vec![s("z")]));
    assert!(blocked(&f.locks(), a).is_some());
}

#[test]
fn a_field_the_form_does_not_list_is_locked_by_any_lock() {
    let mut f = Form::new();
    f.node(s("a"), None);
    let sig = f.signed("S", Dictionary::new());
    f.set(sig, "Lock", lock("Include", vec![s("z")]));
    let lost = f.doc.add_object(dictionary! { "T" => s("lost") });
    let locks = f.locks();
    assert_eq!(blocked(&locks, lost), Some(Blocked::Unclear));
    assert_eq!(
        locks.field(None, &Dictionary::new()),
        Some(Blocked::Unclear)
    );
}

#[test]
fn an_empty_signature_field_locks_nothing_yet() {
    let mut f = Form::new();
    let a = f.node(s("a"), None);
    let empty = f.node(s("S"), None);
    f.set(empty, "FT", "Sig");
    f.set(empty, "Lock", lock("All", vec![]));
    let doc = f.done();
    let locks = DocumentLocks::read(&doc);
    assert_eq!(blocked(&locks, a), None);
    assert_eq!(locks.new_field(), None);
    let own = own_lock(&doc, doc.get_dictionary(empty).unwrap());
    assert_eq!(own.locks, [FieldLock::All]);
}

#[test]
fn the_reference_of_a_signature_says_what_the_lock_says() {
    let doc = Document::new();
    let name = utf16("Čiastka");
    let field = |lock: Dictionary| dictionary! { "Lock" => lock };
    let of = |lock: Dictionary| reference(&doc, &field(lock), (1, 0));
    let made = of(lock("Include", vec![name.clone(), s("b")]))
        .unwrap()
        .unwrap();
    let written = made.get(b"TransformParams").unwrap().as_dict().unwrap();
    assert_eq!(
        written.get(b"Fields").unwrap().as_array().unwrap(),
        &vec![name, s("b")]
    );
    assert_eq!(made.get(b"Data").unwrap().as_reference().unwrap(), (1, 0));
    assert!(matches!(
        FieldLock::read(&doc, written, b"TransformParams", &mut Budget(100)),
        FieldLock::Include(names) if names.contains("Čiastka") && names.len() == 2
    ));
    let all = of(lock("All", vec![])).unwrap().unwrap();
    let params = all.get(b"TransformParams").unwrap().as_dict().unwrap();
    assert!(!params.has(b"Fields"));
    assert_eq!(reference(&doc, &Dictionary::new(), (1, 0)), Ok(None));
    assert_eq!(of(lock("Some", vec![])), Err(()));
}

#[test]
fn the_level_in_the_parameters_of_a_reference_counts() {
    let build = |in_reference: Option<i64>, in_lock: Option<i64>| {
        let mut f = Form::new();
        let b = f.node(s("b"), None);
        let mut rule = params("Include", "a");
        if let Some(p) = in_reference {
            rule.set("P", p);
        }
        let references: Vec<Object> = vec![field_mdp(rule).into()];
        let sig = f.signed("S", dictionary! { "Reference" => references });
        let mut lock = lock("Include", vec![s("a")]);
        if let Some(p) = in_lock {
            lock.set("P", p);
        }
        f.set(sig, "Lock", lock);
        let doc = f.done();
        let locks = DocumentLocks::read(&doc);
        let value = doc.get_dictionary(sig).unwrap().get(b"V").unwrap();
        let of = locks.of_signature(value.as_reference().unwrap()).unwrap();
        (of.p, blocked(&locks, b).is_some())
    };
    assert_eq!(build(None, None), (None, false));
    assert_eq!(build(Some(2), None), (Some(2), false));
    // The tighter one, wherever it is; an unknown one is 1.
    assert_eq!(build(Some(1), Some(3)), (Some(1), true));
    assert_eq!(build(Some(3), Some(2)), (Some(2), false));
    assert_eq!(build(Some(7), None), (Some(1), true));
}

#[test]
fn a_signature_that_allows_no_changes_closes_the_form_without_any_lock() {
    let with_level = |p: i64, in_catalog: bool| {
        let mut f = Form::new();
        let a = f.node(s("a"), None);
        let reference = dictionary! {
            "TransformMethod" => "DocMDP", "TransformParams" => dictionary! { "P" => p },
        };
        let value = dictionary! { "Reference" => vec![Object::from(reference)] };
        if !in_catalog {
            f.signed("S", value.clone());
        }
        let mut doc = f.done();
        if in_catalog {
            let value = doc.add_object(value);
            let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
            let root = doc.get_dictionary_mut(root).unwrap();
            root.set("Perms", dictionary! { "DocMDP" => value });
        }
        let locks = DocumentLocks::read(&doc);
        assert_eq!(blocked(&locks, a), locks.new_field());
        locks.new_field()
    };
    let closed = |by: &str| Some(Blocked::NoChanges { by: by.into() });
    assert_eq!(with_level(1, false), closed("S"));
    assert_eq!(with_level(1, true), closed(""));
    for p in [2, 3] {
        assert_eq!((with_level(p, false), with_level(p, true)), (None, None));
    }
}

#[test]
fn thousands_of_signatures_with_one_rule_are_read_once() {
    let mut f = Form::new();
    let a = f.node(s("a"), None);
    for n in 0..8000 {
        let sig = f.signed(&format!("s{n}"), Dictionary::new());
        f.set(sig, "Lock", lock("Include", vec![s("z")]));
    }
    let locks = f.locks();
    assert_eq!((blocked(&locks, a), locks.work), (None, 8001));

    // Every one with a rule of its own: a bound is hit, and everything is locked.
    let mut f = Form::new();
    let a = f.node(s("a"), None);
    for n in 0..8000 {
        let sig = f.signed(&format!("s{n}"), Dictionary::new());
        f.set(sig, "Lock", lock("Include", vec![s(&format!("z{n}"))]));
    }
    let locks = f.locks();
    assert_eq!(blocked(&locks, a), Some(Blocked::Unclear));
    assert!(locks.work <= 5_000_001);
}

#[test]
fn a_rule_of_endless_length_is_not_understood() {
    // Many references in one signature: the same one is one rule, too many different ones are none.
    let refs = |name: &dyn Fn(usize) -> String| -> Vec<Object> {
        let one = |n| Object::from(field_mdp(params("Include", &name(n))));
        (0..8000).map(one).collect()
    };
    assert_eq!(with_references(refs(&|_| "a".into())), [true, false]);
    assert_eq!(with_references(refs(&|n| format!("z{n}"))), [true, true]);

    // One long list that thousands of locks share.
    let mut f = Form::new();
    let a = f.node(s("a"), None);
    let names: Vec<Object> = (0..5000).map(|n| s(&format!("z{n}"))).collect();
    let list = f.doc.add_object(names);
    for n in 0..2000 {
        let sig = f.signed(&format!("s{n}"), Dictionary::new());
        let rule = dictionary! { "Action" => "Include", "Fields" => list };
        f.set(sig, "Lock", rule);
    }
    assert!(blocked(&f.locks(), a).is_some());
}

#[test]
fn a_long_name_many_widgets_share_does_not_take_long() {
    let mut f = Form::new();
    let long = f.node(s(&"a".repeat(300_000)), None);
    let widget = dictionary! { "Parent" => long };
    let kids: Vec<Object> = (0..10_000)
        .map(|_| f.doc.add_object(widget.clone()).into())
        .collect();
    f.set(long, "Kids", kids);
    let sig = f.signed("S", Dictionary::new());
    f.set(sig, "Lock", lock("Include", vec![s("z")]));
    let start = std::time::Instant::now();
    assert_eq!(blocked(&f.locks(), long), Some(Blocked::Unclear));
    assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
}

/// The readers draw the value of `/Parent` in such a widget, the tree does not know it.
#[test]
fn a_widget_its_field_does_not_name_makes_a_lock_unclear() {
    let with = |rule: Option<&str>, widget: Dictionary, direct: bool| {
        let mut f = Form::new();
        let up = f.node(s("up"), None);
        let sig = f.signed("S", Dictionary::new());
        if let Some(name) = rule {
            f.set(sig, "Lock", lock("Include", vec![s(name)]));
        }
        let mut widget = widget;
        widget.set("Parent", up);
        let entry = if direct {
            Object::Dictionary(widget)
        } else {
            f.doc.add_object(widget).into()
        };
        let page = dictionary! { "Type" => "Page", "Annots" => vec![entry] };
        let page = f.doc.add_object(page);
        let pages = dictionary! { "Type" => "Pages", "Count" => 1, "Kids" => vec![page.into()] };
        let pages = f.doc.add_object(pages);
        let mut doc = f.done();
        doc.catalog_mut().unwrap().set("Pages", pages);
        blocked(&DocumentLocks::read(&doc), up)
    };
    let widget = || dictionary! { "Subtype" => "Widget", "T" => s("name") };
    for direct in [false, true] {
        let unclear = Some(Blocked::Unclear);
        assert_eq!(with(Some("up.name"), widget(), direct), unclear);
        assert_eq!(with(Some("z"), widget(), direct), unclear);
        assert_eq!(with(None, widget(), direct), None);
        let popup = dictionary! { "Subtype" => "Popup" };
        assert_eq!(with(Some("z"), popup, direct), None);
    }
}
