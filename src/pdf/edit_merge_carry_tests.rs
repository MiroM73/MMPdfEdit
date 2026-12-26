//! Merge Files carries layers and attachments (#203). The sources are made with lopdf; the result
//! is read back with lopdf and, for layers, rendered with PDFium before and after. The structure
//! tree has its own file (`edit_merge_tags_tests.rs`).

use lopdf::{Dictionary, Document, Object, ObjectId, Permissions, Stream, dictionary};

use super::merge_tests::{
    assert_closed, catalog_of, form_source, linked, merged_all, merged_of, set_in, set_in_catalog,
};
use super::tests::{document, encrypted_with, look, saved};
use super::*;

pub(super) fn pages_of(doc: &Document) -> Vec<ObjectId> {
    doc.get_pages().into_values().collect()
}

/// Content and resources of a page.
pub(super) fn paint(doc: &mut Document, page: ObjectId, text: &str, resources: Dictionary) {
    let content = doc.add_object(Stream::new(Dictionary::new(), text.as_bytes().to_vec()));
    set_in(doc, page, "Contents", content);
    set_in(doc, page, "Resources", resources);
}

#[derive(Clone, Copy, PartialEq)]
enum Hide {
    Nothing,
    Off,
    BaseOff,
}

/// One page: a blue square in the layer "Notes" (hidden as `hide` says) and a red one outside it.
fn layered(hide: Hide) -> Vec<u8> {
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
    let mut config = dictionary! { "Order" => vec![ocg.into()] };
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

fn properties(doc: &Document) -> Option<Dictionary> {
    let catalog = doc.get_dictionary(catalog_of(doc)).unwrap();
    doc.dereference(catalog.get(b"OCProperties").ok()?)
        .ok()?
        .1
        .as_dict()
        .ok()
        .cloned()
}

fn config(doc: &Document) -> Dictionary {
    let props = properties(doc).expect("OCProperties");
    doc.dereference(props.get(b"D").unwrap())
        .unwrap()
        .1
        .as_dict()
        .unwrap()
        .clone()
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

#[test]
fn a_hidden_layer_stays_hidden_after_the_merge() {
    for hide in [Hide::Off, Hide::BaseOff] {
        let source = layered(hide);
        let out = merged_all(&[&source, &source]);
        assert_closed(&out, 2);
        let doc = load(&out);
        let props = properties(&doc).unwrap();
        assert_eq!(ids(&doc, &props, b"OCGs").len(), 2);
        let config = config(&doc);
        assert_eq!(ids(&doc, &config, b"OFF").len(), 2);
        assert_eq!(config.get(b"BaseState").unwrap().as_name().unwrap(), b"ON");
        let (Some(before), Some(after)) = (look(&source, None, 0), look(&out, None, 1)) else {
            continue;
        };
        assert_eq!(before.bare, after.bare, "looks the same");
        let shown = look(&layered(Hide::Nothing), None, 0).unwrap();
        assert_ne!(shown.bare, before.bare, "the layer really hides something");
    }
}

#[test]
fn the_state_of_one_source_does_not_hide_the_layers_of_another() {
    let hidden = layered(Hide::BaseOff);
    let shown = layered(Hide::Nothing);
    let out = merged_all(&[&hidden, &shown]);
    let doc = load(&out);
    let props = properties(&doc).unwrap();
    let layers = ids(&doc, &props, b"OCGs");
    let off = ids(&doc, &config(&doc), b"OFF");
    assert_eq!((layers.len(), off.len()), (2, 1));
    assert_eq!(off[0], layers[0]);
    if let (Some(a), Some(b)) = (look(&shown, None, 0), look(&out, None, 1)) {
        assert_eq!(a.bare, b.bare);
    }
    // Two sources with an order: each under the name of its file.
    let order = config(&doc)
        .get(b"Order")
        .unwrap()
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(order.len(), 2);
    assert!(matches!(
        order[0].as_array().unwrap()[0],
        Object::String(..)
    ));
}

#[test]
fn a_page_taken_twice_has_one_layer_not_two() {
    let source = layered(Hide::Off);
    let out = merged_of(&[(&source, &[0, 0, 0])]);
    assert_closed(&out, 3);
    let doc = load(&out);
    let props = properties(&doc).unwrap();
    assert_eq!(ids(&doc, &props, b"OCGs").len(), 1);
    assert_eq!(ids(&doc, &config(&doc), b"OFF").len(), 1);
    // Every page names the one layer.
    let layer = ids(&doc, &props, b"OCGs")[0];
    for page in pages_of(&doc) {
        let resources = doc
            .get_dictionary(page)
            .unwrap()
            .get(b"Resources")
            .unwrap()
            .as_dict()
            .unwrap();
        let named = resources.get(b"Properties").unwrap().as_dict().unwrap();
        assert_eq!(named.get(b"L1").unwrap().as_reference().unwrap(), layer);
    }
    if let (Some(a), Some(b)) = (look(&source, None, 0), look(&out, None, 2)) {
        assert_eq!(a.bare, b.bare);
    }
}

#[test]
fn a_membership_dictionary_and_a_form_xobject_hide_with_their_layer() {
    let mut doc = document(1, 0);
    let page = pages_of(&doc)[0];
    let ocg =
        doc.add_object(dictionary! { "Type" => "OCG", "Name" => Object::string_literal("A") });
    let other =
        doc.add_object(dictionary! { "Type" => "OCG", "Name" => Object::string_literal("B") });
    let member = doc.add_object(
        dictionary! { "Type" => "OCMD", "OCGs" => vec![ocg.into(), other.into()], "P" => "AllOn" },
    );
    let form = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form", "OC" => other,
            "BBox" => vec![0.into(), 0.into(), 300.into(), 200.into()],
        },
        b"0 1 0 rg 0 0 50 50 re f".to_vec(),
    ));
    paint(
        &mut doc,
        page,
        "/OC /M BDC 0 0 1 rg 20 20 100 100 re f EMC /Fm Do",
        dictionary! {
            "Properties" => dictionary! { "M" => member },
            "XObject" => dictionary! { "Fm" => form },
        },
    );
    set_in_catalog(
        &mut doc,
        "OCProperties",
        dictionary! {
            "OCGs" => vec![ocg.into(), other.into()],
            "D" => dictionary! { "OFF" => vec![other.into()], "Locked" => vec![ocg.into()] },
        },
    );
    let source = saved(doc);
    let out = merged_all(&[&source, &source]);
    assert_closed(&out, 2);
    let doc = load(&out);
    let config = config(&doc);
    assert_eq!(ids(&doc, &config, b"OFF").len(), 2);
    assert_eq!(ids(&doc, &config, b"Locked").len(), 2);
    assert_eq!(ids(&doc, &properties(&doc).unwrap(), b"OCGs").len(), 4);
    if let (Some(a), Some(b)) = (look(&source, None, 0), look(&out, None, 1)) {
        assert_eq!(a.bare, b.bare);
    }
}

