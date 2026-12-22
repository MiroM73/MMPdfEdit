//! Merge Files carries the structure tree (#203). The sources are made with lopdf; the merged file
//! is checked in both directions by `assert_tagged`: every marked content leads through the parent
//! tree to its element, and every item of every element leads back to its marked content.

use std::collections::{HashMap, HashSet};

use lopdf::content::Content;
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};

use super::merge_carry_tests::{pages_of, paint};
use super::merge_tests::{
    assert_closed, boxed, catalog_of, linked, merged_all, merged_of, set_in, set_in_catalog,
};
use super::tests::{document, saved};

const CONTENT: &str =
    "/P <</MCID 0>> BDC 0 g 10 10 50 50 re f EMC /Span <</MCID 1>> BDC 100 10 50 50 re f EMC";

struct Tagged<'a> {
    pages: usize,
    role: &'a str,
    roles: &'a [(&'a str, &'a str)],
    prefix: &'a str,
    document: bool,
}

impl Default for Tagged<'_> {
    fn default() -> Self {
        Self {
            pages: 2,
            role: "Span",
            roles: &[],
            prefix: "",
            document: true,
        }
    }
}

/// Two marked contents on every page, an element for each (`/P` with number 0, the role given
/// with number 1) below a `/Document`.
fn tagged(t: &Tagged) -> Vec<u8> {
    let mut doc = document(t.pages, 0);
    let pages = pages_of(&doc);
    let mut kids: Vec<Object> = Vec::new();
    for (i, &page) in pages.iter().enumerate() {
        paint(&mut doc, page, CONTENT, Dictionary::new());
        let p = doc.add_object(dictionary! {
            "Type" => "StructElem", "S" => "P", "Pg" => page, "K" => 0,
            "ID" => Object::string_literal(format!("{}p{i}", t.prefix)),
            "ActualText" => Object::string_literal("first"),
        });
        let x = doc.add_object(dictionary! {
            "Type" => "StructElem", "S" => t.role, "Pg" => page, "K" => 1,
            "ID" => Object::string_literal(format!("{}x{i}", t.prefix)),
            "A" => dictionary! {
                "O" => "Table",
                "Headers" => vec![Object::string_literal(format!("{}p{i}", t.prefix))],
            },
        });
        kids.extend([p.into(), x.into()]);
    }
    let top: Vec<Object> = if t.document {
        vec![
            doc.add_object(dictionary! { "Type" => "StructElem", "S" => "Document", "K" => kids })
                .into(),
        ]
    } else {
        kids
    };
    let mut map = Dictionary::new();
    for (from, to) in t.roles {
        map.set(*from, *to);
    }
    let mut root = dictionary! { "Type" => "StructTreeRoot", "K" => top };
    if !map.is_empty() {
        root.set("RoleMap", map);
    }
    let root = doc.add_object(root);
    set_in_catalog(&mut doc, "StructTreeRoot", root);
    set_in_catalog(&mut doc, "MarkInfo", dictionary! { "Marked" => true });
    set_in_catalog(&mut doc, "Lang", Object::string_literal("en-US"));
    saved(doc)
}

fn load(bytes: &[u8]) -> Document {
    Document::load_mem(bytes).unwrap()
}

fn dict_at<'a>(doc: &'a Document, object: &'a Object) -> &'a Dictionary {
    doc.dereference(object).unwrap().1.as_dict().unwrap()
}

/// The pairs of a number tree.
fn numbers(doc: &Document, node: &Object, out: &mut HashMap<i64, Object>) {
    let node = dict_at(doc, node);
    if let Ok(nums) = node.get(b"Nums") {
        for pair in doc
            .dereference(nums)
            .unwrap()
            .1
            .as_array()
            .unwrap()
            .chunks(2)
        {
            let key = pair[0].as_i64().unwrap();
            assert!(
                out.insert(key, pair[1].clone()).is_none(),
                "key {key} twice"
            );
        }
    }
    if let Ok(kids) = node.get(b"Kids") {
        for kid in kids.as_array().unwrap() {
            numbers(doc, kid, out);
        }
    }
}

/// The marked-content ids in a content stream.
fn mcids(content: &[u8]) -> Vec<i64> {
    let content = Content::decode(content).unwrap();
    content
        .operations
        .iter()
        .filter(|op| op.operator == "BDC")
        .filter_map(|op| {
            op.operands
                .get(1)?
                .as_dict()
                .ok()?
                .get(b"MCID")
                .ok()?
                .as_i64()
                .ok()
        })
        .collect()
}

