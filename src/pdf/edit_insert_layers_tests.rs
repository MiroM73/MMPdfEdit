//! Insert Pages and Replace Pages carry the layers of the pages (#207): a layer that the source
//! hides stays hidden in the target, the layers of the target keep their state, nothing of the
//! structure tree of the old file is copied. The result is read back with lopdf and rendered with
//! PDFium (compared with the source, pixel by pixel).

use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};

use super::insert_tests::set_of;
use super::merge_carry_tests::{pages_of, paint};
use super::merge_tests::{catalog_of, set_in, set_in_catalog};
use super::tests::{document, font, look, saved, session, whole};
use super::*;
use crate::pdf::marks::{Mark, MarkKind, MarkLook, Place};

#[derive(Clone, Copy, PartialEq)]
enum Hide {
    Nothing,
    Off,
    BaseOff,
}

/// One page: a blue square in the layer "Notes" (hidden as `hide` says) and a red one outside it.
/// `order`: the file lists the layer in `/Order`.
fn layered(hide: Hide, order: bool) -> Vec<u8> {
    let mut doc = document(1, 0);
    let page = pages_of(&doc)[0];
    let ocg =
        doc.add_object(dictionary! { "Type" => "OCG", "Name" => Object::string_literal("Notes") });
    paint(
        &mut doc,
        page,
        "/OC /L1 BDC 0 0 1 rg 20 20 100 100 re f EMC 1 0 0 rg 150 20 50 50 re f",
        dictionary! { "Properties" => dictionary! { "L1" => ocg } },
    );
    let mut config = Dictionary::new();
    if order {
        config.set("Order", vec![Object::from(ocg)]);
    }
    match hide {
        Hide::Nothing => {}
        Hide::Off => config.set("OFF", vec![Object::from(ocg)]),
        Hide::BaseOff => config.set("BaseState", "OFF"),
    }
    set_in_catalog(
        &mut doc,
        "OCProperties",
        dictionary! { "OCGs" => vec![ocg.into()], "D" => config },
    );
    saved(doc)
}

fn load(bytes: &[u8]) -> Document {
    Document::load_mem(bytes).unwrap()
}

fn deref_dict(doc: &Document, value: Option<&Object>) -> Option<Dictionary> {
    doc.dereference(value?).ok()?.1.as_dict().ok().cloned()
}

fn properties(doc: &Document) -> Option<Dictionary> {
    let catalog = doc.get_dictionary(catalog_of(doc)).unwrap();
    deref_dict(doc, catalog.get(b"OCProperties").ok())
}

fn config(doc: &Document) -> Dictionary {
    let props = properties(doc).expect("OCProperties");
    deref_dict(doc, props.get(b"D").ok()).expect("/D")
}

fn ids(doc: &Document, dict: &Dictionary, key: &[u8]) -> Vec<ObjectId> {
    match dict
        .get(key)
        .and_then(|o| doc.dereference(o).map(|(_, o)| o))
    {
        Ok(Object::Array(items)) => items.iter().filter_map(|o| o.as_reference().ok()).collect(),
        _ => Vec::new(),
    }
}

fn layers_of(bytes: &[u8]) -> Vec<ObjectId> {
    let doc = load(bytes);
    properties(&doc).map_or_else(Vec::new, |p| ids(&doc, &p, b"OCGs"))
}

fn insert(set: &std::sync::Arc<ImportSet>, at: usize) -> PageOp {
    PageOp::Insert {
        set: set.clone(),
        at,
    }
}

fn bare(bytes: &[u8], page: usize) -> Option<Vec<u8>> {
    look(bytes, None, page).map(|seen| seen.bare)
}

/// The inserted page looks like the source, the page of the target that was there before too.
fn same_looks(source: &[u8], target: &[u8], out: &[u8], inserted: usize, kept: usize) {
    if let (Some(a), Some(b)) = (bare(source, 0), bare(out, inserted)) {
        assert_eq!(a, b, "the inserted page looks like its source");
    }
    if let (Some(a), Some(b)) = (bare(target, 0), bare(out, kept)) {
        assert_eq!(a, b, "the page of the target looks as before");
    }
}

