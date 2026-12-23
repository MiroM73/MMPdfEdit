//! Signatures that lock fields (#188), from end to end: signing with the fake signer of
//! `edit_sign_tests`, filling in with a session, and what the verifier says of the earlier signatures.

use lopdf::{IncrementalDocument, Object, StringFormat, dictionary};

use super::sign::*;
use super::sign_tests::{entries, sign, spec, visible, with};
use super::tests::{font, session, whole};
use super::*;
use crate::pdf::annot::Field;
use crate::pdf::field_lock::{Blocked, FieldLock};
use crate::pdf::signature_diff::ChangeKind;
use crate::sigverify::{Later, Report, SigReport, verify_bytes};

fn utf16(text: &str) -> Object {
    super::write::utf16(text)
}

fn s(text: &str) -> Object {
    Object::string_literal(text)
}

fn lock(action: &str, names: Vec<Object>) -> Dictionary {
    dictionary! { "Type" => "SigFieldLock", "Action" => action, "Fields" => names }
}

/// Text fields and signature fields (with a `/Lock`), one below the other on the page.
fn form(texts: &[&str], signatures: &[(&str, Option<Dictionary>)]) -> Vec<u8> {
    with(|doc, root, page| {
        let mut ids: Vec<Object> = Vec::new();
        for (row, name) in texts.iter().enumerate() {
            let y = 20 + 12 * row as i64;
            ids.push(
                doc.add_object(dictionary! {
                    "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "T" => utf16(name),
                    "DA" => s("/Helv 8 Tf 0 g"), "F" => 4,
                    "Rect" => vec![20.into(), y.into(), 120.into(), (y + 10).into()],
                })
                .into(),
            );
        }
        for (row, (name, lock)) in signatures.iter().enumerate() {
            let y = 20 + 30 * row as i64;
            let mut field = dictionary! {
                "Type" => "Annot", "Subtype" => "Widget", "FT" => "Sig", "T" => s(name),
                "F" => 4, "Rect" => vec![150.into(), y.into(), 250.into(), (y + 20).into()],
            };
            if let Some(lock) = lock {
                field.set("Lock", lock.clone());
            }
            ids.push(doc.add_object(field).into());
        }
        doc.get_dictionary_mut(page)
            .unwrap()
            .set("Annots", ids.clone());
        doc.get_dictionary_mut(root)
            .unwrap()
            .set("AcroForm", dictionary! { "Fields" => ids });
    })
}

fn sign_field(bytes: &[u8], name: &str) -> Result<Vec<u8>, SignError> {
    let field = empty_fields(bytes)?.into_iter().find(|f| f.name == name);
    sign(bytes, &spec(Target::Field(field.expect(name).id)))
}