/// The items of an element: `(page or form, mcid)` for marked content, the object for `OBJR`.
enum Item {
    Marked {
        page: Option<ObjectId>,
        form: Option<ObjectId>,
        mcid: i64,
    },
    Object(ObjectId),
    Element(ObjectId),
}

fn items(doc: &Document, element: &Dictionary) -> Vec<Item> {
    let page = element.get(b"Pg").ok().and_then(|p| p.as_reference().ok());
    let Ok(k) = element.get(b"K") else {
        return Vec::new();
    };
    let list = match doc.dereference(k).unwrap().1 {
        Object::Array(items) => items.clone(),
        _ => vec![k.clone()],
    };
    list.iter()
        .map(|item| match item {
            Object::Integer(mcid) => Item::Marked {
                page,
                form: None,
                mcid: *mcid,
            },
            Object::Reference(id) => Item::Element(*id),
            Object::Dictionary(d) => {
                let kind = d.get(b"Type").unwrap().as_name().unwrap();
                if kind == b"OBJR" {
                    Item::Object(d.get(b"Obj").unwrap().as_reference().unwrap())
                } else {
                    assert_eq!(kind, b"MCR");
                    Item::Marked {
                        page: d
                            .get(b"Pg")
                            .ok()
                            .and_then(|p| p.as_reference().ok())
                            .or(page),
                        form: d.get(b"Stm").ok().and_then(|s| s.as_reference().ok()),
                        mcid: d.get(b"MCID").unwrap().as_i64().unwrap(),
                    }
                }
            }
            other => panic!("{other:?}"),
        })
        .collect()
}

