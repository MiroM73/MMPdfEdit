//! Merge Files carries links, form fields, page labels and web bookmarks (#145). The sources are
//! made with lopdf; the result is read back with lopdf, with the program's own readers and, where
//! the engine is there, with PDFium.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Document, Object, ObjectId, Permissions, Stream, dictionary};

use super::merge::Merger;
use super::merge_form::rename_fonts;
use super::tests::{document, encrypted_with, look, saved, session};
use super::*;
use crate::pdf::PdfBackend;
use crate::pdf::annot::Field;
use crate::pdf::form;
use crate::pdf::links::{LinkTarget, PageLink};
use crate::pdf::pdfium::{PdfiumBackend, lock_engine};

pub(super) fn boxed(x: i64) -> Vec<Object> {
    vec![x.into(), 10.into(), (x + 8).into(), 18.into()]
}

pub(super) fn catalog_of(doc: &Document) -> ObjectId {
    doc.trailer.get(b"Root").unwrap().as_reference().unwrap()
}

pub(super) fn set_in_catalog(doc: &mut Document, key: &str, value: impl Into<Object>) {
    let catalog = catalog_of(doc);
    doc.get_object_mut(catalog)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set(key, value);
}

pub(super) fn set_in(doc: &mut Document, id: ObjectId, key: &str, value: impl Into<Object>) {
    doc.get_object_mut(id)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set(key, value);
}

/// Three pages with page labels (i, ii, 1) and nine links on the first, at x = 10, 20 … 90:
/// 10 `/Dest` to page 3, 20 `/A` GoTo page 3 (with a view), 30 destination by page number, 40 a
/// name of the name tree, 50 a name of the old `/Dests`, 60 a web address, 70 Launch, 80 to page 2,
/// 90 no target. Bookmarks: "Web" (red, bold) and "Third" to page 3.
pub(super) fn linked() -> Vec<u8> {
    let mut doc = document(3, 0);
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    let to = |page: usize| Object::Array(vec![pages[page].into(), "Fit".into()]);
    let link = |doc: &mut Document, x: i64, extra: Dictionary| {
        let mut dict = dictionary! {
            "Type" => "Annot", "Subtype" => "Link", "Rect" => boxed(x),
            "Border" => vec![0.into(), 0.into(), 1.into()], "P" => pages[0],
        };
        for (key, value) in extra {
            dict.set(key, value);
        }
        doc.add_object(dict)
    };
    let links = vec![
        link(&mut doc, 10, dictionary! { "Dest" => to(2) }),
        link(
            &mut doc,
            20,
            dictionary! { "A" => dictionary! {
                "S" => "GoTo", "Next" => dictionary! { "S" => "Named", "N" => "NextPage" },
                "D" => vec![pages[2].into(), "XYZ".into(), 10.into(), 20.into(), Object::Null],
            } },
        ),
        link(
            &mut doc,
            30,
            dictionary! { "Dest" => vec![2.into(), "Fit".into()] },
        ),
        link(
            &mut doc,
            40,
            dictionary! { "Dest" => Object::string_literal("third") },
        ),
        link(&mut doc, 50, dictionary! { "Dest" => "old" }),
        link(
            &mut doc,
            60,
            dictionary! { "A" => dictionary! {
                "S" => "URI", "URI" => Object::string_literal("https://example.org"),
                "IsMap" => true,
            } },
        ),
        link(
            &mut doc,
            70,
            dictionary! { "A" => dictionary! {
                "S" => "Launch", "F" => Object::string_literal("calc.exe"),
            } },
        ),
        link(&mut doc, 80, dictionary! { "Dest" => to(1) }),
        link(&mut doc, 90, Dictionary::new()),
    ];
    let links: Vec<Object> = links.into_iter().map(Object::from).collect();
    set_in(&mut doc, pages[0], "Annots", links);
    let names = dictionary! { "Dests" => dictionary! {
        "Names" => vec![Object::string_literal("third"), to(2)],
    } };
    set_in_catalog(&mut doc, "Names", names);
    set_in_catalog(&mut doc, "Dests", dictionary! { "old" => to(2) });
    set_in_catalog(
        &mut doc,
        "PageLabels",
        dictionary! { "Nums" => vec![
            0.into(), dictionary! { "S" => "r" }.into(),
            2.into(), dictionary! { "S" => "D" }.into(),
        ] },
    );
    let outlines = doc.new_object_id();
    let (web, third) = (doc.new_object_id(), doc.new_object_id());
    doc.objects.insert(
        web,
        dictionary! {
            "Title" => Object::string_literal("Web"), "Parent" => outlines, "Next" => third,
            "C" => vec![1.into(), 0.into(), 0.into()], "F" => 2,
            "A" => dictionary! {
                "S" => "URI", "URI" => Object::string_literal("https://example.org/b"),
                "Next" => dictionary! { "S" => "Named", "N" => "NextPage" },
            },
        }
        .into(),
    );
    doc.objects.insert(
        third,
        dictionary! {
            "Title" => Object::string_literal("Third"), "Parent" => outlines, "Prev" => web,
            "Dest" => to(2),
        }
        .into(),
    );
    doc.objects.insert(
        outlines,
        dictionary! { "Type" => "Outlines", "First" => web, "Last" => third, "Count" => 2 }.into(),
    );
    set_in_catalog(&mut doc, "Outlines", outlines);
    saved(doc)
}