fn field(session: &EditSession, name: &str) -> (AnnotKey, Field, Access) {
    session
        .annotations()
        .into_iter()
        .find_map(|l| match l.annot {
            Annot::Field(f) if f.name == name => Some((l.key, f, l.access)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no field {name}"))
}

/// The file with `value` typed into the field.
fn fill(bytes: &[u8], name: &str, value: &str) -> Result<Vec<u8>, EditError> {
    let mut session = session(bytes, None);
    let (key, field, _) = field(&session, name);
    let after = Field {
        value: value.into(),
        font: font().name().into(),
        ..field
    };
    session.apply(Some(key), Some(Annot::Field(after)))?;
    Ok(whole(&mut session))
}

/// Why a value was refused.
fn refusal<T: std::fmt::Debug>(result: Result<T, EditError>) -> Blocked {
    match result.unwrap_err() {
        EditError::FormLocked(FormLock::Field(why)) => why,
        other => panic!("{other:?}"),
    }
}

fn locked(field: &str, by: &str) -> Blocked {
    Blocked::Field {
        field: field.into(),
        by: by.into(),
    }
}

fn verified(bytes: &[u8]) -> Report {
    verify_bytes(bytes, None).unwrap()
}

fn of<'a>(report: &'a Report, field: &str) -> &'a SigReport {
    let found = report.signatures.iter().find(|r| r.field == field);
    found.unwrap_or_else(|| panic!("no signature {field}"))
}

fn kinds(report: &SigReport) -> Vec<ChangeKind> {
    report.changes.kinds().collect()
}

/// An update written by some other program: `change` gets the objects `ids` to alter.
fn update(bytes: &[u8], ids: &[ObjectId], change: impl FnOnce(&mut Document)) -> Vec<u8> {
    let prev = Document::load_mem(bytes).unwrap();
    let mut inc = IncrementalDocument::create_from(bytes.to_vec(), prev);
    for id in ids {
        inc.opt_clone_object_to_new_document(*id).unwrap();
    }
    change(&mut inc.new_document);
    let mut out = Vec::new();
    inc.save_to(&mut out).unwrap();
    assert!(out.starts_with(bytes));
    out
}

/// The object with `/T` `name`.
fn id_of(bytes: &[u8], name: &str) -> ObjectId {
    let doc = Document::load_mem(bytes).unwrap();
    let found = doc.objects.iter().find(|(_, o)| {
        o.as_dict()
            .and_then(|d| d.get(b"T"))
            .is_ok_and(|t| matches!(t, Object::String(t, _) if label_text(t) == name))
    });
    *found.unwrap_or_else(|| panic!("no field {name}")).0
}

/// The form of the issue: everyone fills in a part and signs it.
fn two_people() -> Vec<u8> {
    form(
        &["Kupujúci", "Predávajúci", "note"],
        &[
            ("Buyer", Some(lock("Include", vec![utf16("Kupujúci")]))),
            ("Seller", Some(lock("Include", vec![utf16("Predávajúci")]))),
        ],
    )
}

#[test]
fn two_people_sign_one_form_and_both_signatures_stay_intact() {
    let filled = fill(&two_people(), "Kupujúci", "Anna").unwrap();
    let once = sign_field(&filled, "Buyer").unwrap();
    // The first part is closed, the second is not.
    assert_eq!(
        refusal(fill(&once, "Kupujúci", "Eva")),
        locked("Kupujúci", "Buyer")
    );
    let filled = fill(&once, "Predávajúci", "Peter").unwrap();
    let twice = sign_field(&filled, "Seller").unwrap();
    assert_eq!(
        refusal(fill(&twice, "Predávajúci", "x")),
        locked("Predávajúci", "Seller")
    );
    assert_eq!(
        refusal(fill(&twice, "Kupujúci", "x")),
        locked("Kupujúci", "Buyer")
    );

    let report = verified(&twice);
    let buyer = of(&report, "Buyer");
    assert_eq!(buyer.later, Later::Allowed, "{:?}", buyer.changes);
    assert_eq!(
        kinds(buyer),
        [ChangeKind::Signature, ChangeKind::FormFill],
        "{:?}",
        buyer.changes
    );
    assert!(of(&report, "Seller").covers_whole_file);
    assert_eq!(of(&report, "Seller").later, Later::Nothing);
    // What nobody locked is still free, and a third signature may be added.
    let noted = fill(&twice, "note", "ok").unwrap();
    let thrice = sign(&noted, &spec(visible())).unwrap();
    for name in ["Buyer", "Seller"] {
        assert_eq!(of(&verified(&thrice), name).later, Later::Allowed, "{name}");
    }
}

#[test]
fn a_signature_carries_the_rule_of_its_field() {
    let once = sign_field(&two_people(), "Buyer").unwrap();
    let doc = Document::load_mem(&once).unwrap();
    let entry = &entries(&once)[0];
    let FieldLock::Include(names) = &entry.lock.locks[0] else {
        panic!("{:?}", entry.lock)
    };
    assert!(names.contains("Kupujúci"));
    // The same rule twice (the field and the reference) is one.
    assert_eq!((entry.lock.locks.len(), entry.docmdp), (1, None));
    let sig = doc.get_dictionary(entry.dict_id.unwrap()).unwrap();
    let references = sig.get(b"Reference").unwrap().as_array().unwrap();
    let reference = references[0].as_dict().unwrap();
    assert_eq!(references.len(), 1);
    assert_eq!(
        reference.get(b"Data").unwrap(),
        doc.trailer.get(b"Root").unwrap()
    );
    let field = doc.get_dictionary(entry.field_id.unwrap()).unwrap();
    let written = reference
        .get(b"TransformParams")
        .unwrap()
        .as_dict()
        .unwrap();
    assert_eq!(
        written.get(b"Fields").unwrap(),
        field
            .get(b"Lock")
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"Fields")
            .unwrap()
    );
    // Next to the one of a certification; `/P` of the lock is not put into it.
    let mut lock = lock("All", vec![]);
    lock.set("P", 2);
    let base = form(&["a"], &[("S", Some(lock))]);
    let mut request = spec(Target::Field(empty_fields(&base).unwrap()[0].id));
    request.certify = Some(3);
    let out = sign(&base, &request).unwrap();
    let entry = &entries(&out)[0];
    assert_eq!((entry.docmdp, entry.lock.p), (Some(3), Some(2)));
    assert_eq!(entry.lock.locks, [FieldLock::All]);
    // The tighter of the two holds.
    assert_eq!(of(&verified(&out), "S").docmdp, Some(2));
}