/// Checks the structure of the whole file; gives the number of marked contents found.
pub(super) fn assert_tagged(bytes: &[u8]) -> usize {
    let doc = load(bytes);
    let catalog = doc.get_dictionary(catalog_of(&doc)).unwrap();
    let root_id = catalog
        .get(b"StructTreeRoot")
        .unwrap()
        .as_reference()
        .unwrap();
    let root = doc.get_dictionary(root_id).unwrap();
    assert!(matches!(
        dict_at(&doc, catalog.get(b"MarkInfo").unwrap()).get(b"Marked"),
        Ok(Object::Boolean(true))
    ));
    let mut tree: HashMap<i64, Object> = HashMap::new();
    numbers(&doc, root.get(b"ParentTree").unwrap(), &mut tree);
    let next = root.get(b"ParentTreeNextKey").unwrap().as_i64().unwrap();
    assert!(tree.keys().all(|&k| k < next));

    // The tree from the top: every `/P` names the element it is found under.
    let mut elements: HashMap<ObjectId, Vec<Item>> = HashMap::new();
    let mut stack: Vec<(ObjectId, ObjectId)> = items(&doc, root)
        .into_iter()
        .filter_map(|i| match i {
            Item::Element(id) => Some((id, root_id)),
            _ => None,
        })
        .collect();
    while let Some((id, parent)) = stack.pop() {
        assert!(!elements.contains_key(&id), "{id:?} is reached twice");
        let element = doc.get_dictionary(id).unwrap();
        assert_eq!(
            element.get(b"P").unwrap().as_reference().unwrap(),
            parent,
            "{id:?}"
        );
        let list = items(&doc, element);
        for item in &list {
            if let Item::Element(child) = item {
                stack.push((*child, id));
            }
        }
        elements.insert(id, list);
    }

    let page_ids = pages_of(&doc);
    let mut keys = HashSet::new();
    let mut found = 0;
    let element_of = |key: i64, mcid: Option<i64>| -> ObjectId {
        match (&tree[&key], mcid) {
            (Object::Array(list), Some(m)) => list[m as usize].as_reference().unwrap(),
            (Object::Reference(id), None) => *id,
            other => panic!("{other:?}"),
        }
    };
    let points_at =
        |element: ObjectId, page: Option<ObjectId>, form: Option<ObjectId>, mcid: i64| {
            elements[&element].iter().any(|item| {
                matches!(item, Item::Marked { page: p, form: f, mcid: m }
                if *m == mcid && *f == form && (form.is_some() || *p == page))
            })
        };
    for &page in &page_ids {
        let dict = doc.get_dictionary(page).unwrap();
        let content = doc.get_page_content(page);
        let marked = mcids(&content);
        if !marked.is_empty() {
            let key = dict.get(b"StructParents").unwrap().as_i64().unwrap();
            assert!(keys.insert(key), "key {key} twice");
            for mcid in marked {
                let element = element_of(key, Some(mcid));
                assert!(
                    points_at(element, Some(page), None, mcid),
                    "{page:?} {mcid}"
                );
                found += 1;
            }
        }
        for annot in ids_of(&doc, dict.get(b"Annots").ok()) {
            if let Ok(key) = doc.get_dictionary(annot).unwrap().get(b"StructParent") {
                let key = key.as_i64().unwrap();
                assert!(keys.insert(key), "key {key} twice");
                let element = element_of(key, None);
                assert!(
                    elements[&element]
                        .iter()
                        .any(|i| matches!(i, Item::Object(o) if *o == annot))
                );
            }
        }
        if let Ok(resources) = dict.get(b"Resources")
            && let Ok(forms) = dict_at(&doc, resources).get(b"XObject")
        {
            for (_, form) in dict_at(&doc, forms).iter() {
                let form_id = form.as_reference().unwrap();
                let Object::Stream(stream) = doc.get_object(form_id).unwrap() else {
                    continue;
                };
                let Ok(key) = stream.dict.get(b"StructParents") else {
                    continue;
                };
                let key = key.as_i64().unwrap();
                assert!(keys.insert(key), "key {key} twice");
                for mcid in mcids(&stream.content) {
                    let element = element_of(key, Some(mcid));
                    assert!(points_at(element, None, Some(form_id), mcid));
                    found += 1;
                }
            }
        }
    }
    // And back: every item of every element leads to what it names, on a page of the file.
    for (&id, list) in &elements {
        if let Ok(pg) = doc.get_dictionary(id).unwrap().get(b"Pg") {
            assert!(page_ids.contains(&pg.as_reference().unwrap()));
        }
        for item in list {
            match item {
                Item::Marked {
                    page,
                    form: None,
                    mcid,
                } => {
                    let page = page.expect("a page");
                    assert!(page_ids.contains(&page));
                    let key = doc
                        .get_dictionary(page)
                        .unwrap()
                        .get(b"StructParents")
                        .unwrap()
                        .as_i64()
                        .unwrap();
                    assert_eq!(element_of(key, Some(*mcid)), id);
                }
                Item::Marked {
                    form: Some(form),
                    mcid,
                    ..
                } => {
                    let Object::Stream(stream) = doc.get_object(*form).unwrap() else {
                        panic!()
                    };
                    let key = stream.dict.get(b"StructParents").unwrap().as_i64().unwrap();
                    assert_eq!(element_of(key, Some(*mcid)), id);
                }
                Item::Object(obj) => {
                    let object = doc.get_object(*obj).unwrap();
                    let dict = match object {
                        Object::Stream(s) => &s.dict,
                        other => other.as_dict().unwrap(),
                    };
                    let key = dict.get(b"StructParent").unwrap().as_i64().unwrap();
                    assert_eq!(element_of(key, None), id);
                }
                Item::Element(_) => {}
            }
        }
    }
    found
}

fn ids_of(doc: &Document, object: Option<&Object>) -> Vec<ObjectId> {
    match object.map(|o| doc.dereference(o).unwrap().1) {
        Some(Object::Array(list)) => list.iter().filter_map(|o| o.as_reference().ok()).collect(),
        _ => Vec::new(),
    }
}

fn root_of(doc: &Document) -> Dictionary {
    let catalog = doc.get_dictionary(catalog_of(doc)).unwrap();
    dict_at(doc, catalog.get(b"StructTreeRoot").unwrap()).clone()
}

fn role(doc: &Document, id: ObjectId) -> Vec<u8> {
    doc.get_dictionary(id)
        .unwrap()
        .get(b"S")
        .unwrap()
        .as_name()
        .unwrap()
        .to_vec()
}

