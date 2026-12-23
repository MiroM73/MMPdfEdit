//! What the review of #188 tried: forgeries around a lock, and forms that must stay usable. Built on
//! `edit_lock_tests` and on the sample `signed_locked_one.pdf`.

use super::*;
use crate::pdf::signature::tests::Builder;

/// Signed by `First`, which locks `total` and `group.sum` (see `make_signature_samples.py`).
fn sample() -> Vec<u8> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    std::fs::read(root.join("tests/signatures/signed_locked_one.pdf")).unwrap()
}

const LOOK: &str = "<</Type/XObject/Subtype/Form/BBox[0 0 200 20]/Length 21>>\nstream\n1 g 0 0 200 20 re f 0\nendstream";
const FIELDS: &str = "7 0 R 9 0 R 11 0 R 12 0 R 13 0 R";
const ANNOTS: &str = "7 0 R 9 0 R 10 0 R 12 0 R 13 0 R";

fn page(annots: &str) -> String {
    format!(
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Contents 4 0 R\
         /Resources<</Font<</F1 5 0 R>>>>/Annots[{annots}]>>"
    )
}

fn acro(fields: &str, more: &str) -> String {
    format!("<</Fields[{fields}]/SigFlags 3/DR<</Font<</F1 5 0 R>>>>/DA(/F1 12 Tf 0 g){more}>>")
}

/// What `First` says of the sample with an update of these objects.
fn after(objects: &[(u32, String)]) -> SigReport {
    let mut b = Builder::resume(sample());
    let mut size = 17;
    for (id, body) in objects {
        b.obj(*id, body);
        size = size.max(id + 1);
    }
    b.finish(1, size, None);
    of(&verified(&b.data), "First").clone()
}

fn refused_with(report: &SigReport, kind: ChangeKind) {
    assert_eq!(report.later, Later::NotAllowed, "{:?}", report.changes);
    assert!(kinds(report).contains(&kind), "{:?}", report.changes);
}

#[test]
fn a_field_that_another_change_claims_is_still_looked_at() {
    let twin = "<</Type/Annot/Subtype/Widget/FT/Tx/T(total)/V(9999)/Rect[72 500 272 520]/F 4/AP<</N 21 0 R>>>>";
    let dss = "<</Type/Catalog/Pages 2 0 R/AcroForm 6 0 R/DSS<</Certs[20 0 R]>>>>";
    let lists = |fields: &str, annots: &str| {
        vec![
            (1, dss.to_owned()),
            (3, page(&format!("{ANNOTS}{annots}"))),
            (6, acro(&format!("{FIELDS}{fields}"), "")),
            (20, twin.to_owned()),
            (21, LOOK.to_owned()),
        ]
    };
    for (fields, annots) in [(" 20 0 R", " 20 0 R"), (" 20 0 R", ""), ("", " 20 0 R")] {
        refused_with(&after(&lists(fields, annots)), ChangeKind::Other);
    }
    // Hidden below a new signature field that is allowed by itself, and named by no list.
    let mut nested = lists(" 22 0 R", "");
    nested.push((22, "<</FT/Sig/T(new)/Kids[20 0 R]/V 23 0 R>>".to_owned()));
    nested.push((23, "<</Type/Sig/SubFilter/ETSI.CAdES.detached>>".to_owned()));
    refused_with(&after(&nested), ChangeKind::Other);
    // The store of validation data alone is fine.
    let store = after(&[(1, dss.into()), (20, "<<>>".into())]);
    assert_eq!(
        (store.later, kinds(&store)),
        (Later::Allowed, vec![ChangeKind::Dss])
    );
}

/// A new signature field `zz` with this value and widget.
fn stamp(value: &str, widget: &str) -> SigReport {
    let mut objects = vec![
        (3, page(&format!("{ANNOTS} 20 0 R"))),
        (6, acro(&format!("{FIELDS} 20 0 R"), "")),
        (
            20,
            format!("<</Type/Annot/Subtype/Widget/FT/Sig/T(zz)/V 22 0 R/P 3 0 R{widget}>>"),
        ),
        (22, format!("<</Type/DocTimeStamp{value}>>")),
    ];
    if widget.contains("21 0 R") {
        objects.push((21, LOOK.into()));
    }
    after(&objects)
}

