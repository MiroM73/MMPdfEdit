//! Sanitize Document (#111): every item removes what it says, an item that is not chosen stays,
//! and the copy is read back object by object (the copy keeps its objects in object streams, so a
//! search of the raw bytes proves nothing).

use lopdf::{Dictionary, Document, Object, Stream, dictionary};

use super::insert_tests::holds;
use super::tests::{modern, saved, xref_stream};
use super::*;
use crate::pdf::pdfium::{PdfiumBackend, lock_engine};

fn boxed(a: i64, b: i64, c: i64, d: i64) -> Vec<Object> {
    vec![a.into(), b.into(), c.into(), d.into()]
}

fn text(value: &str) -> Object {
    Object::string_literal(value)
}

fn script(js: &str) -> Dictionary {
    dictionary! { "S" => "JavaScript", "JS" => text(js) }
}

fn packed(content: &str) -> Stream {
    let mut stream = Stream::new(dictionary! {}, content.as_bytes().to_vec());
    stream.compress().unwrap();
    stream
}

/// A file with something of every item, each with a text of its own.
fn full() -> Document {
    let mut doc = Document::with_version("1.7");
    let root = doc.new_object_id();
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    let page = doc.new_object_id();

    let data = |doc: &mut Document, name: &str, content: &str| {
        let mut file = packed(content);
        file.dict.set("Type", "EmbeddedFile");
        let file = doc.add_object(file);
        doc.add_object(dictionary! {
            "Type" => "Filespec", "F" => text(name), "EF" => dictionary! { "F" => file },
        })
    };
    let attached = data(&mut doc, "ATTACHED-NAME", "ATTACHED-DATA");
    let on_page = data(&mut doc, "ATTACHED-ANNOT", "ANNOT-DATA");

    let popup = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Popup", "Rect" => boxed(50, 50, 90, 90), "Parent" => page,
    });
    let comment = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Text", "Rect" => boxed(10, 10, 30, 30),
        "Contents" => text("COMMENT-TEXT"), "Popup" => popup, "P" => page,
    });
    let link = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Link", "Rect" => boxed(0, 0, 20, 20),
        "A" => dictionary! { "S" => "URI", "URI" => text("http://LINK-URL") },
    });
    let widget = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "T" => text("f"),
        "V" => text("FIELD-VALUE"), "Rect" => boxed(40, 10, 90, 30), "P" => page,
    });
    let attachment = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "FileAttachment", "Rect" => boxed(100, 10, 120, 30),
        "FS" => on_page, "P" => page,
    });
    let thumb = doc.add_object(Stream::new(
        dictionary! { "Width" => 1, "Height" => 1, "ColorSpace" => "DeviceGray",
        "BitsPerComponent" => 8 },
        b"THUMB-DATA".to_vec(),
    ));
    let layer = doc.add_object(dictionary! { "Type" => "OCG", "Name" => text("LAYER-NAME") });
    let content = doc.add_object(packed(
        "BT /F1 24 Tf 20 100 Td (BODY-TEXT) Tj ET /OC /L1 BDC BT /F1 9 Tf (LAYER-TEXT) Tj ET EMC \
         BT 3 Tr /F1 9 Tf (INVISIBLE-TEXT) Tj ET",
    ));
    doc.objects.insert(
        page,
        dictionary! {
            "Type" => "Page", "Parent" => root, "Contents" => content,
            "MediaBox" => boxed(0, 0, 300, 200),
            "Resources" => dictionary! {
                "Font" => dictionary! { "F1" => font },
                "Properties" => dictionary! { "L1" => layer },
            },
            "Annots" => vec![comment.into(), popup.into(), link.into(), widget.into(),
                attachment.into()],
            "Thumb" => thumb,
            "AA" => dictionary! { "O" => script("JS-PAGE") },
        }
        .into(),
    );
    doc.objects.insert(
        root,
        dictionary! { "Type" => "Pages", "Count" => 1, "Kids" => vec![Object::Reference(page)] }
            .into(),
    );

    let item = doc.add_object(dictionary! {
        "Title" => text("BOOKMARK-TITLE"), "Dest" => vec![page.into(), "Fit".into()],
    });
    let outlines = doc.add_object(dictionary! {
        "Type" => "Outlines", "First" => item, "Last" => item, "Count" => 1,
    });
    let form = doc.add_object(dictionary! { "Fields" => vec![Object::Reference(widget)] });
    let run = doc.add_object(script("JS-NAMES"));
    let xmp = {
        let mut stream = packed("<x:xmpmeta>XMP-SECRET</x:xmpmeta>");
        stream.dict.set("Type", "Metadata");
        stream.dict.set("Subtype", "XML");
        doc.add_object(stream)
    };
    let catalog = doc.add_object(dictionary! {
        "Type" => "Catalog", "Pages" => root, "Outlines" => outlines, "AcroForm" => form,
        "OCProperties" => dictionary! {
            "OCGs" => vec![Object::Reference(layer)],
            "D" => dictionary! { "OFF" => vec![Object::Reference(layer)] },
        },
        "PageMode" => "UseOutlines", "Metadata" => xmp, "OpenAction" => script("JS-OPEN"),
        "Names" => dictionary! {
            "EmbeddedFiles" => dictionary! { "Names" => vec![text("one"), attached.into()] },
            "JavaScript" => dictionary! { "Names" => vec![text("init"), run.into()] },
        },
    });
    doc.trailer.set("Root", catalog);
    let info = doc.add_object(dictionary! { "Title" => text("META-TITLE") });
    doc.trailer.set("Info", info);
    doc
}