#[test]
fn a_locked_signature_field_is_refused_with_the_signature_that_locks_it() {
    let base = form(
        &["a"],
        &[
            ("First", Some(lock("Include", vec![s("Second")]))),
            ("Second", None),
            ("Third", None),
        ],
    );
    let once = sign_field(&base, "First").unwrap();
    let blocked = Blocked::Field {
        field: "Second".into(),
        by: "First".into(),
    };
    assert_eq!(
        sign_field(&once, "Second"),
        Err(SignError::Locked(blocked.clone()))
    );
    let places = places(&once, None).unwrap();
    assert_eq!(places.new_locked, None);
    let listed: Vec<_> = places
        .fields
        .iter()
        .map(|f| (&*f.name, &f.locked))
        .collect();
    assert_eq!(listed, [("Second", &Some(blocked)), ("Third", &None)]);
    assert!(sign_field(&once, "Third").is_ok());
    assert!(sign(&once, &spec(visible())).is_ok());
}

#[test]
fn a_new_field_is_refused_when_its_name_would_be_locked() {
    let after = |lock: Dictionary| {
        let base = form(&["a"], &[("First", Some(lock)), ("Second", None)]);
        sign_field(&base, "First").unwrap()
    };
    let new_field = Err(SignError::Locked(Blocked::NewField { by: "First".into() }));
    let all = after(lock("All", vec![]));
    assert_eq!(sign(&all, &spec(visible())), new_field);
    assert!(sign_field(&all, "Second").is_err());
    // Everything but the second signature: that one can be made, a new field cannot.
    let exclude = after(lock("Exclude", vec![s("Second")]));
    assert_eq!(sign(&exclude, &spec(visible())), new_field);
    let twice = sign_field(&exclude, "Second").unwrap();
    assert_eq!(of(&verified(&twice), "First").later, Later::Allowed);
    // Names that no field has yet are passed over.
    let include = after(lock("Include", vec![s("Signature1"), s("Signature2")]));
    let out = sign(&include, &spec(visible())).unwrap();
    assert_eq!(entries(&out).last().unwrap().field, "Signature3");
    assert_eq!(of(&verified(&out), "First").later, Later::Allowed);
}

#[test]
fn a_name_in_utf_16_is_not_given_twice() {
    let base = with(|doc, root, _| {
        let taken = doc.add_object(dictionary! { "FT" => "Tx", "T" => utf16("Signature1") });
        let fields: Vec<Object> = vec![taken.into()];
        doc.get_dictionary_mut(root)
            .unwrap()
            .set("AcroForm", dictionary! { "Fields" => fields });
    });
    let out = sign(&base, &spec(visible())).unwrap();
    assert_eq!(entries(&out)[0].field, "Signature2");
}

#[test]
fn a_lock_that_allows_no_changes_ends_the_signing() {
    let mut lock = lock("Include", vec![s("a")]);
    lock.set("P", 1);
    let base = form(&["a", "b"], &[("First", Some(lock)), ("Second", None)]);
    let once = sign_field(&base, "First").unwrap();
    let closed = SignError::Locked(Blocked::NoChanges { by: "First".into() });
    assert_eq!(sign_field(&once, "Second"), Err(closed.clone()));
    assert_eq!(sign(&once, &spec(visible())), Err(closed));
    assert_eq!(
        refusal(fill(&once, "b", "x")),
        Blocked::NoChanges { by: "First".into() }
    );
    // Another program did it: not allowed, also for a field that is not in the list.
    let id = id_of(&once, "b");
    let forged = update(&once, &[id], |d| {
        d.get_dictionary_mut(id).unwrap().set("V", s("x"));
    });
    let report = verified(&forged);
    assert_eq!(of(&report, "First").later, Later::NotAllowed);
    assert_eq!(of(&report, "First").docmdp, Some(1));
}

#[test]
fn the_level_of_a_lock_is_that_of_its_signature_only() {
    // The first signature allows filling, the second nothing more.
    let mut closing = lock("Include", vec![s("a")]);
    closing.set("P", 1);
    let base = form(&["a", "b"], &[("First", None), ("Second", Some(closing))]);
    let twice = sign_field(&sign_field(&base, "First").unwrap(), "Second").unwrap();
    let report = verified(&twice);
    assert_eq!(of(&report, "First").docmdp, None);
    assert_eq!(of(&report, "First").later, Later::Allowed);
    assert_eq!(of(&report, "Second").docmdp, Some(1));
}