#[test]
fn a_single_tagged_source_keeps_its_tree() {
    let source = tagged(&Tagged::default());
    let out = merged_all(&[&source]);
    assert_closed(&out, 2);
    assert_eq!(assert_tagged(&out), 4);
    let doc = load(&out);
    let root = root_of(&doc);
    assert_eq!(
        role(&doc, root.get(b"K").unwrap().as_reference().unwrap()),
        b"Document"
    );
    assert!(!root.has(b"RoleMap"));
    let catalog = doc.get_dictionary(catalog_of(&doc)).unwrap();
    assert!(
        dict_at(&doc, catalog.get(b"MarkInfo").unwrap())
            .get(b"Suspects")
            .is_err()
    );
    assert!(catalog.has(b"Lang"));
    // Merged again: the same.
    let again = merged_all(&[&out]);
    assert_eq!(assert_tagged(&again), 4);
}

#[test]
fn two_sources_are_two_parts_and_equal_ids_get_a_prefix() {
    let a = tagged(&Tagged::default());
    let b = tagged(&Tagged::default());
    let out = merged_all(&[&a, &b]);
    assert_closed(&out, 4);
    assert_eq!(assert_tagged(&out), 8);
    let doc = load(&out);
    let root = root_of(&doc);
    let document = root.get(b"K").unwrap().as_reference().unwrap();
    assert_eq!(role(&doc, document), b"Document");
    let parts = ids_of(&doc, doc.get_dictionary(document).unwrap().get(b"K").ok());
    assert_eq!(parts.len(), 2);
    assert!(parts.iter().all(|&p| role(&doc, p) == b"Part"));
    // The IDs of the second part have a prefix, and so do the headers that name them.
    let tree = dict_at(&doc, root.get(b"IDTree").unwrap())
        .get(b"Names")
        .unwrap()
        .as_array()
        .unwrap()
        .clone();
    let keys: Vec<Vec<u8>> = tree
        .chunks(2)
        .map(|p| match &p[0] {
            Object::String(b, _) => b.clone(),
            _ => panic!(),
        })
        .collect();
    assert_eq!(keys.len(), 8);
    assert!(keys.windows(2).all(|w| w[0] < w[1]));
    assert!(keys.contains(&b"m2-p0".to_vec()) && keys.contains(&b"p0".to_vec()));
    let headers = |part: ObjectId| -> Vec<String> {
        let mut out = Vec::new();
        let mut stack = vec![part];
        while let Some(id) = stack.pop() {
            let d = doc.get_dictionary(id).unwrap();
            if let Ok(a) = d.get(b"A")
                && let Ok(Object::Array(h)) = a.as_dict().unwrap().get(b"Headers")
            {
                for s in h {
                    if let Object::String(b, _) = s {
                        out.push(String::from_utf8_lossy(b).into_owned());
                    }
                }
            }
            stack.extend(ids_of(&doc, d.get(b"K").ok()));
        }
        out.sort();
        out
    };
    // `Document` of the source became the `Part`.
    assert_eq!(headers(parts[0]), ["p0", "p1"]);
    assert_eq!(headers(parts[1]), ["m2-p0", "m2-p1"]);
}

#[test]
fn only_the_structure_of_the_pages_taken_comes_along() {
    let source = tagged(&Tagged {
        pages: 3,
        ..Tagged::default()
    });
    let out = merged_of(&[(&source, &[1])]);
    assert_closed(&out, 1);
    assert_eq!(assert_tagged(&out), 2);
    let doc = load(&out);
    // Elements that lost something below them do not tell the text of what stayed behind: the
    // `Document` here lost pages, the elements of the page did not.
    let elements: Vec<&Dictionary> = doc
        .objects
        .values()
        .filter_map(|o| o.as_dict().ok())
        .filter(|d| {
            d.get(b"Type")
                .is_ok_and(|t| t.as_name().is_ok_and(|n| n == b"StructElem"))
        })
        .collect();
    assert_eq!(elements.len(), 3);
    assert_eq!(elements.iter().filter(|d| d.has(b"ActualText")).count(), 1);
    // A page without marked content takes no part.
    let plain = merged_all(&[&saved(document(1, 0)), &source]);
    assert_eq!(assert_tagged(&plain), 6);
    let catalog = load(&plain);
    let marks = dict_at(
        &catalog,
        catalog
            .get_dictionary(catalog_of(&catalog))
            .unwrap()
            .get(b"MarkInfo")
            .unwrap(),
    )
    .clone();
    assert!(matches!(marks.get(b"Suspects"), Ok(Object::Boolean(true))));
}

