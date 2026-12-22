//! Tests of the flattened form (#123) and of `--convert formdata`: the widgets are drawn into the
//! pages and gone as fields, the comments stay, the signature is counted. The tests that render are
//! skipped without `pdfium.dll`.

use lopdf::{Document, Object, StringFormat, dictionary};

use super::formdata_tests::{boxed, data_of, form, import_into, pairs, stream};
use super::tests::{document, look, saved};
use super::*;
use crate::pdf::edit::clean::Cleaned;
use crate::pdf::formdata::{self, Format};

fn kinds(bytes: &[u8]) -> (usize, usize, bool) {
    let doc = Document::load_mem(bytes).unwrap();
    let page = doc.get_pages()[&1];
    let annots = doc
        .get_dictionary(page)
        .unwrap()
        .get(b"Annots")
        .ok()
        .and_then(|o| doc.dereference(o).ok())
        .and_then(|(_, o)| o.as_array().ok().cloned())
        .unwrap_or_default();
    let widgets = annots
        .iter()
        .filter(|a| {
            doc.dereference(a)
                .ok()
                .and_then(|(_, o)| o.as_dict().ok())
                .is_some_and(|d| {
                    d.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Widget")
                })
        })
        .count();
    let has_form = doc.catalog().unwrap().has(b"AcroForm");
    (annots.len() - widgets, widgets, has_form)
}

/// A filled form with a sticky note.
fn filled_with_a_note() -> Vec<u8> {
    let mut doc = Document::load_mem(&form(true)).unwrap();
    // The text fields get their appearance from a fill.
    let note = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Text", "Contents" => Object::string_literal("note"),
        "Rect" => boxed(150, 5, 170, 25),
    });
    let page = doc.get_pages()[&1];
    let dict = doc.get_object_mut(page).unwrap().as_dict_mut().unwrap();
    let mut annots = dict.get(b"Annots").unwrap().as_array().unwrap().clone();
    annots.push(note.into());
    dict.set("Annots", annots);
    let bytes = saved(doc);
    // Fill every field again through the editing layer so the text fields have appearances.
    let mut blank = Document::load_mem(&bytes).unwrap();
    for object in blank.objects.values_mut() {
        if let Object::Dictionary(dict) = object
            && matches!(dict.get(b"FT").ok(), Some(Object::Name(n)) if n == b"Tx" || n == b"Ch")
        {
            dict.remove(b"V");
            dict.remove(b"I");
        }
    }
    let blank = saved(blank);
    let (filled, ..) = import_into(&blank, data_of(&form(true)));
    filled
}

fn flat(bytes: &[u8], what: Flatten) -> Result<Cleaned, EditError> {
    rewrite_flattened(bytes, None, None, &Security::Keep, &[], what)
}

#[test]
fn a_flattened_form_has_no_fields_and_the_same_look() {
    let bytes = filled_with_a_note();
    assert_eq!(kinds(&bytes), (1, 14, true));
    let cleaned = flat(&bytes, Flatten::FORM).unwrap();
    // The comment stays an annotation, the widgets and the form are gone.
    assert_eq!(kinds(&cleaned.bytes), (1, 0, false));
    assert!(data_of(&cleaned.bytes).entries.is_empty());
    let doc = Document::load_mem(&cleaned.bytes).unwrap();
    assert!(
        !doc.objects
            .values()
            .any(|o| matches!(o.as_dict(), Ok(d) if d.get(b"FT").is_ok())),
        "no field object is left"
    );
    let (Some(before), Some(after)) = (look(&bytes, None, 0), look(&cleaned.bytes, None, 0)) else {
        return;
    };
    assert!(
        super::tests::dark(&before.drawn) > super::tests::dark(&before.bare) + 100,
        "the form was drawn before"
    );
    let different = before
        .drawn
        .chunks(4)
        .zip(after.drawn.chunks(4))
        .filter(|(a, b)| a.iter().zip(b.iter()).any(|(x, y)| x.abs_diff(*y) > 48))
        .count();
    let total = before.drawn.len() / 4;
    assert!(
        different * 200 < total,
        "{different} of {total} pixels differ after flattening"
    );
}

#[test]
fn flattening_the_comments_leaves_the_form_and_flattening_the_form_leaves_the_comments() {
    let bytes = filled_with_a_note();
    let comments = flat(&bytes, Flatten::COMMENTS).unwrap();
    assert_eq!(kinds(&comments.bytes), (0, 14, true));
    let none = flat(&bytes, Flatten::NOTHING).unwrap();
    assert_eq!(kinds(&none.bytes), (1, 14, true));
    let both = flat(
        &bytes,
        Flatten {
            comments: true,
            form: true,
        },
    )
    .unwrap();
    assert_eq!(kinds(&both.bytes), (0, 0, false));
}