/// What the links of every page of a file lead to: `x to N` (page N from 0), `x uri …`, `x none`.
fn links_of(bytes: &[u8]) -> Vec<Vec<String>> {
    let doc = Document::load_mem(bytes).unwrap();
    let index: HashMap<ObjectId, usize> = doc
        .get_pages()
        .into_values()
        .enumerate()
        .map(|(i, id)| (id, i))
        .collect();
    doc.get_pages()
        .into_values()
        .map(|page| {
            let mut found: Vec<(i64, String)> = Vec::new();
            let annots = doc
                .get_dictionary(page)
                .unwrap()
                .get(b"Annots")
                .and_then(|a| doc.dereference(a))
                .ok()
                .and_then(|(_, a)| a.as_array().ok().cloned())
                .unwrap_or_default();
            for annot in annots {
                let dict = doc.dereference(&annot).unwrap().1.as_dict().unwrap();
                if dict.get(b"Subtype").unwrap().as_name().unwrap() != b"Link" {
                    continue;
                }
                let x = dict.get(b"Rect").unwrap().as_array().unwrap()[0]
                    .as_i64()
                    .unwrap();
                let what = if let Ok(action) = dict.get(b"A") {
                    let action = doc.dereference(action).unwrap().1.as_dict().unwrap();
                    assert!(!action.has(b"Next") && !action.has(b"IsMap"), "{action:?}");
                    let kind = action.get(b"S").unwrap().as_name().unwrap();
                    assert_eq!(kind, b"URI", "only web actions are carried");
                    let uri = action.get(b"URI").unwrap().as_str().unwrap();
                    format!("uri {}", String::from_utf8_lossy(uri))
                } else if let Ok(Object::Array(dest)) = dict.get(b"Dest") {
                    format!("to {}", index[&dest[0].as_reference().unwrap()])
                } else {
                    "none".into()
                };
                for key in ["P", "PA", "AA", "StructParent", "Popup"] {
                    assert!(!dict.has(key.as_bytes()), "{key}");
                }
                found.push((x, what));
            }
            found.sort();
            found.into_iter().map(|(x, w)| format!("{x} {w}")).collect()
        })
        .collect()
}

pub(super) fn merged_of(sources: &[(&[u8], &[usize])]) -> Vec<u8> {
    let mut merger = Merger::new(true, false);
    for (n, (bytes, pages)) in sources.iter().enumerate() {
        let source = Source::open(bytes, None).unwrap();
        merger.add(&source, pages, &format!("file {n}")).unwrap();
    }
    merger.finish().unwrap()
}

pub(super) fn merged_all(files: &[&[u8]]) -> Vec<u8> {
    let all: Vec<(&[u8], Vec<usize>)> = files
        .iter()
        .map(|b| (*b, (0..Source::open(b, None).unwrap().count()).collect()))
        .collect();
    let args: Vec<(&[u8], &[usize])> = all.iter().map(|(b, p)| (*b, p.as_slice())).collect();
    merged_of(&args)
}

/// No dangling reference, no object nothing leads to, and `pages` pages in the tree and in the
/// file. (Streams of object streams are read by lopdf as objects of their own.)
pub(super) fn assert_closed(bytes: &[u8], pages: usize) {
    let doc = Document::load_mem(bytes).unwrap();
    assert_eq!(doc.get_pages().len(), pages);
    let mut seen = HashSet::new();
    let mut stack = vec![catalog_of(&doc)];
    fn refs(object: &Object, out: &mut Vec<ObjectId>) {
        match object {
            Object::Reference(id) => out.push(*id),
            Object::Array(a) => a.iter().for_each(|o| refs(o, out)),
            Object::Dictionary(d) => d.iter().for_each(|(_, o)| refs(o, out)),
            Object::Stream(s) => s.dict.iter().for_each(|(_, o)| refs(o, out)),
            _ => {}
        }
    }
    while let Some(id) = stack.pop() {
        if seen.insert(id) {
            let object = doc
                .get_object(id)
                .unwrap_or_else(|_| panic!("dangling {id:?}"));
            refs(object, &mut stack);
        }
    }
    let page_objects = doc
        .objects
        .values()
        .filter(|o| {
            o.as_dict()
                .ok()
                .and_then(|d| d.get(b"Type").ok()?.as_name().ok())
                .is_some_and(|t| t == b"Page")
        })
        .count();
    assert_eq!(
        page_objects, pages,
        "a page that was not taken is in the file"
    );
    for (id, object) in &doc.objects {
        let dict = match object {
            Object::Dictionary(d) => d,
            Object::Stream(s) => &s.dict,
            _ => continue,
        };
        let kind = dict.get(b"Type").ok().and_then(|t| t.as_name().ok());
        if matches!(kind, Some(b"ObjStm" | b"XRef")) {
            continue;
        }
        assert!(seen.contains(id), "nothing leads to {id:?}: {dict:?}");
    }
}