#[test]
fn a_hidden_layer_stays_hidden_after_insert_and_after_replace() {
    for hide in [Hide::Off, Hide::BaseOff] {
        let source = layered(hide, true);
        let target = saved(document(2, 0));
        let set = set_of(&source, &[0]);
        // Insert.
        let mut s = session(&target, None);
        s.apply_pages(&insert(&set, 1)).unwrap();
        let out = whole(&mut s);
        let doc = load(&out);
        assert_eq!(layers_of(&out).len(), 1);
        assert_eq!(ids(&doc, &config(&doc), b"OFF").len(), 1);
        same_looks(&source, &target, &out, 1, 0);
        if let (Some(hidden), Some(shown)) =
            (bare(&source, 0), bare(&layered(Hide::Nothing, true), 0))
        {
            assert_ne!(hidden, shown, "the layer really hides something");
        }
        // The saved file is the same after another round.
        let mut again = session(&out, None);
        assert!(again.tail().unwrap().bytes.is_empty());
        // Replace.
        let mut s = session(&target, None);
        s.apply_pages(&PageOp::Replace {
            targets: vec![(0, 0)],
            set: set.clone(),
        })
        .unwrap();
        let out = whole(&mut s);
        assert_eq!(layers_of(&out).len(), 1);
        if let (Some(a), Some(b)) = (bare(&source, 0), bare(&out, 0)) {
            assert_eq!(a, b, "the replacement looks like its source");
        }
    }
}

#[test]
fn the_layers_of_the_target_keep_their_state_in_every_base_state() {
    for own in [Hide::Nothing, Hide::Off, Hide::BaseOff] {
        for inserted in [Hide::Nothing, Hide::Off, Hide::BaseOff] {
            let source = layered(inserted, true);
            let target = layered(own, true);
            let mut s = session(&target, None);
            s.apply_pages(&insert(&set_of(&source, &[0]), 1)).unwrap();
            let out = whole(&mut s);
            let doc = load(&out);
            assert_eq!(layers_of(&out).len(), 2);
            let config = config(&doc);
            // Its own layer is where it was: the order starts with it and lists the new one after.
            assert_eq!(ids(&doc, &config, b"Order").len(), 2);
            let layers = layers_of(&out);
            let hidden = ids(&doc, &config, b"OFF");
            assert_eq!(
                hidden.contains(&layers[0]),
                own == Hide::Off,
                "own layer {}",
                own == Hide::Off
            );
            assert_eq!(hidden.contains(&layers[1]), inserted != Hide::Nothing);
            // A target whose base state is off shows what the source shows.
            let on = ids(&doc, &config, b"ON");
            assert_eq!(on.contains(&layers[1]), inserted == Hide::Nothing);
            same_looks(&source, &target, &out, 1, 0);
        }
    }
}

#[test]
fn a_target_without_layers_or_without_an_order_is_not_given_one_by_mistake() {
    // No layers: the properties are made; an order only when the source has one.
    for order in [true, false] {
        let source = layered(Hide::Off, order);
        let mut s = session(&saved(document(1, 0)), None);
        s.apply_pages(&insert(&set_of(&source, &[0]), 1)).unwrap();
        let out = whole(&mut s);
        let doc = load(&out);
        assert_eq!(layers_of(&out).len(), 1);
        assert_eq!(config(&doc).has(b"Order"), order);
    }
    // Layers but no order: an order would leave the layer of the target out of the list.
    let target = layered(Hide::Nothing, false);
    let mut s = session(&target, None);
    s.apply_pages(&insert(&set_of(&layered(Hide::Off, true), &[0]), 1))
        .unwrap();
    let out = whole(&mut s);
    assert_eq!(layers_of(&out).len(), 2);
    assert!(!config(&load(&out)).has(b"Order"));
}

/// A target whose `/OCProperties`, `/D` and every list are objects of their own.
fn indirect_target() -> Vec<u8> {
    let mut doc = document(1, 0);
    let ocg =
        doc.add_object(dictionary! { "Type" => "OCG", "Name" => Object::string_literal("Own") });
    let order = doc.add_object(vec![Object::from(ocg)]);
    let off = doc.add_object(vec![Object::from(ocg)]);
    let on = doc.add_object(Vec::<Object>::new());
    let config = doc.add_object(dictionary! {
        "BaseState" => "ON", "Order" => order, "OFF" => off, "ON" => on,
    });
    let list = doc.add_object(vec![Object::from(ocg)]);
    let props = doc.add_object(dictionary! { "OCGs" => list, "D" => config });
    set_in_catalog(&mut doc, "OCProperties", props);
    saved(doc)
}

#[test]
fn indirect_properties_are_merged_too() {
    let source = layered(Hide::Off, true);
    let target = indirect_target();
    let mut s = session(&target, None);
    s.apply_pages(&insert(&set_of(&source, &[0]), 1)).unwrap();
    let out = whole(&mut s);
    let doc = load(&out);
    let layers = layers_of(&out);
    assert_eq!(layers.len(), 2);
    let config = config(&doc);
    assert_eq!(ids(&doc, &config, b"Order").len(), 2);
    // The own layer is hidden still, the new one hidden by its source.
    let hidden = ids(&doc, &config, b"OFF");
    assert!(hidden.contains(&layers[0]) && hidden.contains(&layers[1]));
    same_looks(&source, &target, &out, 1, 0);
}