/// Every text of the item, which is the proof that it went.
fn secrets(item: Item) -> &'static [&'static str] {
    match item {
        Item::Metadata => &["META-TITLE", "XMP-SECRET"],
        Item::Attachments => &[
            "ATTACHED-NAME",
            "ATTACHED-DATA",
            "ATTACHED-ANNOT",
            "ANNOT-DATA",
        ],
        Item::Comments => &["COMMENT-TEXT"],
        Item::Forms => &["FIELD-VALUE"],
        Item::Scripts => &["JS-NAMES", "JS-OPEN", "JS-PAGE"],
        Item::Links => &["LINK-URL"],
        Item::Thumbnails => &["THUMB-DATA"],
        Item::Bookmarks => &["BOOKMARK-TITLE"],
        Item::HiddenLayers => &["LAYER-NAME", "LAYER-TEXT"],
        Item::HiddenText => &["INVISIBLE-TEXT"],
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn mentions(object: &Object, needle: &str) -> bool {
    let bytes = needle.as_bytes();
    let in_dict = |dict: &Dictionary| {
        dict.iter()
            .any(|(k, v)| contains(k, bytes) || mentions(v, needle))
    };
    match object {
        Object::String(text, _) | Object::Name(text) => contains(text, bytes),
        Object::Array(list) => list.iter().any(|o| mentions(o, needle)),
        Object::Dictionary(dict) => in_dict(dict),
        Object::Stream(stream) => {
            let content = stream
                .decompressed_content()
                .unwrap_or_else(|_| stream.content.clone());
            contains(&content, bytes) || in_dict(&stream.dict)
        }
        _ => false,
    }
}

/// Whether the text is anywhere in the file: in its bytes, in a stream, in an object that sits in
/// an object stream.
fn there(bytes: &[u8], needle: &str) -> bool {
    if holds(bytes, needle) {
        return true;
    }
    let doc = Document::load_mem(bytes).expect("the copy is a file");
    doc.objects.values().any(|o| mentions(o, needle))
        || doc.trailer.iter().any(|(_, v)| mentions(v, needle))
}

fn copy(file: &[u8], items: Items) -> Vec<u8> {
    sanitize(file, None, items, &Security::Keep)
        .expect("the file is sanitized")
        .bytes
}

fn files() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("plain", saved(full())),
        ("streams", xref_stream(full())),
        ("packed", modern(full())),
    ]
}

#[test]
fn the_fixture_has_every_secret_and_every_item_is_found() {
    for (kind, file) in files() {
        for item in Item::ALL {
            for secret in secrets(item) {
                assert!(there(&file, secret), "{kind}: the file has {secret}");
            }
        }
        let found = survey(&file, None).unwrap();
        // The title and the XMP packet; the file name and the file of the annotation each count.
        assert_eq!(found.count(Item::Metadata), 2, "{kind}");
        assert_eq!(found.count(Item::Attachments), 2, "{kind}");
        assert_eq!(
            found.count(Item::Comments),
            1,
            "{kind}: the popup is not another comment"
        );
        assert_eq!(found.count(Item::Forms), 1, "{kind}");
        assert_eq!(found.count(Item::Scripts), 3, "{kind}");
        assert_eq!(found.count(Item::Links), 1, "{kind}");
        assert_eq!(found.count(Item::Thumbnails), 1, "{kind}");
        assert_eq!(found.count(Item::Bookmarks), 1, "{kind}");
        assert_eq!(found.count(Item::HiddenLayers), 1, "{kind}");
        assert_eq!(found.count(Item::HiddenText), 1, "{kind}");
        // Links, fields and bookmarks change how the document works: not checked by themselves.
        let suggested = found.suggested();
        assert!(suggested.contains(Item::Metadata) && suggested.contains(Item::Scripts));
        assert!(!suggested.contains(Item::Links) && !suggested.contains(Item::Forms));
        assert!(!suggested.contains(Item::Bookmarks));
        assert!(suggested.contains(Item::HiddenLayers) && !suggested.contains(Item::HiddenText));
    }
}