fn engine_links(bytes: &[u8], page: usize) -> Option<Vec<PageLink>> {
    let _engine = lock_engine();
    let mut backend = PdfiumBackend::load().ok()?;
    let path = std::env::temp_dir().join(format!(
        "mmpdfedit-merge-links-{}-{:?}.pdf",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::write(&path, bytes).unwrap();
    backend.open(1, &path, None).unwrap();
    let links = backend.page_links(1, page).unwrap();
    backend.close(1);
    let _ = std::fs::remove_file(&path);
    Some(links)
}

#[test]
fn links_lead_to_the_same_pages_in_the_merged_file() {
    let source = linked();
    let out = merged_all(&[&source, &source]);
    let expect = |base: usize| {
        let page = |n: usize| format!("to {}", base + n);
        vec![
            format!("10 {}", page(2)),
            format!("20 {}", page(2)),
            format!("30 {}", page(2)),
            format!("40 {}", page(2)),
            format!("50 {}", page(2)),
            "60 uri https://example.org".to_string(),
            format!("80 {}", page(1)),
        ]
    };
    let found = links_of(&out);
    assert_eq!(found.len(), 6);
    assert_eq!(found[0], expect(0));
    assert_eq!(found[3], expect(3));
    assert!(found[1].is_empty() && found[2].is_empty());
    // The view of a destination stays.
    let doc = Document::load_mem(&out).unwrap();
    let page = doc.get_pages()[&1];
    let annots = doc.get_dictionary(page).unwrap().get(b"Annots").unwrap();
    let second = doc.dereference(&annots.as_array().unwrap()[1]).unwrap().1;
    let dest = second.as_dict().unwrap().get(b"Dest").unwrap();
    let view: Vec<Object> = dest.as_array().unwrap()[1..].to_vec();
    assert_eq!(view, vec!["XYZ".into(), 10.into(), 20.into(), Object::Null]);
    assert_closed(&out, 6);
    // PDFium reads the same.
    if let Some(links) = engine_links(&out, 3) {
        let pages: Vec<Option<usize>> = links
            .iter()
            .map(|l| match l.target {
                LinkTarget::Page { page, .. } => Some(page),
                _ => None,
            })
            .collect();
        assert_eq!(
            pages.iter().filter(|p| **p == Some(5)).count(),
            5,
            "{links:?}"
        );
        assert!(
            links
                .iter()
                .any(|l| l.target == LinkTarget::Uri("https://example.org".into()))
        );
    }
}

#[test]
fn a_link_to_a_page_that_is_not_taken_is_dropped() {
    let source = linked();
    let out = merged_of(&[(&source, &[0, 2])]);
    let found = links_of(&out);
    assert_eq!(found[0].len(), 6, "{found:?}");
    assert!(found[0].iter().all(|l| !l.starts_with("80")));
    assert!(found[0][0].ends_with("to 1"));
    assert_closed(&out, 2);
}

#[test]
fn a_page_taken_twice_has_annotations_of_its_own() {
    let source = linked();
    let out = merged_of(&[(&source, &[0, 2, 0])]);
    let found = links_of(&out);
    // Page 3 is the one of the first copy.
    assert_eq!(found[0][0], "10 to 1");
    assert_eq!(found[2][0], "10 to 1");
    let doc = Document::load_mem(&out).unwrap();
    let ids: Vec<ObjectId> = doc.get_pages().into_values().collect();
    let annots = |page: ObjectId| -> Vec<Object> {
        doc.get_dictionary(page)
            .unwrap()
            .get(b"Annots")
            .unwrap()
            .as_array()
            .unwrap()
            .clone()
    };
    let (a, b) = (annots(ids[0]), annots(ids[2]));
    assert!(a.iter().all(|x| !b.contains(x)), "an annotation is shared");
    assert_closed(&out, 3);
}

#[test]
fn page_labels_travel_with_the_pages() {
    let labelled = linked();
    let plain = saved(document(3, 0));
    let ranges_of = |out: &[u8]| labels::read(&Document::load_mem(out).unwrap()).unwrap();
    let shown = |out: &[u8]| {
        let ranges = ranges_of(out).unwrap();
        (0..6)
            .map(|p| labels::format(&ranges, p))
            .collect::<Vec<_>>()
    };
    let out = merged_all(&[&labelled, &plain]);
    assert_eq!(shown(&out), ["i", "ii", "1", "4", "5", "6"]);
    assert_eq!(ranges_of(&out).unwrap().len(), 3);
    let out = merged_all(&[&plain, &labelled]);
    assert_eq!(shown(&out), ["1", "2", "3", "i", "ii", "1"]);
    // Some pages of a labelled file.
    let out = merged_of(&[(&plain, &[0]), (&labelled, &[2, 1])]);
    let ranges = ranges_of(&out).unwrap();
    assert_eq!(
        (0..3)
            .map(|p| labels::format(&ranges, p))
            .collect::<Vec<_>>(),
        ["1", "1", "ii"]
    );
    // No labels anywhere, or labels that say nothing: none are written.
    for files in [vec![&plain, &plain], vec![&plain]] {
        let out = merged_all(&files.iter().map(|f| f.as_slice()).collect::<Vec<_>>());
        assert_eq!(ranges_of(&out), None);
    }
    let out = merged_of(&[(&labelled, &[2]), (&plain, &[0, 1])]);
    assert_eq!(ranges_of(&out), None);
}

/// Two pages with a form: text "name" (Ann), check box "agree" (on), radio group "shape" (A on page
/// 1, B on page 2), "address" with the child "street" (Main), a signed signature field "sig" and an
/// empty one "sig2" on page 2. `base_font` is the font of `/Helv` in the form's resources.
pub(super) fn form_source(base_font: &str) -> Vec<u8> {
    let mut doc = document(2, 0);
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => base_font,
    });
    let state = |doc: &mut Document| {
        doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Form",
                "BBox" => vec![0.into(), 0.into(), 20.into(), 20.into()],
            },
            b"0 0 20 20 re f".to_vec(),
        ))
    };
    let (ap1, ap2, ap3, ap4) = (
        state(&mut doc),
        state(&mut doc),
        state(&mut doc),
        state(&mut doc),
    );
    let name = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "T" => Object::string_literal("name"),
        "V" => Object::string_literal("Ann"), "DA" => Object::string_literal("/Helv 12 Tf 0 g"),
        "Rect" => boxed(10), "P" => pages[0], "AP" => dictionary! { "N" => ap1 },
    });
    let agree = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Btn", "T" => Object::string_literal("agree"),
        "V" => "Yes", "AS" => "Yes", "Rect" => boxed(30), "P" => pages[0],
        "AP" => dictionary! { "N" => dictionary! { "Yes" => ap2, "Off" => ap3 } },
    });
    let radio = doc.new_object_id();
    let kid = |doc: &mut Document, state: &str, page: ObjectId| {
        doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Widget", "Parent" => radio, "P" => page,
            "AS" => if state == "A" { "A" } else { "Off" }, "Rect" => boxed(50),
            "AP" => dictionary! { "N" => dictionary! { state => ap4, "Off" => ap3 } },
        })
    };
    let (a, b) = (kid(&mut doc, "A", pages[0]), kid(&mut doc, "B", pages[1]));
    doc.objects.insert(
        radio,
        dictionary! {
            "FT" => "Btn", "Ff" => 32768, "T" => Object::string_literal("shape"), "V" => "A",
            "Kids" => vec![a.into(), b.into()],
        }
        .into(),
    );
    let address = doc.new_object_id();
    let street = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "T" => Object::string_literal("street"),
        "V" => Object::string_literal("Main"), "Parent" => address, "Rect" => boxed(70),
        "P" => pages[0],
    });
    doc.objects.insert(
        address,
        dictionary! { "T" => Object::string_literal("address"), "Kids" => vec![street.into()] }
            .into(),
    );
    let signature = doc.add_object(dictionary! { "Type" => "Sig", "Filter" => "Adobe.PPKLite" });
    let signed = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Sig", "T" => Object::string_literal("sig"),
        "V" => signature, "Rect" => boxed(90), "P" => pages[1],
    });
    let empty = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Sig", "T" => Object::string_literal("sig2"),
        "Rect" => boxed(110), "P" => pages[1],
    });
    set_in(
        &mut doc,
        pages[0],
        "Annots",
        vec![name.into(), agree.into(), a.into(), street.into()],
    );
    set_in(
        &mut doc,
        pages[1],
        "Annots",
        vec![b.into(), signed.into(), empty.into()],
    );
    let fields: Vec<Object> = [name, agree, radio, address, signed, empty]
        .map(Object::from)
        .to_vec();
    let acro = doc.add_object(dictionary! {
        "Fields" => fields, "DA" => Object::string_literal("/Helv 0 Tf 0 g"), "Q" => 1,
        "DR" => dictionary! { "Font" => dictionary! { "Helv" => font } },
        "NeedAppearances" => true,
    });
    set_in_catalog(&mut doc, "AcroForm", acro);
    saved(doc)
}