#[test]
fn a_time_stamp_beside_a_lock_is_real_and_unseen() {
    const REAL: &str = "/SubFilter/ETSI.RFC3161/Contents<00>/ByteRange[0 1 2 3]";
    const NOWHERE: &str = "/Rect[0 0 0 0]";
    for widget in [
        NOWHERE,
        "/Rect[0 0 0 0]/F 132/AP<</N 21 0 R>>",
        "/Rect[72 500 272 520]/F 2",
        "/Rect[72 500 272 520]/F 36",
    ] {
        let report = stamp(REAL, widget);
        assert_eq!(
            (report.later, kinds(&report)),
            (Later::Allowed, vec![ChangeKind::TimeStamp]),
            "{widget}: {:?}",
            report.changes
        );
    }
    for widget in [
        "/Rect[72 500 272 520]/F 4/AP<</N 21 0 R>>",
        "/Rect[72 500 272 520]",
        "/Rect[72 500 272 520]/F 288",
        "/Rect[72 500 272 520]/F 2/AP<</N 21 0 R>>",
        "/Rect[72 500 72 520]/AP<</N 21 0 R>>",
        "/AP<</N 21 0 R>>",
        "/Rect[0 0 0]",
    ] {
        refused_with(&stamp(REAL, widget), ChangeKind::LockedField);
    }
    for value in [
        "/SubFilter/ETSI.RFC3161",
        "/SubFilter/ETSI.RFC3161/Contents<00>",
        "/SubFilter/ETSI.RFC3161/ByteRange[0 1 2 3]",
        "/Contents<00>/ByteRange[0 1 2 3]",
    ] {
        refused_with(&stamp(value, NOWHERE), ChangeKind::LockedField);
    }
}

#[test]
fn the_form_must_not_draw_locked_fields_anew() {
    let ask = |more: &str| after(&[(6, acro(FIELDS, more))]);
    refused_with(&ask("/NeedAppearances true"), ChangeKind::LockedField);
    assert_eq!(ask("/NeedAppearances false").later, Later::Allowed);

    // `/DR` and `/DA` added to a form that had none, with a lock and without one.
    for (rule, later, kind) in [
        (
            Some(lock("All", vec![])),
            Later::NotAllowed,
            ChangeKind::LockedField,
        ),
        (None, Later::Allowed, ChangeKind::Signature),
    ] {
        let once = sign_field(&form(&["a"], &[("S", rule)]), "S").unwrap();
        let doc = Document::load_mem(&once).unwrap();
        let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
        for (key, value) in [
            ("DR", Object::from(Dictionary::new())),
            ("DA", s("/Helv 8 Tf")),
        ] {
            let out = update(&once, &[root], |d| {
                let root = d.get_dictionary_mut(root).unwrap();
                let form = root.get_mut(b"AcroForm").unwrap().as_dict_mut().unwrap();
                assert!(!form.has(key.as_bytes()));
                form.set(key, value);
            });
            let report = of(&verified(&out), "S").clone();
            assert_eq!((report.later, kinds(&report)), (later, vec![kind]), "{key}");
        }
        let out = update(&once, &[root], |d| {
            let root = d.get_dictionary_mut(root).unwrap();
            let form = root.get_mut(b"AcroForm").unwrap().as_dict_mut().unwrap();
            form.set("NeedAppearances", true);
        });
        assert_eq!(of(&verified(&out), "S").later, later);
    }
}

#[test]
fn an_object_the_signed_part_waited_for_is_reported() {
    // With and without a lock: what a signed object says changes.
    for rule in [Some(lock("Include", vec![s("a")])), None] {
        let base = form(&["a", "b"], &[("S", rule)]);
        let id = id_of(&base, "a");
        let base = update(&base, &[id], |d| {
            let field = d.get_dictionary_mut(id).unwrap();
            field.set("V", Object::Reference((900, 0)));
        });
        let once = sign_field(&base, "S").unwrap();
        let b = id_of(&once, "b");
        for generation in [0, 1] {
            let forged = update(&once, &[b], |d| {
                d.objects.insert((900, generation), s("9999"));
                d.max_id = d.max_id.max(900);
                let field = d.get_dictionary_mut(b).unwrap();
                field.set("V", Object::Reference((900, generation)));
            });
            refused_with(of(&verified(&forged), "S"), ChangeKind::Other);
        }
        // As long as nobody defines it, the reference is no fault.
        let filled = fill(&once, "b", "x").unwrap();
        assert_eq!(of(&verified(&filled), "S").later, Later::Allowed);
    }
}

#[test]
fn the_annotations_of_a_page_keep_their_order() {
    let shown = |annots: &str| after(&[(3, page(annots))]);
    refused_with(
        &shown("13 0 R 12 0 R 10 0 R 9 0 R 7 0 R"),
        ChangeKind::Other,
    );
    refused_with(
        &shown("7 0 R 9 0 R 9 0 R 10 0 R 12 0 R 13 0 R"),
        ChangeKind::Other,
    );
    let note = "<</Type/Annot/Subtype/Text/Rect[0 0 20 20]/Contents(x)>>";
    let with_note = |annots: String| after(&[(3, page(&annots)), (20, note.into())]);
    refused_with(
        &with_note(format!("{ANNOTS} 20 0 R 20 0 R")),
        ChangeKind::Other,
    );
    // A new one may be anywhere between the old ones.
    let first = with_note(format!("20 0 R {ANNOTS}"));
    assert_eq!(
        (first.later, kinds(&first)),
        (Later::Allowed, vec![ChangeKind::Comment])
    );
}