#[test]
fn each_item_removes_its_own_and_nothing_else() {
    for (kind, file) in files() {
        for item in Item::ALL {
            let mut items = Items::default();
            items.set(item, true);
            let cleaned = copy(&file, items);
            for other in Item::ALL {
                // The small picture of a page shows what was hidden, or may do so.
                let with_it = other == Item::Thumbnails
                    && matches!(item, Item::HiddenLayers | Item::HiddenText);
                for secret in secrets(other) {
                    assert_eq!(
                        there(&cleaned, secret),
                        other != item && !with_it,
                        "{kind}: {secret} after {item:?}"
                    );
                }
            }
            assert!(
                there(&cleaned, "BODY-TEXT"),
                "{kind}: the page after {item:?}"
            );
            let doc = Document::load_mem(&cleaned).unwrap();
            assert_eq!(doc.get_pages().len(), 1, "{kind}: {item:?}");
        }
    }
}

#[test]
fn everything_chosen_leaves_a_plain_document() {
    for (kind, file) in files() {
        let cleaned = copy(&file, Items::all());
        for item in Item::ALL {
            for secret in secrets(item) {
                assert!(!there(&cleaned, secret), "{kind}: {secret} is still there");
            }
        }
        assert!(there(&cleaned, "BODY-TEXT"));
        let doc = Document::load_mem(&cleaned).unwrap();
        let catalog = doc.catalog().unwrap();
        for key in [&b"Outlines"[..], b"AcroForm", b"Metadata", b"OpenAction"] {
            assert!(
                !catalog.has(key),
                "{kind}: {}",
                String::from_utf8_lossy(key)
            );
        }
        assert!(!doc.trailer.has(b"Info"));
        assert_ne!(
            catalog.get(b"PageMode").and_then(Object::as_name).ok(),
            Some(&b"UseOutlines"[..]),
            "{kind}: no bookmark pane for no bookmarks"
        );
        let page = doc.get_pages().into_values().next().unwrap();
        let page = doc.get_dictionary(page).unwrap();
        assert!(
            !page.has(b"Annots") && !page.has(b"Thumb") && !page.has(b"AA"),
            "{kind}"
        );
        // The survey of the copy finds nothing more.
        let again = survey(&cleaned, None).unwrap();
        for item in Item::ALL {
            assert_eq!(again.count(item), 0, "{kind}: {item:?}");
        }
    }
}

#[test]
fn nothing_chosen_changes_nothing_but_the_old_revisions() {
    for (kind, file) in files() {
        let cleaned = copy(&file, Items::default());
        for item in Item::ALL {
            for secret in secrets(item) {
                assert!(there(&cleaned, secret), "{kind}: {secret} was lost");
            }
        }
        let before = survey(&file, None).unwrap();
        let after = survey(&cleaned, None).unwrap();
        for item in Item::ALL {
            assert_eq!(before.count(item), after.count(item), "{kind}: {item:?}");
        }
    }
}

/// An action that leads to a script by `/Next`, as a link or a bookmark holds it.
#[test]
fn a_script_behind_another_action_goes_too() {
    let mut doc = full();
    let last = doc.add_object(script("JS-CHAIN"));
    let first = doc.add_object(dictionary! {
        "S" => "GoTo", "D" => vec![Object::Null], "Next" => last,
    });
    let link = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Link", "Rect" => boxed(0, 0, 9, 9), "A" => first,
    });
    let page = doc.get_pages().into_values().next().unwrap();
    let annots = doc
        .get_dictionary_mut(page)
        .unwrap()
        .get_mut(b"Annots")
        .unwrap();
    annots.as_array_mut().unwrap().push(link.into());
    for file in [saved(doc.clone()), xref_stream(doc.clone()), modern(doc)] {
        assert!(there(&file, "JS-CHAIN"));
        let mut items = Items::default();
        items.set(Item::Scripts, true);
        let cleaned = copy(&file, items);
        assert!(!there(&cleaned, "JS-CHAIN"));
        // The link stays, without the action; the others stay as they are.
        assert!(there(&cleaned, "LINK-URL"));
        assert_eq!(survey(&cleaned, None).unwrap().count(Item::Links), 2);
    }
}