fn fields_of(bytes: &[u8]) -> Vec<Field> {
    let session = session(bytes, None);
    session
        .annotations()
        .into_iter()
        .filter_map(|l| match l.annot {
            Annot::Field(f) => Some(f),
            _ => None,
        })
        .collect()
}

/// The names of the fields in `/Fields`.
fn roots_of(bytes: &[u8]) -> Vec<String> {
    let doc = Document::load_mem(bytes).unwrap();
    let mut names: Vec<String> = form::acro_form(&doc)
        .unwrap()
        .get(b"Fields")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let dict = doc.get_dictionary(r.as_reference().unwrap()).unwrap();
            String::from_utf8_lossy(dict.get(b"T").unwrap().as_str().unwrap()).into_owned()
        })
        .collect();
    names.sort();
    names
}

fn names_of(bytes: &[u8]) -> Vec<String> {
    let mut names: Vec<String> = fields_of(bytes).into_iter().map(|f| f.name).collect();
    names.sort();
    names.dedup();
    names
}

/// The widgets know their page, the tree is whole and every root is in `/Fields`.
fn assert_form_whole(bytes: &[u8]) {
    let doc = Document::load_mem(bytes).unwrap();
    let acro = form::acro_form(&doc).unwrap();
    let roots: Vec<ObjectId> = acro
        .get(b"Fields")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o.as_reference().unwrap())
        .collect();
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    for &page in &pages {
        let annots = doc.get_dictionary(page).unwrap().get(b"Annots");
        for annot in annots.iter().flat_map(|a| a.as_array().unwrap()) {
            let id = annot.as_reference().unwrap();
            let dict = doc.get_dictionary(id).unwrap();
            if dict.get(b"Subtype").unwrap().as_name().unwrap() != b"Widget" {
                continue;
            }
            assert_eq!(dict.get(b"P").unwrap().as_reference().unwrap(), page);
            let mut top = id;
            for _ in 0..10 {
                match doc.get_dictionary(top).unwrap().get(b"Parent") {
                    Ok(p) => {
                        let parent = p.as_reference().unwrap();
                        let kids = doc.get_dictionary(parent).unwrap().get(b"Kids").unwrap();
                        assert!(kids.as_array().unwrap().contains(&Object::Reference(top)));
                        top = parent;
                    }
                    Err(_) => break,
                }
            }
            assert!(roots.contains(&top), "{top:?} is not in /Fields");
        }
    }
    for root in roots {
        let kids = doc.get_dictionary(root).unwrap().get(b"Kids");
        for kid in kids.iter().flat_map(|k| k.as_array().unwrap()) {
            let kid = doc.get_dictionary(kid.as_reference().unwrap()).unwrap();
            assert!(kid.has(b"Parent"));
        }
    }
}