/// Every link and field of a file hidden through a layer.
fn hide_annotations(bytes: &[u8]) -> Vec<u8> {
    let mut doc = load(bytes);
    let ocg =
        doc.add_object(dictionary! { "Type" => "OCG", "Name" => Object::string_literal("H") });
    let annots: Vec<ObjectId> = doc
        .objects
        .iter()
        .filter(|(_, o)| {
            o.as_dict()
                .ok()
                .and_then(|d| d.get(b"Subtype").ok()?.as_name().ok())
                .is_some_and(|s| s == b"Link" || s == b"Widget")
        })
        .map(|(id, _)| *id)
        .collect();
    for id in annots {
        set_in(&mut doc, id, "OC", ocg);
    }
    set_in_catalog(
        &mut doc,
        "OCProperties",
        dictionary! { "OCGs" => vec![ocg.into()], "D" => dictionary! { "OFF" => vec![ocg.into()] } },
    );
    saved(doc)
}

#[test]
fn hidden_links_and_fields_stay_hidden() {
    for source in [
        hide_annotations(&linked()),
        hide_annotations(&form_source("Helvetica")),
    ] {
        let out = merged_all(&[&source]);
        let doc = load(&out);
        let off = ids(&doc, &config(&doc), b"OFF");
        assert_eq!(off.len(), 1);
        let mut seen = 0;
        for object in doc.objects.values() {
            let Ok(dict) = object.as_dict() else { continue };
            let kind = dict.get(b"Subtype").ok().and_then(|s| s.as_name().ok());
            if matches!(kind, Some(b"Link" | b"Widget")) {
                assert_eq!(dict.get(b"OC").unwrap().as_reference().unwrap(), off[0]);
                seen += 1;
            }
        }
        assert!(seen > 0);
    }
}