#[test]
fn a_lock_that_is_not_understood_is_neither_signed_nor_removed() {
    let refused = |lock: Dictionary| {
        let base = form(&["a"], &[("S", Some(lock))]);
        assert!(empty_fields(&base).unwrap().is_empty());
        let target = Target::Field(id_of(&base, "S"));
        assert_eq!(sign(&base, &spec(target)), Err(SignError::FieldConstraints));
    };
    refused(Dictionary::new());
    refused(dictionary! { "Action" => "Include" });
    // One that is understood can be signed, but the field is not taken out (#187).
    let base = form(&["a"], &[("S", Some(lock("All", vec![]))), ("T", None)]);
    assert_eq!(empty_fields(&base).unwrap().len(), 2);
    let removable: Vec<String> = session(&base, None)
        .annotations()
        .into_iter()
        .filter_map(|l| match l.annot {
            Annot::EmptySignature(f) => Some(f.name),
            _ => None,
        })
        .collect();
    assert_eq!(removable, ["T"]);
}

#[test]
fn a_name_cannot_hide_a_placeholder() {
    // The names are copied into the signature: one that looks like a number of the byte range or the
    // gap of the signature must not be taken for it.
    for name in [
        s("1000000001"),
        s("x1000000003y"),
        Object::String(vec![0; 512], StringFormat::Hexadecimal),
        s(&format!("<{}>", "0".repeat(1024))),
    ] {
        let base = form(&["a"], &[("S", Some(lock("Include", vec![name])))]);
        let target = Target::Field(id_of(&base, "S"));
        assert!(sign(&base, &spec(target)).is_err());
    }
}

#[test]
fn a_locked_field_can_only_be_looked_at_whoever_asks() {
    let once = sign_field(&two_people(), "Buyer").unwrap();
    let mut s = session(&once, None);
    let (key, buyer, access) = field(&s, "Kupujúci");
    assert_eq!(access, Access::View);
    assert_eq!(
        buyer.design.locked,
        Some(Blocked::Field {
            field: "Kupujúci".into(),
            by: "Buyer".into()
        })
    );
    assert_eq!(field(&s, "Predávajúci").2, Access::Full);
    // Neither with the lock taken out of the value, nor deleted, nor in a group with others.
    let mut open = Field {
        value: "x".into(),
        font: font().name().into(),
        ..buyer.clone()
    };
    open.design = Default::default();
    assert!(s.apply(Some(key), Some(Annot::Field(open))).is_err());
    assert!(s.apply(Some(key), None).is_err());
    let (other, free, _) = field(&s, "Predávajúci");
    let change = |key, f: &Field| Change {
        key: Some(key),
        after: Some(Annot::Field(Field {
            value: "x".into(),
            font: font().name().into(),
            ..f.clone()
        })),
    };
    let group = [change(other, &free), change(key, &buyer)];
    assert_eq!(refusal(s.apply_group(&group)), locked("Kupujúci", "Buyer"));
    assert!(!s.is_dirty());
    // What it is already may be said.
    assert!(s.apply(Some(key), Some(Annot::Field(buyer))).is_ok());

    // The list of the file says the same as the session.
    let path = std::env::temp_dir().join(format!("mmpdfedit-lock-{}.pdf", std::process::id()));
    std::fs::write(&path, &once).unwrap();
    let listing = list_file(&path, None);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(listing.unwrap().annots, session(&once, None).annotations());
}

#[test]
fn form_data_skips_the_locked_fields() {
    use crate::editing::{groups_of, plan_fill};
    use crate::pdf::formdata::{Entry, FormData};
    let once = sign_field(&two_people(), "Buyer").unwrap();
    let widgets = session(&once, None).annotations().into_iter();
    let widgets = widgets.filter_map(|l| match l.annot {
        Annot::Field(f) => Some((l.key, f, l.access)),
        _ => None,
    });
    let entry = |name: &str| Entry {
        name: name.into(),
        values: vec!["x".into()],
        button: false,
    };
    let data = FormData {
        entries: vec![entry("Kupujúci"), entry("note")],
    };
    let plan = plan_fill(&groups_of(widgets), &data, font().name());
    assert_eq!((plan.filled, plan.changes.len()), (1, 1));
    assert_eq!(plan.skipped, ["Kupujúci"]);
}