#[test]
fn two_copies_of_a_filled_form_keep_every_value_and_have_names_of_their_own() {
    let source = form_source("Helvetica");
    // One file alone: the signed field is not carried, the empty one is.
    let alone = merged_all(&[&source]);
    assert_eq!(
        names_of(&alone),
        ["address.street", "agree", "name", "shape"]
    );
    assert_eq!(
        roots_of(&alone),
        ["address", "agree", "name", "shape", "sig2"]
    );
    assert_form_whole(&alone);
    assert_closed(&alone, 2);

    let out = merged_all(&[&source, &source]);
    assert_eq!(
        names_of(&out),
        [
            "address.street",
            "address_2.street",
            "agree",
            "agree_2",
            "name",
            "name_2",
            "shape",
            "shape_2"
        ]
    );
    assert_eq!(
        roots_of(&out),
        [
            "address",
            "address_2",
            "agree",
            "agree_2",
            "name",
            "name_2",
            "shape",
            "shape_2",
            "sig2",
            "sig2_2"
        ]
    );
    assert_form_whole(&out);
    assert_closed(&out, 4);
    let fields = fields_of(&out);
    for (name, value) in [
        ("name", "Ann"),
        ("name_2", "Ann"),
        ("address.street", "Main"),
        ("address_2.street", "Main"),
    ] {
        let field = fields.iter().find(|f| f.name == name).unwrap();
        assert_eq!(field.value, value, "{name}");
    }
    let checked = |name: &str| {
        fields
            .iter()
            .filter(|f| f.name == name && f.checked)
            .count()
    };
    assert_eq!((checked("agree"), checked("agree_2")), (1, 1));
    // The radio buttons of the second copy are on the pages of the second copy.
    let on_page = |name: &str| -> Vec<usize> {
        fields
            .iter()
            .filter(|f| f.name == name)
            .map(|f| f.page)
            .collect()
    };
    assert_eq!(on_page("shape_2"), [2, 3]);
    assert_eq!(on_page("shape"), [0, 1]);
    // One resource dictionary, shared; defaults written onto the roots.
    let doc = Document::load_mem(&out).unwrap();
    let acro = form::acro_form(&doc).unwrap();
    assert_eq!(
        acro.get(b"NeedAppearances").unwrap(),
        &Object::Boolean(true)
    );
    assert!(!acro.has(b"XFA") && !acro.has(b"CO") && !acro.has(b"SigFlags"));
    let fonts = doc
        .dereference(acro.get(b"DR").unwrap())
        .unwrap()
        .1
        .as_dict()
        .unwrap()
        .get(b"Font")
        .unwrap()
        .as_dict()
        .unwrap();
    assert_eq!(fonts.len(), 1, "an equal font is shared: {fonts:?}");
    let named = doc
        .objects
        .values()
        .filter_map(|o| o.as_dict().ok())
        .filter(|d| d.get(b"T").ok().and_then(|t| t.as_str().ok()) == Some(b"address_2"))
        .count();
    assert_eq!(named, 1);
    let root = doc
        .objects
        .values()
        .filter_map(|o| o.as_dict().ok())
        .find(|d| d.get(b"T").ok().and_then(|t| t.as_str().ok()) == Some(b"address"))
        .unwrap();
    assert_eq!(
        root.get(b"DA").unwrap().as_str().unwrap(),
        b"/Helv 0 Tf 0 g"
    );
    assert_eq!(root.get(b"Q").unwrap().as_i64().unwrap(), 1);
    // PDFium opens it and shows the widgets.
    if let Some(seen) = look(&out, None, 2) {
        assert_eq!(seen.pages, 4);
        assert_eq!(seen.annots, 4, "widgets of the third page");
    }
    if let Some(seen) = look(&out, None, 3) {
        assert_eq!(seen.annots, 2, "the radio button and the empty signature");
    }
}

