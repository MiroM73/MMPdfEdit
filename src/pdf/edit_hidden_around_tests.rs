//! Hidden layers (#184), what is not in the content of the pages: annotations and fields, the structure
//! tree, the list of layers.

use lopdf::{Document, Object, ObjectId, dictionary};

use super::hidden_tests::{BODY, HIDDEN, LAYERS, Layered, SHOWN, check, group, refs};
use super::redact_tests::{literal, numbers};
use super::*;

#[test]
fn annotations_of_a_hidden_layer_go_with_popup_replies_and_field() {
    let mut l = Layered::new();
    let page = l.page(BODY, dictionary! {});
    let rect = || numbers(&[10.0, 10.0, 90.0, 40.0]);
    let (off, on) = (l.off, l.on);
    let doc = &mut l.b.doc;
    let note = doc.new_object_id();
    let popup = doc.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Popup",
    "Rect" => rect(), "Parent" => note, "F" => 2, "Contents" => literal("SECRET-POPUP") });
    doc.objects.insert(
        note,
        dictionary! { "Type" => "Annot", "Subtype" => "Text", "Rect" => rect(), "OC" => off,
        "F" => 2, "Contents" => literal("SECRET-NOTE"), "Popup" => popup }
        .into(),
    );
    let reply = doc.add_object(
        dictionary! { "Type" => "Annot", "Subtype" => "Text", "F" => 2,
        "Rect" => rect(), "Contents" => literal("SECRET-REPLY"), "IRT" => note },
    );
    let second = doc.add_object(
        dictionary! { "Type" => "Annot", "Subtype" => "Text", "F" => 2,
        "Rect" => rect(), "Contents" => literal("SECRET-SECOND"), "IRT" => reply },
    );
    let link = doc.add_object(
        dictionary! { "Type" => "Annot", "Subtype" => "Link", "OC" => off,
        "Rect" => rect(), "A" => dictionary! { "S" => "URI", "URI" => literal("SECRET-LINK") } },
    );
    let seen = doc.add_object(
        dictionary! { "Type" => "Annot", "Subtype" => "Link", "OC" => on,
        "Rect" => rect(), "A" => dictionary! { "S" => "URI", "URI" => literal("SEEN-LINK") } },
    );
    // The widgets are hidden by their flags too: PDFium does not ask the layer of a field.
    // A field that is its widget, one above its only widget, and one with a widget left.
    let single = doc.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Widget", "OC" => off,
    "F" => 2, "Rect" => rect(), "FT" => "Tx", "T" => literal("a"), "V" => literal("SECRET-VALUE") });
    let above = doc.new_object_id();
    let below = doc.add_object(
        dictionary! { "Type" => "Annot", "Subtype" => "Widget", "OC" => off,
        "F" => 2, "Rect" => rect(), "Parent" => above },
    );
    let kids = doc.add_object(refs(&[below]));
    doc.objects.insert(
        above,
        dictionary! { "FT" => "Tx", "T" => literal("SECRET-FIELD"), "Kids" => kids }.into(),
    );
    let shared = doc.new_object_id();
    let widget = |layer: ObjectId| {
        dictionary! { "Type" => "Annot", "Subtype" => "Widget", "OC" => layer, "F" => 2,
        "Rect" => rect(), "Parent" => shared }
    };
    let (gone, left) = (doc.add_object(widget(off)), doc.add_object(widget(on)));
    doc.objects.insert(
        shared,
        dictionary! { "FT" => "Tx", "T" => literal("SHARED-FIELD"), "Kids" => refs(&[gone, left]) }
            .into(),
    );
    let form = doc.add_object(dictionary! { "Fields" => refs(&[single, above, shared]) });
    let catalog = l.b.catalog;
    l.b.set(catalog, "AcroForm", form);
    l.b.set(
        page,
        "Annots",
        refs(&[
            note, popup, second, reply, link, seen, single, below, gone, left,
        ]),
    );
    let new = check(
        l.b.finish(),
        LAYERS,
        &[
            "SECRET-NOTE",
            "SECRET-POPUP",
            "SECRET-LINK",
            "SECRET-VALUE",
            "SECRET-FIELD",
            "SECRET-REPLY",
            "SECRET-SECOND",
        ],
        &["SEEN-LINK", "SHARED-FIELD", "BODY"],
    );
    let doc = Document::load_mem(&new).unwrap();
    let page = doc.get_dictionary(doc.get_pages()[&1]).unwrap();
    let (_, annots) = doc.dereference(page.get(b"Annots").unwrap()).unwrap();
    assert_eq!(annots.as_array().unwrap().len(), 2);
    assert!(!doc.objects.values().any(|o| matches!(o,
        Object::Dictionary(d) if d.has(b"IRT"))));
}