#[test]
fn a_parent_of_a_locked_field_is_locked_with_it() {
    // `p` has a widget without a name and the field `p.k`: the value of `p` is also that of `p.k`.
    let base = with(|doc, root, page| {
        let p = doc.add_object(dictionary! { "FT" => "Tx", "T" => s("p") });
        let mut widget = |name: Option<&str>| {
            let mut d = dictionary! {
                "Type" => "Annot", "Subtype" => "Widget", "Parent" => p, "F" => 4,
                "DA" => s("/Helv 8 Tf 0 g"),
                "Rect" => vec![20.into(), 20.into(), 120.into(), 40.into()],
            };
            if let Some(name) = name {
                d.set("T", s(name));
            }
            Object::from(doc.add_object(d))
        };
        let kids = vec![widget(None), widget(Some("k"))];
        doc.get_dictionary_mut(p).unwrap().set("Kids", kids.clone());
        let mut annots = kids;
        let sig = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "FT" => "Sig", "T" => s("S"),
            "Rect" => vec![0.into(), 0.into(), 0.into(), 0.into()],
            "Lock" => lock("Include", vec![s("p.k")]),
        });
        annots.push(sig.into());
        doc.get_dictionary_mut(page).unwrap().set("Annots", annots);
        let fields: Vec<Object> = vec![p.into(), sig.into()];
        doc.get_dictionary_mut(root)
            .unwrap()
            .set("AcroForm", dictionary! { "Fields" => fields });
    });
    assert!(fill(&base, "p", "x").is_ok());
    let once = sign_field(&base, "S").unwrap();
    assert_eq!(refusal(fill(&once, "p", "x")), locked("p", "S"));
    assert_eq!(refusal(fill(&once, "p.k", "x")), locked("p.k", "S"));
    let p = id_of(&once, "p");
    let forged = update(&once, &[p], |d| {
        d.get_dictionary_mut(p).unwrap().set("V", s("x"));
    });
    let report = verified(&forged);
    assert_eq!(kinds(of(&report, "S")), [ChangeKind::LockedField]);
    assert_eq!(of(&report, "S").later, Later::NotAllowed);
}

#[test]
fn a_later_change_of_a_locked_field_is_reported_with_its_name() {
    let once = sign_field(&two_people(), "Buyer").unwrap();
    let report_of = |forged: &[u8]| {
        let report = verified(forged);
        let buyer = of(&report, "Buyer").clone();
        assert_eq!(buyer.later, Later::NotAllowed, "{:?}", buyer.changes);
        buyer
    };
    let id = id_of(&once, "Kupujúci");
    let filled = update(&once, &[id], |d| {
        d.get_dictionary_mut(id).unwrap().set("V", s("forged"));
    });
    let found = report_of(&filled);
    assert_eq!(kinds(&found), [ChangeKind::LockedField]);
    assert!(found.changes.others[0].contains("Kupujúci"));

    // The `/Lock` loosened or taken out in the same update: the signed revision counts.
    let signature = id_of(&once, "Buyer");
    for new in [Some(lock("Include", vec![s("note")])), None] {
        let forged = update(&once, &[id, signature], |d| {
            d.get_dictionary_mut(id).unwrap().set("V", s("forged"));
            let field = d.get_dictionary_mut(signature).unwrap();
            match new {
                Some(lock) => field.set("Lock", lock),
                None => {
                    field.remove(b"Lock");
                }
            }
        });
        let found = report_of(&forged);
        assert_eq!(kinds(&found), [ChangeKind::LockedField, ChangeKind::Other]);
        assert!(matches!(&found.lock.locks[..], [FieldLock::Include(n)] if n.contains("Kupujúci")));
        // The reference in the signature still locks it for the editor.
        assert_eq!(
            refusal(fill(&forged, "Kupujúci", "x")),
            locked("Kupujúci", "Buyer")
        );
    }

    // Renamed out of the lock.
    let forged = update(&once, &[id], |d| {
        let field = d.get_dictionary_mut(id).unwrap();
        field.set("T", s("other"));
        field.set("V", s("forged"));
    });
    assert_eq!(kinds(&report_of(&forged)), [ChangeKind::Other]);
}