#[test]
fn a_value_without_an_appearance_stops_the_flattening() {
    // The blank form has no appearance for the text; a value written by hand has none either.
    let mut doc = Document::load_mem(&form(true)).unwrap();
    for object in doc.objects.values_mut() {
        if let Object::Dictionary(dict) = object
            && dict.get(b"T").ok() == Some(&Object::string_literal("name"))
        {
            dict.remove(b"AP");
        }
    }
    let bytes = saved(doc);
    assert!(matches!(
        flat(&bytes, Flatten::FORM).unwrap_err(),
        EditError::NoLook(n) if n >= 1
    ));
    // Nothing is lost when only the comments are flattened.
    assert!(flat(&bytes, Flatten::COMMENTS).is_ok());
}

#[test]
fn a_signature_field_is_drawn_and_counted() {
    let mut doc = Document::load_mem(&form(false)).unwrap();
    let look_form = stream(&mut doc, "0 0 20 20 re S");
    let sig = doc.add_object(dictionary! {
        "Type" => "Sig", "Filter" => "Adobe.PPKLite",
        "ByteRange" => vec![0.into(), 1.into(), 2.into(), 3.into()],
        "Contents" => Object::String(vec![0; 8], StringFormat::Hexadecimal),
    });
    let widget = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Sig",
        "T" => Object::string_literal("signature"), "V" => sig,
        "AP" => dictionary! { "N" => look_form },
        "Rect" => boxed(100, 5, 140, 30),
    });
    let page = doc.get_pages()[&1];
    let dict = doc.get_object_mut(page).unwrap().as_dict_mut().unwrap();
    let mut annots = dict.get(b"Annots").unwrap().as_array().unwrap().clone();
    annots.push(widget.into());
    dict.set("Annots", annots);
    let acro = doc
        .catalog()
        .unwrap()
        .get(b"AcroForm")
        .unwrap()
        .as_reference()
        .unwrap();
    let fields = doc
        .get_dictionary(acro)
        .unwrap()
        .get(b"Fields")
        .unwrap()
        .as_array()
        .unwrap()
        .clone();
    let mut fields = fields;
    fields.push(widget.into());
    doc.get_object_mut(acro)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("Fields", fields);
    let bytes = saved(doc);
    let cleaned = flat(&bytes, Flatten::FORM).unwrap();
    assert_eq!(
        cleaned.signatures, 1,
        "the question about signatures still comes up"
    );
    assert_eq!(kinds(&cleaned.bytes), (0, 0, false));
    assert!(
        !Document::load_mem(&cleaned.bytes)
            .unwrap()
            .objects
            .values()
            .any(|o| matches!(o.as_dict(), Ok(d) if d.has(b"ByteRange"))),
        "the signature dictionary is gone with its field"
    );
}

fn job(
    files: Vec<std::path::PathBuf>,
    output: Option<std::path::PathBuf>,
) -> crate::cliconvert::Job {
    crate::cliconvert::Job {
        files,
        target: crate::export::Target::FormData,
        page: None,
        dpi: 150,
        output,
        ocr_language: None,
        split: None,
        split_name: None,
        merge: crate::splitmerge::MergeOptions::default(),
        page_size: None,
        keep_headers: false,
        no_pictures: false,
        fill: crate::fillform::FillOptions::default(),
    }
}

/// `--convert formdata` writes `name.xfdf` next to the file, or the format the `--output` says,
/// and a document without fields is an error.
#[test]
fn the_command_line_writes_the_form_data() {
    let dir = std::env::temp_dir().join(format!("mmpdfedit-formdata-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let pdf = dir.join("form.pdf");
    std::fs::write(&pdf, form(true)).unwrap();
    let report = crate::cliconvert::run(&job(vec![pdf.clone()], None)).unwrap();
    assert!(report.contains("form.pdf"), "{report}");
    let next_to = std::fs::read(dir.join("form.xfdf")).unwrap();
    let read = formdata::read(Format::Xfdf, &next_to).unwrap();
    assert_eq!(pairs(&read.data), pairs(&data_of(&form(true))));
    for name in ["out.csv", "out.fdf"] {
        let out = dir.join(name);
        crate::cliconvert::run(&job(vec![pdf.clone()], Some(out.clone()))).unwrap();
        let bytes = std::fs::read(&out).unwrap();
        assert!(formdata::read_file(&out, &bytes).is_ok(), "{name}");
    }
    // An output that names no format, a file without fields, a file that is no PDF.
    assert!(crate::cliconvert::run(&job(vec![pdf.clone()], Some(dir.join("out.txt")))).is_err());
    assert!(!dir.join("out.txt").exists());
    let plain = dir.join("plain.pdf");
    std::fs::write(&plain, saved(document(1, 0))).unwrap();
    assert!(crate::cliconvert::run(&job(vec![plain.clone()], None)).is_err());
    assert!(!dir.join("plain.xfdf").exists());
    std::fs::write(dir.join("junk.pdf"), b"not a pdf").unwrap();
    assert!(crate::cliconvert::run(&job(vec![dir.join("junk.pdf")], None)).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}