/// The texts of a tagged document that repeat what was hidden, and those around it in the content.
#[test]
fn the_texts_of_the_structure_tree_go_too() {
    let mut l = Layered::new();
    let props =
        l.b.doc
            .add_object(dictionary! { "MCID" => 2, "ActualText" => literal("SECRET-PROP") });
    let mut properties = l.properties();
    properties.set("P2", props);
    let page = l.page(
        "/P <</MCID 0>> BDC BT /F1 20 Tf 50 700 Td (BODY) Tj ET EMC
         /OC /Off BDC /P <</MCID 1 /ActualText (SECRET-ACTUAL)>> BDC 0 0 9 9 re f EMC
         /Span /P2 BDC 9 9 9 9 re f EMC EMC
         /Span <</ActualText (SECRET-AROUND)>> BDC 50 50 9 9 re f /OC /Off BDC 1 1 9 9 re f EMC EMC
         /OC /Off BDC /Note <</T (SECRET-POINT)>> DP EMC",
        dictionary! { "Properties" => properties },
    );
    let doc = &mut l.b.doc;
    let tree = doc.new_object_id();
    let mut element = |mcid: i64, text: &str| {
        doc.add_object(
            dictionary! { "Type" => "StructElem", "S" => "P", "P" => tree, "Pg" => page,
            "K" => mcid, "Alt" => literal(text) },
        )
    };
    let kids = [
        element(0, "KEPT-ALT"),
        element(1, "SECRET-ALT"),
        element(2, "SECRET-OTHER"),
    ];
    doc.objects.insert(
        tree,
        dictionary! { "Type" => "StructTreeRoot", "K" => refs(&kids) }.into(),
    );
    let catalog = l.b.catalog;
    l.b.set(catalog, "StructTreeRoot", tree);
    check(
        l.b.finish(),
        LAYERS,
        &[
            "SECRET-ACTUAL",
            "SECRET-PROP",
            "SECRET-AROUND",
            "SECRET-POINT",
            "SECRET-ALT",
            "SECRET-OTHER",
        ],
        &["KEPT-ALT", "BODY"],
    );
}

/// The list: a layer that something still names stays with its state, the others keep theirs.
#[test]
fn the_list_of_layers_keeps_the_others_as_they_were() {
    let mut l = Layered::new();
    let doc = &mut l.b.doc;
    let more: Vec<ObjectId> = ["NAMED-OFF", "EMPTY-ON", "LOCKED-ON", "INNER-ON"]
        .iter()
        .map(|name| group(doc, name))
        .collect();
    let [named, empty, locked, inner] = more[..] else {
        panic!()
    };
    let either = doc.add_object(dictionary! {
        "Type" => "OCMD", "OCGs" => refs(&[named, l.on]), "P" => "AnyOn",
    });
    let (on, off, catalog) = (l.on, l.off, l.b.catalog);
    let config = dictionary! {
        "OFF" => refs(&[off, named]),
        "Locked" => refs(&[off, locked]),
        "RBGroups" => vec![refs(&[off, locked]), refs(&[off])],
        "Order" => vec![on.into(), off.into(), refs(&[inner]),
            vec![literal("SECRET-HEAD"), off.into()].into(), named.into(), empty.into()],
        "AS" => vec![dictionary! { "Event" => "Print", "Category" => vec!["Print".into()],
            "OCGs" => refs(&[off, on]) }.into()],
    };
    l.b.set(
        catalog,
        "OCProperties",
        dictionary! {
            "OCGs" => refs(&[on, off, named, empty, locked, inner]),
            "Configs" => vec![config.clone().into()],
            "D" => config,
        },
    );
    let action = dictionary! { "S" => "SetOCGState",
    "State" => vec!["Toggle".into(), off.into(), on.into()] };
    let mut properties = l.properties();
    properties.set("Either", either);
    let page = l.page(
        &format!("{BODY}{HIDDEN}{SHOWN}/OC /Either BDC BT /F1 9 Tf (EITHER) Tj ET EMC"),
        dictionary! { "Properties" => properties },
    );
    let link = dictionary! { "Type" => "Annot", "Subtype" => "Link", "A" => action,
    "Rect" => numbers(&[10.0, 10.0, 90.0, 40.0]) };
    let link = l.b.doc.add_object(link);
    l.b.set(page, "Annots", refs(&[link]));
    let new = check(
        l.b.finish(),
        LAYERS,
        &["SECRET-LAYER", "SECRET-HEAD", "SECRET"],
        &["NAMED-OFF", "EMPTY-ON", "LOCKED-ON", "INNER-ON", "EITHER"],
    );
    let doc = Document::load_mem(&new).unwrap();
    let name = |o: &Object| -> String {
        let dict = doc.get_dictionary(o.as_reference().unwrap()).unwrap();
        label_text(dict.get(b"Name").unwrap().as_str().unwrap())
    };
    let (_, all) = doc
        .dereference(doc.catalog().unwrap().get(b"OCProperties").unwrap())
        .unwrap();
    let all = all.as_dict().unwrap();
    let configs = all.get(b"Configs").unwrap().as_array().unwrap();
    for config in [all.get(b"D").unwrap(), &configs[0]] {
        let config = config.as_dict().unwrap();
        let list = |key: &[u8]| -> Vec<String> {
            let list = config.get(key).unwrap().as_array().unwrap();
            list.iter().map(name).collect()
        };
        assert_eq!(list(b"OFF"), ["NAMED-OFF"]);
        assert_eq!(list(b"Locked"), ["LOCKED-ON"]);
        // What was below the layer takes its place.
        assert_eq!(
            list(b"Order"),
            ["VISIBLE-LAYER", "INNER-ON", "NAMED-OFF", "EMPTY-ON"]
        );
        assert_eq!(
            config.get(b"RBGroups").unwrap().as_array().unwrap().len(),
            1
        );
    }
    let mut dicts = doc.objects.values().filter_map(|o| o.as_dict().ok());
    let action = dicts.find_map(|d| d.get(b"A").ok()).unwrap();
    let text = format!("{action:?}");
    assert!(!text.contains("null") && !text.contains("Null"), "{text}");
}