#[test]
fn a_new_signature_field_with_a_locked_name_is_reported_and_a_time_stamp_is_not() {
    let base = form(&["a"], &[("First", Some(lock("All", vec![])))]);
    let once = sign_field(&base, "First").unwrap();
    let add = |bytes: &[u8], name: &str, sub_filter: &str| {
        let doc = Document::load_mem(bytes).unwrap();
        let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
        let page = *doc.get_pages().get(&1).unwrap();
        update(bytes, &[root, page], |d| {
            let value = d.add_object(dictionary! {
                "Type" => "Sig", "SubFilter" => sub_filter, "Contents" => s("0"),
                "ByteRange" => vec![0.into(), 1.into(), 2.into(), 3.into()],
            });
            let field = d.add_object(dictionary! {
                "Type" => "Annot", "Subtype" => "Widget", "FT" => "Sig", "T" => s(name),
                "V" => value, "Rect" => vec![0.into(), 0.into(), 0.into(), 0.into()],
            });
            let push = |list: &mut Object| list.as_array_mut().unwrap().push(field.into());
            push(
                d.get_dictionary_mut(page)
                    .unwrap()
                    .get_mut(b"Annots")
                    .unwrap(),
            );
            let form = d.get_dictionary_mut(root).unwrap().get_mut(b"AcroForm");
            push(
                form.unwrap()
                    .as_dict_mut()
                    .unwrap()
                    .get_mut(b"Fields")
                    .unwrap(),
            );
        })
    };
    let first = |bytes: &[u8]| {
        let report = verified(bytes);
        (of(&report, "First").later, kinds(of(&report, "First")))
    };
    assert_eq!(
        first(&add(&once, "x", "ETSI.CAdES.detached")),
        (Later::NotAllowed, vec![ChangeKind::LockedField])
    );
    assert_eq!(
        first(&add(&once, "x", "ETSI.RFC3161")),
        (Later::Allowed, vec![ChangeKind::TimeStamp])
    );
    // Not under the name of a field that was there.
    assert_eq!(
        first(&add(&once, "a", "ETSI.RFC3161")),
        (Later::NotAllowed, vec![ChangeKind::LockedField])
    );
}

#[test]
fn a_document_without_a_lock_is_filled_after_signing_as_before() {
    let base = form(&["a"], &[("First", None)]);
    let once = sign_field(&base, "First").unwrap();
    let filled = fill(&once, "a", "x").unwrap();
    let report = verified(&filled);
    assert_eq!(of(&report, "First").later, Later::Allowed);
    assert_eq!(kinds(of(&report, "First")), [ChangeKind::FormFill]);
}

#[test]
fn the_buttons_of_a_locked_group_are_locked_together() {
    let base = with(|doc, root, page| {
        let group = doc.add_object(
            dictionary! { "FT" => "Btn", "Ff" => 32768, "T" => s("choice"), "V" => "Off" },
        );
        let mut kids: Vec<Object> = Vec::new();
        for state in ["A", "B"] {
            let mut normal = dictionary! {};
            for name in [state, "Off"] {
                let look = lopdf::Stream::new(dictionary! { "Subtype" => "Form" }, Vec::new());
                normal.set(name, doc.add_object(look));
            }
            let kid = doc.add_object(dictionary! {
                "Type" => "Annot", "Subtype" => "Widget", "Parent" => group, "AS" => "Off",
                "AP" => dictionary! { "N" => normal },
                "Rect" => vec![20.into(), 20.into(), 40.into(), 40.into()],
            });
            kids.push(kid.into());
        }
        doc.get_dictionary_mut(group)
            .unwrap()
            .set("Kids", kids.clone());
        let sig = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "FT" => "Sig", "T" => s("S"),
            "Rect" => vec![0.into(), 0.into(), 0.into(), 0.into()],
            "Lock" => lock("Include", vec![s("choice")]),
        });
        kids.push(sig.into());
        doc.get_dictionary_mut(page).unwrap().set("Annots", kids);
        let fields: Vec<Object> = vec![group.into(), sig.into()];
        doc.get_dictionary_mut(root)
            .unwrap()
            .set("AcroForm", dictionary! { "Fields" => fields });
    });
    let once = sign_field(&base, "S").unwrap();
    let listed = session(&once, None).annotations();
    let buttons: Vec<_> = listed
        .iter()
        .filter(|l| matches!(&l.annot, Annot::Field(f) if f.name == "choice"))
        .collect();
    assert_eq!(buttons.len(), 2);
    assert!(buttons.iter().all(|l| l.access == Access::View));
}

#[path = "edit_lock_again_tests.rs"]
mod again_tests;

#[path = "edit_lock_forgery_tests.rs"]
mod forgeries;