#[test]
fn a_source_without_layers_changes_nothing_and_a_damaged_one_is_left_out() {
    let plain = saved(document(2, 0));
    let out = merged_all(&[&plain, &plain]);
    let doc = load(&out);
    let catalog = doc.get_dictionary(catalog_of(&doc)).unwrap();
    for key in [
        "OCProperties",
        "Names",
        "MarkInfo",
        "StructTreeRoot",
        "Lang",
    ] {
        assert!(!catalog.has(key.as_bytes()), "{key}");
    }
    // One source with layers and one without: the layers stay, the page of the other is as it was.
    let layers = layered(Hide::Off);
    let out = merged_all(&[&plain, &layers]);
    assert_eq!(ids(&load(&out), &config(&load(&out)), b"OFF").len(), 1);
    // Damaged properties: lists that lead nowhere, a configuration that is not one, a cycle.
    let mut doc = load(&layers);
    let ocg = doc.objects.iter().find_map(|(id, o)| {
        (o.as_dict().ok()?.get(b"Type").ok()?.as_name().ok()? == b"OCG").then_some(*id)
    });
    let ocg = ocg.unwrap();
    let cycle = doc.new_object_id();
    doc.objects
        .insert(cycle, Object::Array(vec![cycle.into(), ocg.into()]));
    set_in_catalog(
        &mut doc,
        "OCProperties",
        dictionary! {
            "OCGs" => vec![(9999, 0).into(), Object::Null, 7.into(), ocg.into()],
            "D" => dictionary! {
                "OFF" => cycle, "ON" => 3, "Order" => vec![cycle.into(), Object::Null],
                "RBGroups" => vec![vec![ocg.into()].into(), 4.into()], "AS" => vec![5.into(), Object::Null],
            },
        },
    );
    let out = merged_all(&[&saved(doc)]);
    assert_closed(&out, 1);
    let mut doc = load(&layers);
    set_in_catalog(&mut doc, "OCProperties", 5);
    assert_closed(&merged_all(&[&saved(doc)]), 1);
}