#[test]
fn a_form_without_a_widget_on_a_page_is_counted_by_its_fields() {
    let mut doc = full();
    let page = doc.get_pages().into_values().next().unwrap();
    doc.get_dictionary_mut(page).unwrap().remove(b"Annots");
    let found = survey(&saved(doc), None).unwrap();
    assert_eq!(found.count(Item::Forms), 1);
}

#[test]
fn a_file_with_nothing_to_remove_has_nothing_found() {
    let mut doc = Document::with_version("1.7");
    let root = doc.new_object_id();
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => root, "MediaBox" => boxed(0, 0, 100, 100),
    });
    doc.objects.insert(
        root,
        dictionary! { "Type" => "Pages", "Count" => 1, "Kids" => vec![Object::Reference(page)] }
            .into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => root });
    doc.trailer.set("Root", catalog);
    let found = survey(&saved(doc), None).unwrap();
    assert_eq!(found, Found::default());
}

#[test]
fn old_revisions_are_counted_and_dropped() {
    let file = saved(full());
    assert_eq!(survey(&file, None).unwrap().previous_revisions, 0);
    // A second revision, as a Save of a changed file appends it.
    let mut longer = file.clone();
    longer.extend_from_slice(b"\nxref\n0 0\ntrailer\n<< >>\nstartxref\n0\n%%EOF\n");
    assert_eq!(survey(&file, None).unwrap().previous_revisions, 0);
    assert_eq!(revisions_of(&longer), 1);
    // The copy is written once, from the objects the pages reach: no older section is in it.
    let cleaned = copy(&file, Items::default());
    assert_eq!(revisions_of(&cleaned), 0);
}

fn revisions_of(bytes: &[u8]) -> usize {
    let mark = b"startxref";
    bytes
        .windows(mark.len())
        .filter(|w| *w == mark)
        .count()
        .saturating_sub(1)
}

#[test]
fn the_copy_opens_and_shows_the_page() {
    let cleaned = copy(&modern(full()), Items::all());
    let _engine = lock_engine();
    // Without the library there is nothing to look with (the other tests of the file do not need it).
    if PdfiumBackend::load().is_err() {
        return;
    }
    let pdfium = crate::pdf::pdfium::shared();
    let doc = pdfium
        .load_pdf_from_byte_slice(&cleaned, None)
        .expect("PDFium opens the copy");
    assert_eq!(doc.pages().len(), 1);
    let shown = doc.pages().get(0).unwrap().text().unwrap().all();
    assert!(shown.contains("BODY-TEXT"), "{shown:?}");
}

/// What the file does when it is opened goes, whatever it is; a jump to a place stays.
#[test]
fn an_open_action_that_is_not_a_jump_goes() {
    let open = |action: Object| {
        let mut doc = full();
        doc.catalog_mut().unwrap().set("OpenAction", action);
        doc.catalog_mut().unwrap().remove(b"Names");
        let mut items = Items::default();
        items.set(Item::Scripts, true);
        let cleaned = copy(&saved(doc), items);
        let doc = Document::load_mem(&cleaned).unwrap();
        doc.catalog().unwrap().get(b"OpenAction").is_ok()
    };
    let tracker = dictionary! { "S" => "URI", "URI" => text("http://tracker") };
    assert!(!open(tracker.into()));
    let launch = dictionary! { "S" => "Launch", "F" => text("calc.exe") };
    assert!(!open(launch.into()));
    // A jump with something after it is not only a jump.
    let chained =
        dictionary! { "S" => "GoTo", "D" => vec![Object::Null], "Next" => script("JS-X") };
    assert!(!open(chained.into()));
    let place: Vec<Object> = vec![Object::Null, "Fit".into()];
    assert!(open(Object::Array(place)));
    let goto = dictionary! { "S" => "GoTo", "D" => vec![Object::Null, "Fit".into()] };
    assert!(open(goto.into()));
}