#[test]
fn undo_and_delete_leave_no_trace_of_the_inserted_layers() {
    let target = layered(Hide::Nothing, true);
    let mut s = session(&target, None);
    let before = s.page_state().clone();
    s.apply_pages(&insert(&set_of(&layered(Hide::Off, true), &[0]), 1))
        .unwrap();
    let out = whole(&mut s);
    assert_eq!(layers_of(&out).len(), 2);
    // Undo: nothing is written.
    s.apply_pages(&PageOp::Set(before)).unwrap();
    assert!(s.tail().unwrap().bytes.is_empty());
    // Redo, then the pages are taken out again: the catalog is written without them.
    let mut s = session(&target, None);
    s.apply_pages(&insert(&set_of(&layered(Hide::Off, true), &[0]), 1))
        .unwrap();
    s.apply_pages(&PageOp::Delete { pages: vec![1] }).unwrap();
    s.apply_pages(&PageOp::Blank { at: 0 }).unwrap();
    let out = whole(&mut s);
    assert_eq!(layers_of(&out).len(), 1);
    let doc = load(&out);
    assert!(ids(&doc, &config(&doc), b"OFF").is_empty());
}

/// A square comment in the layer `ocg` of its document.
fn commented() -> Vec<u8> {
    let mut doc = document(1, 0);
    let page = pages_of(&doc)[0];
    let ocg =
        doc.add_object(dictionary! { "Type" => "OCG", "Name" => Object::string_literal("C") });
    let square = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Square", "OC" => ocg,
        "Rect" => vec![10.into(), 10.into(), 60.into(), 40.into()],
        "Contents" => Object::string_literal("hidden comment"),
    });
    set_in(&mut doc, page, "Annots", vec![Object::from(square)]);
    set_in_catalog(
        &mut doc,
        "OCProperties",
        dictionary! {
            "OCGs" => vec![ocg.into()],
            "D" => dictionary! { "OFF" => vec![Object::from(ocg)] },
        },
    );
    saved(doc)
}

#[test]
fn a_kept_comment_in_a_hidden_layer_stays_hidden() {
    let current = commented();
    let mut set = (*set_of(&saved(document(1, 0)), &[0])).clone();
    set.adopt_annotations(&Source::open(&current, None).unwrap(), &[Some(0)]);
    assert_eq!(set.layers.layers.len(), 1);
    assert_eq!(set.layers.hidden.len(), 1);
    let mut s = session(&current, None);
    s.apply_pages(&PageOp::Replace {
        targets: vec![(0, 0)],
        set: std::sync::Arc::new(set),
    })
    .unwrap();
    let out = whole(&mut s);
    let doc = load(&out);
    let page = pages_of(&doc)[0];
    let annots = doc
        .get_dictionary(page)
        .unwrap()
        .get(b"Annots")
        .and_then(|a| doc.dereference(a).map(|(_, a)| a.clone()))
        .unwrap();
    let Object::Array(annots) = annots else {
        panic!("annotations");
    };
    let annot = deref_dict(&doc, annots.first()).expect("the comment is kept");
    let layer = annot.get(b"OC").unwrap().as_reference().unwrap();
    assert!(layers_of(&out).contains(&layer), "listed");
    assert!(ids(&doc, &config(&doc), b"OFF").contains(&layer), "hidden");
}

fn watermark(text: &str) -> Mark {
    Mark {
        look: std::sync::Arc::new(MarkLook {
            kind: MarkKind::Watermark,
            font: font(),
            size: 40,
            color: [0, 0, 0],
            opacity: 100,
            margin: [0, 0],
            angle: 0,
            behind: false,
            image: None,
        }),
        texts: vec![(Place::Middle, text.to_owned())],
    }
}

#[test]
fn a_watermark_of_the_same_session_and_a_tagged_layer_of_an_inserted_page_live_together() {
    let source = layered(Hide::Off, true);
    let mut s = session(&saved(document(2, 0)), None);
    s.apply_pages(&insert(&set_of(&source, &[0]), 1)).unwrap();
    s.apply_pages(&PageOp::Mark {
        marks: vec![(0, watermark("WMARK"))],
        replace: false,
    })
    .unwrap();
    let out = whole(&mut s);
    let doc = load(&out);
    let layers = layers_of(&out);
    assert_eq!(layers.len(), 2, "the layer of the page and the watermark");
    let config = config(&doc);
    assert_eq!(ids(&doc, &config, b"OFF").len(), 1);
    assert_eq!(ids(&doc, &config, b"ON").len(), 1);
    if let (Some(a), Some(b)) = (bare(&source, 0), bare(&out, 1)) {
        assert_eq!(a, b);
    }
}