#[test]
fn only_the_fields_of_the_taken_pages_come_along() {
    let source = form_source("Helvetica");
    let out = merged_of(&[(&source, &[0])]);
    assert_eq!(names_of(&out), ["address.street", "agree", "name", "shape"]);
    assert_form_whole(&out);
    assert_closed(&out, 1);
    // The radio group has its one widget; the other is not in the file.
    let doc = Document::load_mem(&out).unwrap();
    let widgets = doc
        .objects
        .values()
        .filter_map(|o| o.as_dict().ok())
        .filter(|d| d.get(b"Subtype").ok().and_then(|t| t.as_name().ok()) == Some(b"Widget"))
        .count();
    assert_eq!(widgets, 4);
    // A signature field that is empty goes along, with the page it is on.
    let out = merged_of(&[(&source, &[1, 1, 0])]);
    // Page 2 twice (a run of its own each), then page 1.
    assert_eq!(
        roots_of(&out),
        [
            "address", "agree", "name", "shape", "shape_2", "sig2", "sig2_2"
        ]
    );
    assert_closed(&out, 3);
    assert_form_whole(&out);
}

#[test]
fn resources_with_one_name_but_different_fonts_are_told_apart() {
    let helvetica = form_source("Helvetica");
    let courier = form_source("Courier");
    let out = merged_all(&[&helvetica, &courier, &courier]);
    let doc = Document::load_mem(&out).unwrap();
    let acro = form::acro_form(&doc).unwrap();
    let resources = doc
        .dereference(acro.get(b"DR").unwrap())
        .unwrap()
        .1
        .as_dict()
        .unwrap();
    let fonts = resources.get(b"Font").unwrap().as_dict().unwrap();
    let mut names: Vec<String> = fonts
        .iter()
        .map(|(k, _)| String::from_utf8_lossy(k).into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        ["Helv", "Helv_2"],
        "the second Courier is the first one"
    );
    let base = |name: &str| -> String {
        let font = doc
            .dereference(fonts.get(name.as_bytes()).unwrap())
            .unwrap()
            .1;
        String::from_utf8_lossy(
            font.as_dict()
                .unwrap()
                .get(b"BaseFont")
                .unwrap()
                .as_name()
                .unwrap(),
        )
        .into_owned()
    };
    assert_eq!(
        (base("Helv").as_str(), base("Helv_2").as_str()),
        ("Helvetica", "Courier")
    );
    // The fields of the second file use the new name; the others keep theirs.
    let da_of = |name: &str| -> Vec<u8> {
        doc.objects
            .values()
            .filter_map(|o| o.as_dict().ok())
            .find(|d| d.get(b"T").ok().and_then(|t| t.as_str().ok()) == Some(name.as_bytes()))
            .and_then(|d| d.get(b"DA").ok()?.as_str().ok().map(<[u8]>::to_vec))
            .unwrap()
    };
    assert_eq!(da_of("name"), b"/Helv 12 Tf 0 g");
    assert_eq!(da_of("name_2"), b"/Helv_2 12 Tf 0 g");
    assert_eq!(da_of("name_3"), b"/Helv_2 12 Tf 0 g");
    // Defaults of the form of that source are written onto its roots.
    assert_eq!(da_of("address_2"), b"/Helv_2 0 Tf 0 g");
    assert_eq!(da_of("address"), b"/Helv 0 Tf 0 g");
    assert_closed(&out, 6);
}