#[test]
fn automatic_states_and_radio_groups_are_reduced_to_the_layers_that_came_along() {
    let mut doc = document(2, 0);
    let pages = pages_of(&doc);
    let (a, b) = (
        doc.add_object(dictionary! { "Type" => "OCG", "Name" => Object::string_literal("A") }),
        doc.add_object(dictionary! { "Type" => "OCG", "Name" => Object::string_literal("B") }),
    );
    paint(
        &mut doc,
        pages[0],
        "/OC /A BDC 0 0 1 rg 20 20 10 10 re f EMC",
        dictionary! { "Properties" => dictionary! { "A" => a } },
    );
    paint(
        &mut doc,
        pages[1],
        "/OC /B BDC 0 0 1 rg 20 20 10 10 re f EMC",
        dictionary! { "Properties" => dictionary! { "B" => b } },
    );
    set_in_catalog(
        &mut doc,
        "OCProperties",
        dictionary! {
            "OCGs" => vec![a.into(), b.into()],
            "D" => dictionary! {
                "RBGroups" => vec![vec![a.into(), b.into()].into()],
                "AS" => vec![dictionary! {
                    "Event" => "Print", "Category" => vec!["Print".into()],
                    "OCGs" => vec![a.into(), b.into()],
                }.into()],
                "Order" => vec![Object::string_literal("Group"), a.into(), vec![b.into()].into()],
            },
        },
    );
    let source = saved(doc);
    let one = merged_of(&[(&source, &[0])]);
    let doc = load(&one);
    let config = config(&doc);
    assert!(!config.has(b"RBGroups"), "a group of one is no group");
    let auto = config.get(b"AS").unwrap().as_array().unwrap();
    assert_eq!(
        auto[0]
            .as_dict()
            .unwrap()
            .get(b"OCGs")
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let order = config.get(b"Order").unwrap().as_array().unwrap();
    assert_eq!(
        order.len(),
        2,
        "the label and the layer, the empty branch is gone: {order:?}"
    );
    let both = load(&merged_of(&[(&source, &[0, 1])]));
    assert_eq!(config_of_groups(&both), 1);
}

fn config_of_groups(doc: &Document) -> usize {
    config(doc)
        .get(b"RBGroups")
        .unwrap()
        .as_array()
        .unwrap()
        .len()
}

// ---------------------------------------------------------------- attachments

/// A document with attachments `(name, data)`; `kids` puts them into a tree with `/Kids`.
pub(super) fn attach(doc: &mut Document, files: &[(&str, &[u8])], kids: bool) {
    let mut entries = Vec::new();
    for (name, data) in files {
        let stream = doc.add_object(Stream::new(
            dictionary! { "Type" => "EmbeddedFile", "Params" => dictionary! { "Size" => data.len() as i64 } },
            data.to_vec(),
        ));
        let spec = doc.add_object(dictionary! {
            "Type" => "Filespec", "F" => crate::pdf::edit::info::encode_text(name),
            "UF" => crate::pdf::edit::info::encode_text(name), "Desc" => Object::string_literal("d"),
            "EF" => dictionary! { "F" => stream }, "CI" => 1,
        });
        entries.push((crate::pdf::edit::info::encode_text(name), spec));
    }
    let tree = if kids {
        let leaves: Vec<Object> = entries
            .into_iter()
            .map(|(key, spec)| {
                doc.add_object(dictionary! { "Names" => vec![key, spec.into()] })
                    .into()
            })
            .collect();
        dictionary! { "Kids" => leaves }
    } else {
        let mut names = Vec::new();
        for (key, spec) in entries {
            names.push(key);
            names.push(spec.into());
        }
        dictionary! { "Names" => names }
    };
    set_in_catalog(doc, "Names", dictionary! { "EmbeddedFiles" => tree });
}

fn with_files(files: &[(&str, &[u8])], kids: bool) -> Vec<u8> {
    let mut doc = document(1, 0);
    attach(&mut doc, files, kids);
    saved(doc)
}

/// `(key, F, UF, data)` of every attachment of a file, in the order of the tree.
fn attachments_of(bytes: &[u8]) -> Vec<(Vec<u8>, String, String, Vec<u8>)> {
    let doc = load(bytes);
    let catalog = doc.get_dictionary(catalog_of(&doc)).unwrap();
    let names = doc
        .dereference(catalog.get(b"Names").unwrap())
        .unwrap()
        .1
        .as_dict()
        .unwrap();
    let tree = names.get(b"EmbeddedFiles").unwrap().as_dict().unwrap();
    let list = tree.get(b"Names").unwrap().as_array().unwrap();
    let text = |dict: &Dictionary, key: &[u8]| match dict.get(key) {
        Ok(Object::String(b, _)) => crate::pdf::edit::info::decode_text(b),
        _ => String::new(),
    };
    list.chunks(2)
        .map(|pair| {
            let Object::String(key, _) = &pair[0] else {
                panic!("key")
            };
            let spec = doc.dereference(&pair[1]).unwrap().1.as_dict().unwrap();
            assert_eq!(spec.get(b"Type").unwrap().as_name().unwrap(), b"Filespec");
            let embedded = spec.get(b"EF").unwrap().as_dict().unwrap();
            let stream = doc.dereference(embedded.get(b"F").unwrap()).unwrap().1;
            let Object::Stream(stream) = stream else {
                panic!("stream")
            };
            assert!(
                !spec.has(b"CI"),
                "nothing of the specification but what is cleaned"
            );
            (
                key.clone(),
                text(spec, b"F"),
                text(spec, b"UF"),
                stream.content.clone(),
            )
        })
        .collect()
}

#[test]
fn attachments_of_all_sources_are_listed_and_equal_names_are_told_apart() {
    let a = with_files(&[("a.txt", b"one"), ("same.pdf", b"x")], false);
    let b = with_files(
        &[("A.TXT", b"two"), ("same.pdf", b"x"), ("noext", b"1")],
        true,
    );
    let c = with_files(&[("noext", b"2"), ("a (2).txt", b"three")], false);
    let out = merged_all(&[&a, &b, &c]);
    assert_closed(&out, 3);
    let files = attachments_of(&out);
    let seen: Vec<(String, Vec<u8>)> = files
        .iter()
        .map(|(key, f, uf, data)| {
            assert_eq!(f, uf);
            assert_eq!(&crate::pdf::edit::info::decode_text(key), f);
            (f.clone(), data.clone())
        })
        .collect();
    let want: Vec<(&str, &[u8])> = vec![
        ("A (2).TXT", b"two"),
        ("a (2) (2).txt", b"three"),
        ("a.txt", b"one"),
        ("noext", b"1"),
        ("noext (2)", b"2"),
        ("same.pdf", b"x"),
    ];
    // Sorted by the bytes of the keys; the new names do not clash with names of the sources.
    let names: Vec<&String> = seen.iter().map(|(n, _)| n).collect();
    let mut lower: Vec<String> = names.iter().map(|n| n.to_lowercase()).collect();
    lower.sort();
    lower.dedup();
    assert_eq!(lower.len(), seen.len(), "{names:?}");
    let keys: Vec<&Vec<u8>> = files.iter().map(|f| &f.0).collect();
    assert!(keys.windows(2).all(|w| w[0] < w[1]));
    assert_eq!(seen.len(), want.len(), "{seen:?}");
    for (name, data) in want {
        let found = seen.iter().find(|(n, _)| n.eq_ignore_ascii_case(name));
        assert_eq!(
            found.map(|f| f.1.as_slice()),
            Some(data),
            "{name}: {seen:?}"
        );
    }
}

#[test]
fn a_name_that_is_not_ascii_an_external_file_and_a_damaged_tree() {
    let name = "p\u{159}\u{ed}loha \u{10d}.txt";
    let out = merged_all(&[&with_files(&[(name, b"data")], false)]);
    let files = attachments_of(&out);
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].1, name);
    assert!(
        files[0].0.starts_with(&[0xFE, 0xFF]),
        "a text string of UTF-16"
    );

    let mut doc = document(1, 0);
    attach(&mut doc, &[("ok.txt", b"ok"), ("ext.txt", b"x")], false);
    // The second is a file outside; the third has no stream; a kid leads back to the tree.
    let external = doc
        .objects
        .iter()
        .find_map(|(id, o)| matches!(o, Object::Stream(s) if s.content == b"x").then_some(*id))
        .unwrap();
    doc.get_object_mut(external)
        .unwrap()
        .as_stream_mut()
        .unwrap()
        .dict
        .set("F", Object::string_literal("other.bin"));
    let bare =
        doc.add_object(dictionary! { "Type" => "Filespec", "F" => Object::string_literal("bare") });
    let catalog = catalog_of(&doc);
    let names = doc
        .get_dictionary(catalog)
        .unwrap()
        .get(b"Names")
        .unwrap()
        .as_dict()
        .unwrap()
        .clone();
    let mut tree = names
        .get(b"EmbeddedFiles")
        .unwrap()
        .as_dict()
        .unwrap()
        .clone();
    let mut list = tree.get(b"Names").unwrap().as_array().unwrap().clone();
    list.extend([
        Object::string_literal("bare"),
        bare.into(),
        Object::string_literal("odd"),
    ]);
    let looped = doc.new_object_id();
    doc.objects.insert(
        looped,
        dictionary! { "Kids" => vec![looped.into(), 4.into()], "Names" => list.clone() }.into(),
    );
    tree.set("Names", list);
    tree.set("Kids", vec![looped.into(), (9999, 0).into()]);
    set_in_catalog(&mut doc, "Names", dictionary! { "EmbeddedFiles" => tree });
    let out = merged_all(&[&saved(doc)]);
    assert_closed(&out, 1);
    let files = attachments_of(&out);
    assert_eq!(files.len(), 1, "{files:?}");
    assert_eq!(files[0].1, "ok.txt");
}