#[test]
fn a_page_taken_twice_has_two_sets_of_marked_content() {
    let source = tagged(&Tagged::default());
    let out = merged_of(&[(&source, &[0, 0, 1])]);
    assert_closed(&out, 3);
    assert_eq!(assert_tagged(&out), 6);
    let doc = load(&out);
    let document = root_of(&doc).get(b"K").unwrap().as_reference().unwrap();
    assert_eq!(
        ids_of(&doc, doc.get_dictionary(document).unwrap().get(b"K").ok()).len(),
        2
    );
}

#[test]
fn roles_that_mean_different_things_are_told_apart() {
    let a = tagged(&Tagged {
        role: "Custom",
        roles: &[("Custom", "P")],
        ..Tagged::default()
    });
    let b = tagged(&Tagged {
        role: "Custom",
        roles: &[("Custom", "H1")],
        ..Tagged::default()
    });
    let c = tagged(&Tagged {
        role: "Custom",
        ..Tagged::default()
    });
    let d = tagged(&Tagged {
        role: "Custom",
        roles: &[("Custom", "P")],
        ..Tagged::default()
    });
    let out = merged_all(&[&a, &b, &c, &d]);
    assert_eq!(assert_tagged(&out), 16);
    let doc = load(&out);
    let map = dict_at(&doc, root_of(&doc).get(b"RoleMap").unwrap()).clone();
    assert_eq!(map.get(b"Custom").unwrap().as_name().unwrap(), b"P");
    assert_eq!(map.get(b"Custom_2").unwrap().as_name().unwrap(), b"H1");
    assert!(!map.has(b"Custom_3"), "a role without an entry has none");
    let mut roles: Vec<Vec<u8>> = doc
        .objects
        .values()
        .filter_map(|o| o.as_dict().ok())
        .filter(|d| {
            d.get(b"Type")
                .is_ok_and(|t| t.as_name().is_ok_and(|n| n == b"StructElem"))
        })
        .map(|d| d.get(b"S").unwrap().as_name().unwrap().to_vec())
        .filter(|r| r.starts_with(b"Custom"))
        .collect();
    roles.sort();
    roles.dedup();
    assert_eq!(
        roles,
        [
            b"Custom".to_vec(),
            b"Custom_2".to_vec(),
            b"Custom_3".to_vec()
        ]
    );
}

#[test]
fn a_part_without_a_document_gets_a_part_of_its_own() {
    let a = tagged(&Tagged {
        document: false,
        ..Tagged::default()
    });
    let out = merged_all(&[&a, &a]);
    assert_eq!(assert_tagged(&out), 8);
    let doc = load(&out);
    let document = root_of(&doc).get(b"K").unwrap().as_reference().unwrap();
    let parts = ids_of(&doc, doc.get_dictionary(document).unwrap().get(b"K").ok());
    for part in parts {
        assert_eq!(role(&doc, part), b"Part");
        assert_eq!(
            ids_of(&doc, doc.get_dictionary(part).unwrap().get(b"K").ok()).len(),
            4
        );
    }
    // Alone it stays as it is: no `Document` is added.
    let alone = merged_all(&[&a]);
    let doc = load(&alone);
    assert_eq!(ids_of(&doc, root_of(&doc).get(b"K").ok()).len(), 4);
    assert_eq!(assert_tagged(&alone), 4);
}