#[test]
fn font_names_are_replaced_as_names_not_as_text() {
    let map: HashMap<Vec<u8>, Vec<u8>> = [(b"Helv".to_vec(), b"Helv_2".to_vec())].into();
    let run = |da: &str| String::from_utf8(rename_fonts(da.as_bytes(), &map)).unwrap();
    assert_eq!(run("/Helv 12 Tf 0 g"), "/Helv_2 12 Tf 0 g");
    assert_eq!(run("0 g /Helv 0 Tf"), "0 g /Helv_2 0 Tf");
    assert_eq!(run("/Helvetica 12 Tf"), "/Helvetica 12 Tf");
    assert_eq!(run("/Helv/Other 1 Tf"), "/Helv_2/Other 1 Tf");
    assert_eq!(
        run("(a /Helv \\) /Helv) /Helv 1 Tf"),
        "(a /Helv \\) /Helv) /Helv_2 1 Tf"
    );
    assert_eq!(run("(unclosed /Helv"), "(unclosed /Helv");
    assert_eq!(run(""), "");
}

#[test]
fn names_that_are_taken_are_not_used_again() {
    let source = form_source("Helvetica");
    // A file whose field is called as the renamed one of the first.
    let mut doc = Document::load_mem(&source).unwrap();
    let target = doc
        .objects
        .iter()
        .find(|(_, o)| {
            o.as_dict()
                .ok()
                .and_then(|d| d.get(b"T").ok()?.as_str().ok())
                == Some(b"name")
        })
        .map(|(id, _)| *id)
        .unwrap();
    set_in(&mut doc, target, "T", Object::string_literal("name_2"));
    let odd = saved(doc);
    let out = merged_all(&[&source, &source, &odd]);
    let names = names_of(&out);
    assert!(
        names.contains(&"name".into()) && names.contains(&"name_2".into()),
        "{names:?}"
    );
    assert!(
        names.contains(&"name_2_2".into()) && names.contains(&"address_3.street".into()),
        "{names:?}"
    );
    // Every root has a name of its own.
    let doc = Document::load_mem(&out).unwrap();
    let roots = form::acro_form(&doc)
        .unwrap()
        .get(b"Fields")
        .unwrap()
        .as_array()
        .unwrap()
        .clone();
    let mut seen = HashSet::new();
    for root in roots {
        let dict = doc.get_dictionary(root.as_reference().unwrap()).unwrap();
        assert!(seen.insert(dict.get(b"T").unwrap().as_str().unwrap().to_vec()));
    }
}