#[test]
fn an_encrypted_source_brings_its_attachments_and_the_merged_file_can_be_merged_again() {
    let locked = encrypted_with(true, "pw", Permissions::all(), |doc| {
        attach(doc, &[("secret.txt", b"plain text")], false)
    });
    let source = Source::open(&locked, Some("pw")).unwrap();
    let mut merger = Merger::new(true, false);
    merger.add(&source, &[0, 1], "locked").unwrap();
    let plain = with_files(&[("secret.txt", b"plain text"), ("other.txt", b"o")], true);
    merger
        .add(&Source::open(&plain, None).unwrap(), &[0], "plain")
        .unwrap();
    let out = merger.finish().unwrap();
    let files = attachments_of(&out);
    // The same file twice is one entry.
    assert_eq!(files.len(), 2, "{files:?}");
    let again = merged_all(&[&out, &out]);
    assert_closed(&again, 6);
    assert_eq!(attachments_of(&again).len(), 2);
    // Layers of the file made before survive the second merge as well.
    let both = merged_all(&[&layered(Hide::Off), &layered(Hide::BaseOff)]);
    let twice = load(&merged_all(&[&both, &both]));
    assert_eq!(ids(&twice, &config(&twice), b"OFF").len(), 4);
}

/// Two pages with a layer each, "One" above "Two" in the list; "Two" is locked, hidden by an
/// automatic state and in a radio group with "One".
fn two_pages_two_layers() -> Vec<u8> {
    let mut doc = document(2, 0);
    let pages = pages_of(&doc);
    let layers: Vec<ObjectId> = ["One", "Two"]
        .into_iter()
        .map(|n| {
            doc.add_object(dictionary! { "Type" => "OCG", "Name" => Object::string_literal(n) })
        })
        .collect();
    for (&page, &layer) in pages.iter().zip(&layers) {
        paint(
            &mut doc,
            page,
            "/OC /L1 BDC 0 0 50 50 re f EMC",
            dictionary! { "Properties" => dictionary! { "L1" => layer } },
        );
    }
    let all: Vec<Object> = layers.iter().map(|&l| l.into()).collect();
    let config = dictionary! {
        "Order" => vec![all[0].clone(), Object::Array(vec![all[1].clone()])],
        "Locked" => vec![all[1].clone()],
        "RBGroups" => vec![Object::Array(all.clone())],
        "AS" => vec![dictionary! {
            "Event" => "View", "Category" => vec!["View".into()], "OCGs" => vec![all[1].clone()],
        }.into()],
    };
    set_in_catalog(
        &mut doc,
        "OCProperties",
        dictionary! { "OCGs" => all, "D" => config },
    );
    saved(doc)
}