/// An XFA form has no field in `/Fields` and no widget; it still holds a form with its data and
/// scripts, and the window must not show "none" for it.
#[test]
fn an_xfa_only_form_is_found_and_removed() {
    let mut doc = full();
    let page = doc.get_pages().into_values().next().unwrap();
    doc.get_dictionary_mut(page).unwrap().remove(b"Annots");
    let xfa = doc.add_object(packed("<xdp>XFA-SECRET</xdp>"));
    let form = doc.add_object(dictionary! { "Fields" => Vec::<Object>::new(), "XFA" => xfa });
    doc.catalog_mut().unwrap().set("AcroForm", form);
    let file = saved(doc);
    let found = survey(&file, None).unwrap();
    assert!(found.count(Item::Forms) >= 1);
    assert!(found.count(Item::Scripts) >= 1);
    assert!(there(&file, "XFA-SECRET"));
    let mut items = Items::default();
    items.set(Item::Forms, true);
    assert!(!there(&copy(&file, items), "XFA-SECRET"));
    let mut items = Items::default();
    items.set(Item::Scripts, true);
    assert!(!there(&copy(&file, items), "XFA-SECRET"));
}

#[test]
fn an_encrypted_file_stays_encrypted() {
    let file = saved(full());
    let locked = rewrite(
        &file,
        None,
        None,
        &Security::Change(SecurityChange {
            current_owner: String::new(),
            new: Some(NewSecurity {
                open: "open".into(),
                owner: "owner".into(),
                permissions: lopdf::Permissions::all(),
            }),
        }),
        &[],
        false,
    )
    .unwrap()
    .bytes;
    assert!(survey(&locked, None).is_err());
    let cleaned = sanitize(&locked, Some("open"), Items::all(), &Security::Keep)
        .unwrap()
        .bytes;
    assert!(
        survey(&cleaned, None).is_err(),
        "the copy still asks for the password"
    );
    let found = survey(&cleaned, Some("open")).unwrap();
    assert_eq!(found.count(Item::Scripts), 0);
}

/// Real files: `MM_SANITIZE_DIR=<folder with PDFs> cargo test -q real_files -- --ignored --nocapture`.
/// Every copy has to open in PDFium with the same pages and the same text on the first one.
#[test]
#[ignore = "needs a folder of PDFs (MM_SANITIZE_DIR)"]
fn real_files_keep_their_pages() {
    let Some(dir) = std::env::var_os("MM_SANITIZE_DIR") else {
        return;
    };
    let _engine = lock_engine();
    PdfiumBackend::load().expect("PDFium");
    let pdfium = crate::pdf::pdfium::shared();
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")))
        .collect();
    files.sort();
    let mut checked = 0;
    for path in files {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        if bytes.len() > 30_000_000 {
            continue;
        }
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let Ok(before) = pdfium.load_pdf_from_byte_slice(&bytes, None) else {
            continue;
        };
        let Ok(found) = survey(&bytes, None) else {
            println!("{name}: not read by the survey");
            continue;
        };
        let mut items = Items::all();
        for item in Item::ALL {
            if let Some(blocked) = found.blocked(item) {
                println!("{name}: {item:?} cannot be removed: {blocked:?}");
                items.set(item, false);
            }
        }
        let cleaned = match sanitize(&bytes, None, items, &Security::Keep) {
            Ok(done) => done.bytes,
            Err(e) => {
                println!("{name}: not sanitized: {e}");
                continue;
            }
        };
        let after = pdfium
            .load_pdf_from_byte_slice(&cleaned, None)
            .unwrap_or_else(|e| panic!("{name}: the copy does not open: {e:?}"));
        assert_eq!(before.pages().len(), after.pages().len(), "{name}: pages");
        let first = |doc: &pdfium_render::prelude::PdfDocument| {
            let page = doc.pages().get(0).ok()?;
            let text = page.text().ok()?.all();
            Some(text)
        };
        // Hidden text is a part of what PDFium reads.
        if found.count(Item::HiddenLayers) + found.count(Item::HiddenText) == 0 {
            assert_eq!(first(&before), first(&after), "{name}: the text of page 1");
        }
        let again = survey(&cleaned, None).unwrap();
        for item in Item::ALL {
            assert_eq!(again.count(item), 0, "{name}: {item:?} is still there");
        }
        println!(
            "{name}: ok, {} pages, found {:?}",
            after.pages().len(),
            Item::ALL.map(|i| found.count(i))
        );
        checked += 1;
    }
    println!("{checked} files");
}