#[test]
fn damaged_sources_do_not_stop_the_merge() {
    let source = form_source("Helvetica");
    let mut doc = Document::load_mem(&source).unwrap();
    let find = |doc: &Document, name: &str| -> ObjectId {
        doc.objects
            .iter()
            .find(|(_, o)| {
                o.as_dict()
                    .ok()
                    .and_then(|d| d.get(b"T").ok()?.as_str().ok())
                    == Some(name.as_bytes())
            })
            .map(|(id, _)| *id)
            .unwrap()
    };
    // A cycle of parents, kids that are no array, a direct widget, a link without a target and one
    // that leads to a page that does not exist.
    let (address, street, name, agree) = (
        find(&doc, "address"),
        find(&doc, "street"),
        find(&doc, "name"),
        find(&doc, "agree"),
    );
    set_in(&mut doc, address, "Parent", street);
    set_in(&mut doc, name, "Kids", 5);
    set_in(&mut doc, agree, "Parent", agree);
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    let direct = dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "T" => Object::string_literal("direct"),
        "Rect" => boxed(130),
    };
    let nowhere = dictionary! {
        "Type" => "Annot", "Subtype" => "Link", "Rect" => boxed(150),
        "Dest" => vec![Object::Reference((9999, 0)), "Fit".into()],
    };
    let broken = dictionary! {
        "Type" => "Annot", "Subtype" => "Link", "Rect" => boxed(170), "A" => 7,
    };
    let mut annots = doc
        .get_dictionary(pages[0])
        .unwrap()
        .get(b"Annots")
        .unwrap()
        .as_array()
        .unwrap()
        .clone();
    annots.extend([direct.into(), nowhere.into(), broken.into()]);
    set_in(&mut doc, pages[0], "Annots", annots);
    let bad = saved(doc);
    let out = merged_all(&[&bad, &bad]);
    let doc = Document::load_mem(&out).unwrap();
    assert_eq!(doc.get_pages().len(), 4);
    let names = names_of(&out);
    assert!(!names.contains(&"direct".to_string()), "{names:?}");
    assert!(names.contains(&"name_2".to_string()), "{names:?}");
    assert_closed(&out, 4);
}

#[test]
fn an_encrypted_source_keeps_its_links() {
    let locked = encrypted_with(false, "heslo", Permissions::all(), |doc| {
        let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
        let to = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Link", "Rect" => boxed(10),
            "Dest" => vec![pages[1].into(), "Fit".into()],
        });
        let web = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Link", "Rect" => boxed(30),
            "A" => dictionary! { "S" => "URI", "URI" => Object::string_literal("https://a.b") },
        });
        set_in(doc, pages[0], "Annots", vec![to.into(), web.into()]);
    });
    assert_eq!(
        Source::open(&locked, None).err(),
        Some(EditError::Encrypted)
    );
    let source = Source::open(&locked, Some("heslo")).unwrap();
    let mut merger = Merger::new(true, false);
    merger.add(&source, &[0, 1], "a").unwrap();
    merger.add(&source, &[0, 1], "a").unwrap();
    let out = merger.finish().unwrap();
    assert_eq!(links_of(&out)[2], ["10 to 3", "30 uri https://a.b"]);
    assert_closed(&out, 4);
}

#[test]
fn web_bookmarks_come_along_with_their_colour() {
    let source = linked();
    let out = merged_of(&[(&source, &[0, 2])]);
    let doc = Document::load_mem(&out).unwrap();
    let find = |title: &str| -> Dictionary {
        doc.objects
            .values()
            .filter_map(|o| o.as_dict().ok())
            .find(|d| d.get(b"Title").ok().and_then(|t| t.as_str().ok()) == Some(title.as_bytes()))
            .unwrap_or_else(|| panic!("no {title}"))
            .clone()
    };
    let web = find("Web");
    assert_eq!(web.get(b"C").unwrap().as_array().unwrap().len(), 3);
    assert_eq!(web.get(b"F").unwrap().as_i64().unwrap(), 2);
    let action = web.get(b"A").unwrap().as_dict().unwrap();
    assert_eq!(
        action.get(b"URI").unwrap().as_str().unwrap(),
        b"https://example.org/b"
    );
    assert!(!action.has(b"Next"));
    let third = find("Third");
    assert!(third.has(b"Dest") && !third.has(b"A"));
    let slots = doc
        .get_pages()
        .into_values()
        .enumerate()
        .map(|(i, id)| (id, i))
        .collect();
    let tree = outline_io::read_with_base(&doc, &slots, 2).0;
    let targets: Vec<_> = tree.iter().map(|n| n.target.clone()).collect();
    assert!(matches!(targets[0], outline::OutlineTarget::Kept));
    assert!(matches!(
        targets[1],
        outline::OutlineTarget::Page { slot: 1, .. }
    ));
    assert_closed(&out, 2);
}

#[test]
fn split_and_merge_again_keeps_links_and_labels() {
    let source = linked();
    let splitter = Splitter::open(&source, None).unwrap();
    let parts: Vec<Vec<u8>> = [vec![0, 1], vec![2]]
        .iter()
        .map(|p| splitter.part(p).unwrap())
        .collect();
    let out = merged_all(&[&parts[0], &parts[1]]);
    let found = links_of(&out);
    // The link to page 2 stays inside its part; the web link too.
    assert!(found[0].contains(&"80 to 1".to_string()), "{found:?}");
    assert!(found[0].contains(&"60 uri https://example.org".to_string()));
    let ranges = labels::read(&Document::load_mem(&out).unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(
        (0..3)
            .map(|p| labels::format(&ranges, p))
            .collect::<Vec<_>>(),
        ["i", "ii", "1"]
    );
    assert_closed(&out, 3);
}