/// A tagged page with a link, a form XObject with marked content and an element that holds a
/// hostile mixture: a cycle, a missing page, a direct element, a number nothing uses.
fn tricky() -> Vec<u8> {
    let mut doc = document(1, 0);
    let page = pages_of(&doc)[0];
    let form = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form", "StructParents" => 77,
            "BBox" => vec![0.into(), 0.into(), 300.into(), 200.into()],
        },
        b"/Span <</MCID 0>> BDC 0 1 0 rg 0 0 50 50 re f EMC".to_vec(),
    ));
    paint(
        &mut doc,
        page,
        "/P <</MCID 0>> BDC 0 g 10 10 50 50 re f EMC /Fm Do",
        dictionary! { "XObject" => dictionary! { "Fm" => form } },
    );
    let link = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Link", "Rect" => boxed(10), "StructParent" => 5,
        "A" => dictionary! { "S" => "URI", "URI" => Object::string_literal("https://a.b") },
    });
    set_in(&mut doc, page, "Annots", vec![link.into()]);
    let looped = doc.new_object_id();
    let direct = dictionary! { "Type" => "StructElem", "S" => "Span", "Pg" => page, "K" => 9 };
    let gone = doc.add_object(dictionary! { "Type" => "StructElem", "S" => "Span", "K" => 0 });
    doc.objects.insert(
        looped,
        dictionary! {
            "Type" => "StructElem", "S" => "Div", "Pg" => page,
            "K" => vec![
                0.into(), looped.into(), direct.into(), gone.into(), (999, 0).into(),
                dictionary! { "Type" => "MCR", "Pg" => page, "Stm" => form, "MCID" => 0 }.into(),
                dictionary! { "Type" => "OBJR", "Pg" => page, "Obj" => link }.into(),
                dictionary! { "Type" => "MCR", "MCID" => 2000000 }.into(),
            ],
            "A" => dictionary! { "Owner" => "Layout", "Link" => looped },
            "Ref" => vec![looped.into()], "NS" => looped,
        }
        .into(),
    );
    let root = doc.add_object(dictionary! {
        "Type" => "StructTreeRoot", "K" => vec![looped.into()],
        "ParentTree" => dictionary! { "Nums" => vec![0.into(), vec![looped.into()].into()] },
        "RoleMap" => dictionary! { "X" => "Y", "Z" => 5 },
    });
    set_in(&mut doc, page, "StructParents", 0);
    set_in_catalog(&mut doc, "StructTreeRoot", root);
    saved(doc)
}

#[test]
fn links_forms_and_hostile_trees_are_carried_as_far_as_they_go() {
    let source = tricky();
    let out = merged_all(&[&source, &source]);
    assert_closed(&out, 2);
    assert_eq!(assert_tagged(&out), 4);
    let doc = load(&out);
    // Both links have a key of their own.
    let mut keys = Vec::new();
    for page in pages_of(&doc) {
        for annot in ids_of(&doc, doc.get_dictionary(page).unwrap().get(b"Annots").ok()) {
            keys.push(
                doc.get_dictionary(annot)
                    .unwrap()
                    .get(b"StructParent")
                    .unwrap()
                    .as_i64()
                    .unwrap(),
            );
        }
    }
    assert_eq!(keys.len(), 2);
    assert_ne!(keys[0], keys[1]);
    // The old tree was not pulled in.
    let elements = doc
        .objects
        .values()
        .filter(|o| {
            o.as_dict().is_ok_and(|d| {
                d.get(b"Type")
                    .is_ok_and(|t| t.as_name().is_ok_and(|n| n == b"StructElem"))
            })
        })
        .count();
    assert!(elements <= 8, "{elements}");
    // Only the first page and one more: the same file made of one of its pages.
    assert_eq!(assert_tagged(&merged_of(&[(&source, &[0])])), 2);
}

#[test]
fn a_tree_that_is_too_deep_comes_along_without_tags() {
    let mut doc = document(1, 0);
    let page = pages_of(&doc)[0];
    paint(&mut doc, page, CONTENT, Dictionary::new());
    let mut child =
        doc.add_object(dictionary! { "Type" => "StructElem", "S" => "P", "Pg" => page, "K" => 0 });
    for _ in 0..300 {
        child = doc.add_object(
            dictionary! { "Type" => "StructElem", "S" => "Div", "K" => vec![child.into()] },
        );
    }
    let root = doc.add_object(dictionary! { "Type" => "StructTreeRoot", "K" => child });
    set_in_catalog(&mut doc, "StructTreeRoot", root);
    let out = merged_all(&[&saved(doc)]);
    assert_closed(&out, 1);
    let doc = load(&out);
    let catalog = doc.get_dictionary(catalog_of(&doc)).unwrap();
    assert!(!catalog.has(b"StructTreeRoot") && !catalog.has(b"MarkInfo"));
}

#[test]
fn links_with_the_same_old_key_do_not_share_it_and_other_merges_are_as_before() {
    // A source whose pages have no tags but links with an old key: the key is gone.
    let source = linked();
    let merged = merged_all(&[&source]);
    let doc = load(&merged);
    assert!(doc.objects.values().all(|o| {
        o.as_dict().map_or(true, |d| {
            !d.has(b"StructParent") && !d.has(b"StructParents")
        })
    }));
    assert!(
        !doc.get_dictionary(catalog_of(&doc))
            .unwrap()
            .has(b"StructTreeRoot")
    );
}