#[test]
fn a_signature_that_allows_no_changes_closes_the_form_without_perms() {
    let base = form(&["a"], &[("S", None), ("T", None)]);
    let certified = |level: u8| {
        let mut request = spec(Target::Field(id_of(&base, "S")));
        request.certify = Some(level);
        sign(&base, &request).unwrap()
    };
    let without_perms = |mut bytes: Vec<u8>| {
        let at = bytes.windows(6).rposition(|w| w == b"/Perms").unwrap();
        bytes[at..at + 6].copy_from_slice(b"/Xerms");
        bytes
    };
    let closed = Blocked::NoChanges { by: "S".into() };
    let once = certified(1);
    assert_eq!(refusal(fill(&once, "a", "x")), closed);
    assert_eq!(sign_field(&once, "T"), Err(SignError::Certified));
    let once = without_perms(once);
    assert_eq!(refusal(fill(&once, "a", "x")), closed);
    assert_eq!(
        sign_field(&once, "T"),
        Err(SignError::Locked(closed.clone()))
    );
    assert_eq!(
        sign(&once, &spec(visible())),
        Err(SignError::Locked(closed))
    );
    // Level 2 is for filling and signing.
    for once in [certified(2), without_perms(certified(2))] {
        let filled = fill(&once, "a", "x").unwrap();
        let twice = sign_field(&filled, "T").unwrap();
        assert_eq!(of(&verified(&twice), "S").later, Later::Allowed);
    }
}

#[test]
fn a_form_without_a_lock_stays_usable_whatever_is_in_its_list() {
    let base = form(&["a"], &[("S", None), ("T", None)]);
    let doc = Document::load_mem(&base).unwrap();
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    let direct = dictionary! { "T" => s("inline"), "FT" => "Tx" };
    for item in [Object::Dictionary(direct), Object::Integer(0)] {
        let odd = update(&base, &[root], |d| {
            let root = d.get_dictionary_mut(root).unwrap();
            let form = root.get_mut(b"AcroForm").unwrap().as_dict_mut().unwrap();
            let fields = form.get_mut(b"Fields").unwrap().as_array_mut().unwrap();
            fields.push(item);
        });
        let once = sign_field(&odd, "S").unwrap();
        let filled = fill(&once, "a", "x").unwrap();
        let twice = sign_field(&filled, "T").unwrap();
        assert_eq!(of(&verified(&twice), "S").later, Later::Allowed);
    }
}

#[test]
fn a_signature_that_was_taken_out_locks_nothing() {
    let rule = lock("Include", vec![s("a")]);
    let base = form(&["a", "b"], &[("S", Some(rule))]);
    let once = sign_field(&base, "S").unwrap();
    let id = id_of(&once, "S");
    let cleared = update(&once, &[id], |d| {
        d.get_dictionary_mut(id).unwrap().remove(b"V");
    });
    assert!(fill(&cleared, "a", "x").is_ok());
    assert!(sign_field(&cleared, "S").is_ok());
}

#[test]
fn the_level_beside_the_rule_of_a_reference_holds() {
    // The same length, in the signature only: the field still names both.
    let (old, new) = (
        b"/Fields[(total)(group.sum)]",
        b"/P 1/Fields[(total)]       ",
    );
    let mut bytes = sample();
    let at = bytes.windows(old.len()).rposition(|w| w == old).unwrap();
    bytes[at..at + old.len()].copy_from_slice(new);
    let lock = &entries(&bytes)[0].lock;
    assert_eq!((lock.p, lock.locks.len()), (Some(1), 2));
    let closed = Blocked::NoChanges { by: "First".into() };
    assert_eq!(sign_field(&bytes, "Second"), Err(SignError::Locked(closed)));
}

#[test]
fn all_but_a_group_leaves_the_group_open() {
    let base = with(|doc, root, page| {
        let group = doc.add_object(dictionary! { "T" => s("part2") });
        let kid = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "T" => s("x"), "Parent" => group,
            "DA" => s("/Helv 8 Tf 0 g"), "F" => 4,
            "Rect" => vec![20.into(), 20.into(), 120.into(), 40.into()],
        });
        let kids: Vec<Object> = vec![kid.into()];
        doc.get_dictionary_mut(group).unwrap().set("Kids", kids);
        let sig = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "FT" => "Sig", "T" => s("S"),
            "Rect" => vec![0.into(), 0.into(), 0.into(), 0.into()],
            "Lock" => lock("Exclude", vec![s("part2")]),
        });
        let annots: Vec<Object> = vec![kid.into(), sig.into()];
        doc.get_dictionary_mut(page).unwrap().set("Annots", annots);
        let fields: Vec<Object> = vec![group.into(), sig.into()];
        let form = dictionary! { "Fields" => fields };
        doc.get_dictionary_mut(root).unwrap().set("AcroForm", form);
    });
    let once = sign_field(&base, "S").unwrap();
    let filled = fill(&once, "part2.x", "x").unwrap();
    assert_eq!(of(&verified(&filled), "S").later, Later::Allowed);
}