/// Pages 1, 1, 2 are taken in two runs: the second one brings a layer the first did not have.
#[test]
fn a_layer_of_a_later_run_keeps_its_place_and_state() {
    let source = two_pages_two_layers();
    let doc = load(&merged_of(&[(&source, &[0, 0, 1])]));
    let layers = ids(&doc, &properties(&doc).unwrap(), b"OCGs");
    assert_eq!(layers.len(), 2);
    let config = config(&doc);
    assert_eq!(ids(&doc, &config, b"Order"), layers);
    assert_eq!(ids(&doc, &config, b"Locked"), layers[1..]);
    let states = config.get(b"AS").unwrap().as_array().unwrap();
    assert_eq!(states.len(), 1);
    assert_eq!(
        ids(&doc, states[0].as_dict().unwrap(), b"OCGs"),
        layers[1..]
    );
}

/// The layers below one that did not come along do not go below another one.
#[test]
fn the_branch_of_a_layer_that_is_left_out_stands_on_its_own() {
    let source = two_pages_two_layers();
    let doc = load(&merged_of(&[(&source, &[1])]));
    let layers = ids(&doc, &properties(&doc).unwrap(), b"OCGs");
    assert_eq!(layers.len(), 1);
    assert_eq!(ids(&doc, &config(&doc), b"Order"), layers);
}