/// The layer of a watermark that a page brings along, hidden by its source.
fn tagged_and_hidden() -> Vec<u8> {
    let mut doc = document(1, 0);
    let page = pages_of(&doc)[0];
    let ocg = doc.add_object(dictionary! {
        "Type" => "OCG", "Name" => Object::string_literal("Watermark"),
        "MMPdfEditMark" => "Watermark",
    });
    paint(
        &mut doc,
        page,
        "/OC /L1 BDC 0 0 1 rg 20 20 100 100 re f EMC",
        dictionary! { "Properties" => dictionary! { "L1" => ocg } },
    );
    set_in_catalog(
        &mut doc,
        "OCProperties",
        dictionary! {
            "OCGs" => vec![ocg.into()],
            "D" => dictionary! { "OFF" => vec![Object::from(ocg)] },
        },
    );
    saved(doc)
}

#[test]
fn marks_are_added_and_taken_off_with_two_layers_of_one_kind() {
    let mut s = session(&saved(document(1, 0)), None);
    s.apply_pages(&insert(&set_of(&tagged_and_hidden(), &[0]), 1))
        .unwrap();
    let first = whole(&mut s);
    assert_eq!(layers_of(&first).len(), 1);
    // After the save and reopening: a new watermark does not go into the hidden layer.
    let mut s = session(&first, None);
    s.apply_pages(&PageOp::Mark {
        marks: vec![(0, watermark("WMARK"))],
        replace: false,
    })
    .unwrap();
    let second = whole(&mut s);
    let doc = load(&second);
    let layers = layers_of(&second);
    assert_eq!(layers.len(), 2);
    assert!(!ids(&doc, &config(&doc), b"OFF").contains(&layers[1]));
    // And it comes off again.
    let mut s = session(&second, None);
    s.apply_pages(&PageOp::Unmark {
        pages: vec![0],
        kinds: MarkKind::Watermark.bit(),
    })
    .unwrap();
    let third = whole(&mut s);
    let pages = load(&third).get_pages().len();
    assert_eq!(pages, 2);
}

#[test]
fn a_copy_of_an_inserted_page_keeps_the_layer_listed_and_hidden() {
    let source = layered(Hide::Off, true);
    let mut s = session(&saved(document(1, 0)), None);
    s.apply_pages(&insert(&set_of(&source, &[0]), 1)).unwrap();
    let slot = s.slot_at(1).unwrap();
    s.apply_pages(&PageOp::Duplicate {
        pages: vec![slot],
        at: 2,
        prefix: "dup".into(),
    })
    .unwrap();
    let out = whole(&mut s);
    assert_eq!(layers_of(&out).len(), 1);
    for page in [1, 2] {
        if let (Some(a), Some(b)) = (bare(&source, 0), bare(&out, page)) {
            assert_eq!(a, b, "page {page}");
        }
    }
    // The original goes: the copy lives on its objects and its layer.
    s.apply_pages(&PageOp::Delete { pages: vec![1] }).unwrap();
    let out = whole(&mut s);
    assert_eq!(layers_of(&out).len(), 1);
    if let (Some(a), Some(b)) = (bare(&source, 0), bare(&out, 1)) {
        assert_eq!(a, b);
    }
}

#[test]
fn the_numbers_into_the_structure_tree_of_the_old_file_are_not_copied() {
    let mut doc = document(1, 0);
    let page = pages_of(&doc)[0];
    let mut form = Stream::new(
        dictionary! { "Type" => "XObject", "Subtype" => "Form", "StructParents" => 4,
        "BBox" => vec![0.into(), 0.into(), 10.into(), 10.into()] },
        b"0 0 5 5 re f".to_vec(),
    );
    form.allows_compression = false;
    let form = doc.add_object(form);
    let image = doc.add_object(Stream::new(
        dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => 1, "Height" => 1,
        "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8, "StructParent" => 7 },
        vec![0],
    ));
    paint(
        &mut doc,
        page,
        "/F1 Do /I1 Do",
        dictionary! { "XObject" => dictionary! { "F1" => form, "I1" => image } },
    );
    set_in(&mut doc, page, "StructParents", 3);
    let set = set_of(&saved(doc), &[0]);
    assert!(!set.pages[0].dict.has(b"StructParents"));
    let carried: Vec<_> = set
        .objects
        .values()
        .filter_map(|o| match o {
            Object::Stream(s) => Some(&s.dict),
            Object::Dictionary(d) => Some(d),
            _ => None,
        })
        .collect();
    assert!(carried.len() >= 2);
    for dict in carried {
        assert!(!dict.has(b"StructParents") && !dict.has(b"StructParent"));
    }
}