/// Keys that say nothing: the names of the files stay, and only equal file names are changed.
#[test]
fn an_attachment_is_named_by_its_file_and_not_by_the_key_of_the_tree() {
    let source = |name: &str, data: &[u8]| {
        let mut doc = document(1, 0);
        attach(&mut doc, &[(name, data)], false);
        let catalog = catalog_of(&doc);
        let names = doc.get_dictionary(catalog).unwrap().get(b"Names").unwrap();
        let mut names = doc.dereference(names).unwrap().1.as_dict().unwrap().clone();
        let tree = names.get(b"EmbeddedFiles").unwrap();
        let mut tree = doc.dereference(tree).unwrap().1.as_dict().unwrap().clone();
        let mut pairs = tree.get(b"Names").unwrap().as_array().unwrap().clone();
        pairs[0] = Object::string_literal("Untitled Object");
        tree.set("Names", pairs);
        names.set("EmbeddedFiles", tree);
        set_in_catalog(&mut doc, "Names", names);
        saved(doc)
    };
    let out = merged_all(&[
        &source("a.txt", b"1"),
        &source("b.txt", b"2"),
        &source("a.txt", b"3"),
    ]);
    let mut names: Vec<String> = attachments_of(&out).into_iter().map(|f| f.2).collect();
    names.sort();
    assert_eq!(names, ["a (2).txt", "a.txt", "b.txt"]);
}

#[test]
fn an_attachment_with_a_filter_of_its_own_is_carried_with_the_others() {
    let data = b"the data of an attachment ".repeat(20);
    let mut doc = document(1, 0);
    attach(&mut doc, &[("a.txt", b"")], false);
    for object in doc.objects.values_mut() {
        if let Object::Stream(stream) = object
            && stream.dict.has_type(b"EmbeddedFile")
        {
            let mut packed = Stream::new(Dictionary::new(), data.clone());
            packed.compress().unwrap();
            stream.set_content(packed.content);
            let filters = ["Crypt", "FlateDecode"].map(|n| Object::Name(n.into()));
            stream.dict.set("Filter", filters.to_vec());
        }
    }
    let out = merged_all(&[&saved(doc)]);
    let stored = attachments_of(&out).remove(0).3;
    let carried = load(&out);
    let stream = carried
        .objects
        .values()
        .find_map(|o| o.as_stream().ok().filter(|s| s.content == stored))
        .unwrap();
    assert_eq!(stream.filters().unwrap(), vec![&b"FlateDecode"[..]]);
    assert_eq!(stream.decompressed_content().unwrap(), data);
}
