//! Tests of the signing core (#110): the update, the placeholders, the sealing. The signer is a
//! fake: it returns a DER sequence holding the SHA-256 of the two ranges, so a test can check what
//! was hashed. Every result is read back with the parser of #109 (`signature::scan`).

use lopdf::{Object, Stream, dictionary};
use sha2::{Digest, Sha256};

use std::sync::Arc;

use super::sign::*;
use super::sign_look::Look;
use super::tests::{document, modern, saved, xref_stream};
use super::*;
use crate::pdf::field_lock::Blocked;
use crate::pdf::picture::EncodedImage;
use crate::pdf::signature::{self, Content, SigEntry};
use crate::pdf::text::TextRect;

pub(super) struct Fake {
    reserve: usize,
    /// How many bytes it returns; 34 (a digest in a sequence) when `None`.
    size: Option<usize>,
}

impl Fake {
    pub(super) fn new() -> Self {
        Self {
            reserve: 512,
            size: None,
        }
    }
}

/// The DER sequence the fake signer returns for these two ranges.
pub(super) fn blob(ranges: [&[u8]; 2]) -> Vec<u8> {
    let mut hash = Sha256::new();
    hash.update(ranges[0]);
    hash.update(ranges[1]);
    let mut out = vec![0x30, 0x20];
    out.extend_from_slice(&hash.finalize());
    out
}

impl Signer for Fake {
    fn reserve(&self) -> usize {
        self.reserve
    }

    fn sign(&self, ranges: [&[u8]; 2]) -> Result<Vec<u8>, SignError> {
        let mut out = blob(ranges);
        if let Some(size) = self.size {
            // A longer sequence: header, then filler.
            out = vec![0x04; size];
            out[0] = 0x30;
            out[1] = (size - 2) as u8;
        }
        Ok(out)
    }
}

pub(super) fn spec(target: Target) -> SignSpec {
    SignSpec {
        target,
        name: "Ing. Ján Čťľňôžšď".into(),
        reason: "I agree".into(),
        location: "Bratislava".into(),
        contact: String::new(),
        time: SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_000),
        certify: None,
        look: None,
    }
}

pub(super) fn visible() -> Target {
    Target::New {
        page: 0,
        rect: Some(TextRect {
            x0: 20.0,
            y0: 20.0,
            x1: 120.0,
            y1: 60.0,
        }),
    }
}

pub(super) fn sign(bytes: &[u8], spec: &SignSpec) -> Result<Vec<u8>, SignError> {
    let signer = Fake::new();
    seal(prepare(bytes, None, spec, signer.reserve())?, &signer)
}

pub(super) fn entries(bytes: &[u8]) -> Vec<SigEntry> {
    signature::scan(bytes, None).unwrap().entries
}

/// What the file says and what was hashed agree: the blob of the entry is the digest of the two
/// ranges of its byte range.
pub(super) fn assert_signed_over(bytes: &[u8], entry: &SigEntry) {
    let Content::Cms(found) = &entry.content else {
        panic!("not a signature: {:?}", entry.content);
    };
    let c = found.covered;
    assert_eq!(
        found.der,
        blob([&bytes[..c.gap_start], &bytes[c.gap_end..c.end]])
    );
}

fn catalog_of(doc: &Document) -> Dictionary {
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    doc.get_dictionary(root).unwrap().clone()
}

pub(super) fn first_page(doc: &Document) -> ObjectId {
    *doc.get_pages().get(&1).unwrap()
}

/// A one page file with the form entries built by `build` before it is written.
pub(super) fn with(build: impl FnOnce(&mut Document, ObjectId, ObjectId)) -> Vec<u8> {
    let mut doc = document(1, 0);
    let page = first_page(&doc);
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    build(&mut doc, root, page);
    saved(doc)
}

pub(super) fn field(doc: &mut Document, name: &str, kind: &str) -> ObjectId {
    doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => kind,
        "T" => Object::string_literal(name),
        "Rect" => vec![10.into(), 10.into(), 110.into(), 50.into()], "F" => 4,
    })
}

#[test]
fn a_plain_file_is_signed_and_read_back() {
    // With a plain table and with a cross-reference stream.
    for base in [saved(document(2, 0)), xref_stream(document(2, 0))] {
        let out = sign(&base, &spec(visible())).unwrap();
        assert!(out.starts_with(&base), "the file is only extended");
        let found = entries(&out);
        assert_eq!(found.len(), 1);
        let e = &found[0];
        assert_eq!((e.field.as_str(), e.page), ("Signature1", Some(0)));
        assert_eq!(e.sub_filter, SUB_FILTER);
        assert_eq!(e.name.as_deref(), Some("Ing. Ján Čťľňôžšď"));
        assert_eq!(e.reason.as_deref(), Some("I agree"));
        let Content::Cms(found) = &e.content else {
            panic!("{:?}", e.content)
        };
        assert!(found.covers_whole_file, "the update ends the file");
        assert_signed_over(&out, e);
        // The page lists the widget and the form lists the field.
        let doc = Document::load_mem(&out).unwrap();
        let annots = doc
            .get_dictionary(first_page(&doc))
            .unwrap()
            .get(b"Annots")
            .unwrap();
        assert_eq!(annots.as_array().unwrap().len(), 1);
        let form = catalog_of(&doc)
            .get(b"AcroForm")
            .unwrap()
            .as_dict()
            .unwrap()
            .clone();
        assert_eq!(form.get(b"SigFlags").unwrap().as_i64().unwrap(), 3);
        assert_eq!(form.get(b"Fields").unwrap().as_array().unwrap().len(), 1);
    }
}

#[test]
fn a_file_with_object_streams_and_xref_streams_is_signed() {
    let base = modern(document(1, 0));
    let out = sign(&base, &spec(visible())).unwrap();
    assert!(out.starts_with(&base));
    let found = entries(&out);
    assert_eq!(found.len(), 1);
    assert_signed_over(&out, &found[0]);
}

#[test]
fn an_invisible_signature_has_an_empty_rectangle() {
    let base = saved(document(1, 0));
    let out = sign(
        &base,
        &spec(Target::New {
            page: 0,
            rect: None,
        }),
    )
    .unwrap();
    let doc = Document::load_mem(&out).unwrap();
    let annots = doc
        .get_dictionary(first_page(&doc))
        .unwrap()
        .get(b"Annots")
        .unwrap();
    let id = annots.as_array().unwrap()[0].as_reference().unwrap();
    let rect = doc
        .get_dictionary(id)
        .unwrap()
        .get(b"Rect")
        .unwrap()
        .as_array()
        .unwrap();
    assert!(rect.iter().all(|v| v.as_float().unwrap() == 0.0));
    assert_signed_over(&out, &entries(&out)[0]);
}

#[test]
fn the_range_covers_everything_but_the_gap() {
    let base = saved(document(1, 0));
    let signer = Fake::new();
    let prepared = prepare(&base, None, &spec(visible()), signer.reserve()).unwrap();
    let gap = prepared.gap.clone();
    assert_eq!(gap.len(), 512 * 2 + 2);
    let out = seal(prepared, &signer).unwrap();
    assert_eq!(out[gap.start], b'<');
    assert_eq!(out[gap.end - 1], b'>');
    let Content::Cms(found) = &entries(&out)[0].content else {
        panic!()
    };
    assert_eq!(found.covered.gap_start, gap.start);
    assert_eq!(found.covered.gap_end, gap.end);
    assert_eq!(found.covered.end, out.len());
    // The hex after the CMS is zeros.
    assert!(
        out[gap.start + 1 + 68..gap.end - 1]
            .iter()
            .all(|&b| b == b'0')
    );
}

#[test]
fn numbers_like_the_sentinels_in_the_old_file_do_not_matter() {
    let base = with(|doc, _, page| {
        let content = doc.add_object(Stream::new(
            Dictionary::new(),
            b"% 1000000001 1000000002 1000000003".to_vec(),
        ));
        doc.get_object_mut(page)
            .unwrap()
            .as_dict_mut()
            .unwrap()
            .set("Contents", content);
    });
    let out = sign(&base, &spec(visible())).unwrap();
    assert_signed_over(&out, &entries(&out)[0]);
}

#[test]
fn every_shape_of_annots_and_form_is_extended() {
    let shapes: Vec<(&str, Vec<u8>)> = vec![
        (
            "direct annots",
            with(|doc, _, page| {
                let other = field(doc, "other", "Tx");
                let d = doc.get_object_mut(page).unwrap().as_dict_mut().unwrap();
                d.set("Annots", vec![Object::Reference(other)]);
            }),
        ),
        (
            "indirect annots",
            with(|doc, _, page| {
                let other = field(doc, "other", "Tx");
                let list = doc.add_object(vec![Object::Reference(other)]);
                let d = doc.get_object_mut(page).unwrap().as_dict_mut().unwrap();
                d.set("Annots", list);
            }),
        ),
        (
            "direct form",
            with(|doc, root, _| {
                let other = field(doc, "other", "Tx");
                let d = doc.get_object_mut(root).unwrap().as_dict_mut().unwrap();
                d.set(
                    "AcroForm",
                    dictionary! { "Fields" => vec![Object::Reference(other)], "SigFlags" => 1 },
                );
            }),
        ),
        (
            "indirect form and fields",
            with(|doc, root, _| {
                let other = field(doc, "other", "Tx");
                let fields = doc.add_object(vec![Object::Reference(other)]);
                let form =
                    doc.add_object(dictionary! { "Fields" => fields, "NeedAppearances" => true });
                let d = doc.get_object_mut(root).unwrap().as_dict_mut().unwrap();
                d.set("AcroForm", form);
            }),
        ),
    ];
    for (name, base) in shapes {
        let out = sign(&base, &spec(visible())).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        assert!(out.starts_with(&base), "{name}");
        let found = entries(&out);
        assert_eq!(found.len(), 1, "{name}");
        assert_signed_over(&out, &found[0]);
        let doc = Document::load_mem(&out).unwrap();
        let form = doc
            .dereference(catalog_of(&doc).get(b"AcroForm").unwrap())
            .unwrap()
            .1
            .as_dict()
            .unwrap()
            .clone();
        assert_eq!(
            form.get(b"SigFlags").unwrap().as_i64().unwrap() & 3,
            3,
            "{name}"
        );
        // `/NeedAppearances` stays as the file has it.
        assert_eq!(
            form.has(b"NeedAppearances"),
            name.starts_with("indirect form"),
            "{name}"
        );
        let fields = doc
            .dereference(form.get(b"Fields").unwrap())
            .unwrap()
            .1
            .as_array()
            .unwrap();
        assert!(
            fields.len() >= 2
                || name.starts_with("direct annots")
                || name.starts_with("indirect annots"),
            "{name}"
        );
        let page = doc.get_dictionary(first_page(&doc)).unwrap();
        let annots = doc
            .dereference(page.get(b"Annots").unwrap())
            .unwrap()
            .1
            .as_array()
            .unwrap();
        assert_eq!(
            annots.len(),
            if name.contains("annots") { 2 } else { 1 },
            "{name}"
        );
    }
}

#[test]
fn a_second_signature_extends_the_first_and_is_named_after_it() {
    for write in [saved, xref_stream, modern] {
        let base = write(document(1, 0));
        let once = sign(&base, &spec(visible())).unwrap();
        let twice = sign(&once, &spec(visible())).unwrap();
        assert!(twice.starts_with(&once));
        let found = entries(&twice);
        let names: Vec<_> = found.iter().map(|e| e.field.as_str()).collect();
        assert_eq!(names, ["Signature1", "Signature2"]);
        let (Content::Cms(a), Content::Cms(b)) = (&found[0].content, &found[1].content) else {
            panic!()
        };
        assert!(
            !a.covers_whole_file,
            "the first one does not cover the second"
        );
        assert!(b.covers_whole_file);
        assert_signed_over(&twice, &found[0]);
        assert_signed_over(&twice, &found[1]);
    }
}

#[test]
fn the_name_does_not_collide_with_a_field_of_the_form() {
    let base = with(|doc, root, _| {
        let kid = field(doc, "inner", "Tx");
        let parent = doc.add_object(dictionary! {
            "T" => Object::string_literal("Signature1"), "Kids" => vec![Object::Reference(kid)],
        });
        let d = doc.get_object_mut(root).unwrap().as_dict_mut().unwrap();
        d.set(
            "AcroForm",
            dictionary! { "Fields" => vec![Object::Reference(parent)] },
        );
    });
    let out = sign(&base, &spec(visible())).unwrap();
    assert_eq!(entries(&out)[0].field, "Signature2");
}

#[test]
fn an_empty_field_is_signed_in_place() {
    let mut id = None;
    let base = with(|doc, root, page| {
        let f = field(doc, "Approval", "Sig");
        doc.get_object_mut(f)
            .unwrap()
            .as_dict_mut()
            .unwrap()
            .set("P", page);
        doc.get_object_mut(page)
            .unwrap()
            .as_dict_mut()
            .unwrap()
            .set("Annots", vec![Object::Reference(f)]);
        let d = doc.get_object_mut(root).unwrap().as_dict_mut().unwrap();
        d.set(
            "AcroForm",
            dictionary! { "Fields" => vec![Object::Reference(f)] },
        );
        id = Some(f);
    });
    let found = entries(&base);
    assert!(matches!(found[0].content, Content::Unsigned));
    let out = sign(&base, &spec(Target::Field(id.unwrap()))).unwrap();
    let found = entries(&out);
    assert_eq!(found.len(), 1, "the field is not duplicated");
    assert_eq!(found[0].field, "Approval");
    assert_signed_over(&out, &found[0]);
}

#[test]
fn a_field_that_cannot_be_signed_is_refused() {
    let make = |tweak: &dyn Fn(&mut Document, ObjectId)| {
        let mut id = None;
        let base = with(|doc, root, _| {
            let f = field(doc, "F", "Sig");
            tweak(doc, f);
            let d = doc.get_object_mut(root).unwrap().as_dict_mut().unwrap();
            d.set(
                "AcroForm",
                dictionary! { "Fields" => vec![Object::Reference(f)] },
            );
            id = Some(f);
        });
        sign(&base, &spec(Target::Field(id.unwrap())))
    };
    let set = |doc: &mut Document, f: ObjectId, key: &str, value: Object| {
        doc.get_object_mut(f)
            .unwrap()
            .as_dict_mut()
            .unwrap()
            .set(key, value);
    };
    assert_eq!(
        make(&|d, f| set(d, f, "SV", Object::Dictionary(Dictionary::new()))),
        Err(SignError::FieldConstraints)
    );
    assert_eq!(
        make(&|d, f| set(d, f, "Lock", Object::Dictionary(Dictionary::new()))),
        Err(SignError::FieldConstraints)
    );
    assert_eq!(
        make(&|d, f| set(d, f, "V", Object::string_literal("x"))),
        Err(SignError::FieldSigned)
    );
    let mut text = None;
    let base = with(|doc, _, _| text = Some(field(doc, "T", "Tx")));
    assert_eq!(
        sign(&base, &spec(Target::Field(text.unwrap()))),
        Err(SignError::NoSuchField)
    );
    assert_eq!(
        sign(&base, &spec(Target::Field((999, 0)))),
        Err(SignError::NoSuchField)
    );
}

#[test]
fn a_page_that_is_not_there_is_refused() {
    let base = saved(document(1, 0));
    let target = Target::New {
        page: 5,
        rect: None,
    };
    assert_eq!(sign(&base, &spec(target)), Err(SignError::NoSuchPage));
}

#[test]
fn a_cms_that_does_not_fit_is_an_error_never_cut() {
    let base = saved(document(1, 0));
    let signer = Fake {
        reserve: 100,
        size: Some(101),
    };
    let prepared = prepare(&base, None, &spec(visible()), signer.reserve()).unwrap();
    assert_eq!(
        seal(prepared, &signer).unwrap_err(),
        SignError::TooSmall {
            needed: 101,
            reserved: 100
        }
    );
    // Exactly the reserved size fits.
    let signer = Fake {
        reserve: 100,
        size: Some(100),
    };
    let prepared = prepare(&base, None, &spec(visible()), signer.reserve()).unwrap();
    assert!(seal(prepared, &signer).is_ok());
}

#[test]
fn a_damaged_file_is_refused() {
    let mut bytes = saved(document(1, 0));
    let at = bytes.windows(9).rposition(|w| w == b"startxref").unwrap();
    bytes.truncate(at);
    bytes.extend_from_slice(b"startxref\n99999\n%%EOF\n");
    assert!(prepare(&bytes, None, &spec(visible()), 512).is_err());
}

#[test]
fn certification_only_as_the_first_signature_and_it_is_kept() {
    let base = saved(document(1, 0));
    let mut certify = spec(visible());
    certify.certify = Some(2);
    let certified = sign(&base, &certify).unwrap();
    let found = entries(&certified);
    assert_eq!(found[0].docmdp, Some(2));
    assert!(found[0].certifying);
    // A signature is still allowed with P = 2, a second certification is not.
    assert!(sign(&certified, &spec(visible())).is_ok());
    assert_eq!(sign(&certified, &certify), Err(SignError::CertifyNotFirst));
    // Not after an ordinary signature either.
    let plain = sign(&base, &spec(visible())).unwrap();
    assert_eq!(sign(&plain, &certify), Err(SignError::CertifyNotFirst));
}

#[test]
fn a_document_certified_without_changes_is_refused() {
    let base = saved(document(1, 0));
    let mut certify = spec(visible());
    certify.certify = Some(1);
    let certified = sign(&base, &certify).unwrap();
    assert_eq!(
        sign(&certified, &spec(visible())),
        Err(SignError::Certified)
    );
}

/// The form of the appearance of the only widget of page 1.
fn appearance_of(out: &[u8]) -> (Document, Stream) {
    let doc = Document::load_mem(out).unwrap();
    let page = doc.get_dictionary(first_page(&doc)).unwrap();
    let id = page.get(b"Annots").unwrap().as_array().unwrap()[0]
        .as_reference()
        .unwrap();
    let ap = doc.get_dictionary(id).unwrap().get(b"AP").unwrap();
    let normal = ap.as_dict().unwrap().get(b"N").unwrap();
    let Object::Stream(form) = doc.get_object(normal.as_reference().unwrap()).unwrap() else {
        panic!("no form")
    };
    let form = form.clone();
    (doc, form)
}

fn numbers_of(object: &Object) -> Vec<f32> {
    let list = object.as_array().unwrap();
    list.iter().map(|v| v.as_float().unwrap()).collect()
}

pub(super) fn look(picture: bool) -> Look {
    let picture =
        picture.then(|| Arc::new(EncodedImage::from_pixels(2, 2, 3, vec![128; 12], 0).unwrap()));
    Look {
        font: super::tests::font(),
        lines: vec!["Ján Čťľňôžšď".into(), "Dôvod: súhlas".into()],
        picture,
    }
}

#[test]
fn a_visible_signature_gets_its_appearance() {
    let base = saved(document(1, 0));
    let mut request = spec(visible());
    request.look = Some(look(true));
    let out = sign(&base, &request).unwrap();
    let (_, form) = appearance_of(&out);
    let bbox = numbers_of(form.dict.get(b"BBox").unwrap());
    assert_eq!(bbox, [0.0, 0.0, 100.0, 40.0]);
    let resources = form.dict.get(b"Resources").unwrap().as_dict().unwrap();
    assert!(resources.has(b"Font") && resources.has(b"XObject"));
    let content = String::from_utf8(form.decompressed_content().unwrap_or(form.content)).unwrap();
    assert!(
        content.contains("/Im Do") && content.matches(" Tj").count() >= 2,
        "{content}"
    );
}

#[test]
fn a_turned_page_turns_the_appearance_and_keeps_the_shown_box() {
    let base = saved(document(1, 90));
    let mut request = spec(visible());
    request.look = Some(look(false));
    let out = sign(&base, &request).unwrap();
    let (doc, form) = appearance_of(&out);
    // Upright: the box as it is shown, turned by the matrix.
    let bbox = numbers_of(form.dict.get(b"BBox").unwrap());
    assert_eq!(bbox, [0.0, 0.0, 100.0, 40.0]);
    let matrix = numbers_of(form.dict.get(b"Matrix").unwrap());
    assert_eq!(matrix, [0.0, 1.0, -1.0, 0.0, 0.0, 0.0]);
    // The widget lies on its side in user space.
    let page = doc.get_dictionary(first_page(&doc)).unwrap();
    let id = page.get(b"Annots").unwrap().as_array().unwrap()[0]
        .as_reference()
        .unwrap();
    let rect = numbers_of(doc.get_dictionary(id).unwrap().get(b"Rect").unwrap());
    assert_eq!((rect[2] - rect[0], rect[3] - rect[1]), (40.0, 100.0));
}

#[test]
fn the_empty_fields_are_listed() {
    let base = with(|doc, root, page| {
        let empty = field(doc, "Approval", "Sig");
        let text = field(doc, "Name", "Tx");
        let annots = vec![empty.into(), text.into()];
        doc.get_dictionary_mut(page).unwrap().set("Annots", annots);
        let fields: Vec<Object> = vec![empty.into(), text.into()];
        let form = dictionary! { "Fields" => fields };
        doc.get_dictionary_mut(root).unwrap().set("AcroForm", form);
    });
    let found = empty_fields(&base).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(
        (found[0].name.as_str(), found[0].page),
        ("Approval", Some(0))
    );
    let mut request = spec(Target::Field(found[0].id));
    request.look = Some(look(false));
    let out = sign(&base, &request).unwrap();
    assert!(empty_fields(&out).unwrap().is_empty());
}

#[test]
fn the_time_is_written_as_claimed() {
    let base = saved(document(1, 0));
    let out = sign(&base, &spec(visible())).unwrap();
    // 1_800_000_000 = 2027-01-15 08:00:00 UTC
    assert_eq!(entries(&out)[0].date.as_deref(), Some("D:20270115080000Z"));
}

// The forgeries of the independent review.

#[test]
fn a_page_tree_that_programs_read_differently_is_refused() {
    let base = with(|doc, root, page| {
        let pages = doc.get_dictionary(root).unwrap().get(b"Pages").unwrap();
        let pages = pages.as_reference().unwrap();
        // A branch without /Type: lopdf counts it as a page, PDFium walks into it.
        let kids: Vec<Object> = vec![page.into()];
        let branch =
            doc.add_object(dictionary! { "Kids" => kids, "Parent" => pages, "Count" => 1 });
        let top: Vec<Object> = vec![branch.into()];
        doc.get_dictionary_mut(pages).unwrap().set("Kids", top);
    });
    assert_eq!(sign(&base, &spec(visible())), Err(SignError::PageTree));
}

#[test]
fn an_annots_array_shared_by_pages_stays_as_it_is() {
    let mut doc = document(2, 0);
    let shared = doc.add_object(Object::Array(Vec::new()));
    let pages: Vec<ObjectId> = doc.get_pages().into_values().collect();
    for page in &pages {
        doc.get_dictionary_mut(*page).unwrap().set("Annots", shared);
    }
    let out = sign(&saved(doc), &spec(visible())).unwrap();
    let doc = Document::load_mem(&out).unwrap();
    assert!(
        doc.get_object(shared)
            .unwrap()
            .as_array()
            .unwrap()
            .is_empty()
    );
    let own = doc
        .get_dictionary(pages[0])
        .unwrap()
        .get(b"Annots")
        .unwrap();
    assert_eq!(own.as_array().unwrap().len(), 1);
}

#[test]
fn a_field_that_inherits_a_value_or_is_locked_is_not_signed() {
    let mut kid = (0, 0);
    let base = with(|doc, root, page| {
        let parent = field(doc, "p", "Sig");
        let child = field(doc, "k", "Sig");
        doc.get_dictionary_mut(child).unwrap().set("Parent", parent);
        let kids: Vec<Object> = vec![child.into()];
        doc.get_dictionary_mut(parent).unwrap().set("Kids", kids);
        let annots: Vec<Object> = vec![parent.into(), child.into()];
        doc.get_dictionary_mut(page).unwrap().set("Annots", annots);
        let fields: Vec<Object> = vec![parent.into()];
        doc.get_dictionary_mut(root)
            .unwrap()
            .set("AcroForm", dictionary! { "Fields" => fields });
        kid = child;
    });
    // The parent has kids: it is not a field to sign; the child is.
    let found = empty_fields(&base).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, kid);

    let locked = with(|doc, root, page| {
        let signed = field(doc, "first", "Sig");
        let value = doc.add_object(dictionary! { "Type" => "Sig" });
        let d = doc.get_dictionary_mut(signed).unwrap();
        d.set("V", value);
        d.set("Lock", dictionary! { "Action" => "All" });
        let annots: Vec<Object> = vec![signed.into()];
        doc.get_dictionary_mut(page).unwrap().set("Annots", annots);
        let fields: Vec<Object> = vec![signed.into()];
        doc.get_dictionary_mut(root)
            .unwrap()
            .set("AcroForm", dictionary! { "Fields" => fields });
    });
    assert_eq!(
        sign(&locked, &spec(visible())),
        Err(SignError::Locked(Blocked::NewField { by: "first".into() }))
    );
}

/// A form with the field `p` and its kid widget `k`, or a signed field locking by FieldMDP.
fn signed_parent(kid: &mut ObjectId) -> Vec<u8> {
    with(|doc, root, page| {
        let parent = field(doc, "p", "Sig");
        let child = field(doc, "k", "Sig");
        let value = doc.add_object(dictionary! { "Type" => "Sig" });
        doc.get_dictionary_mut(parent).unwrap().set("V", value);
        doc.get_dictionary_mut(child).unwrap().set("Parent", parent);
        let kids: Vec<Object> = vec![child.into()];
        doc.get_dictionary_mut(parent).unwrap().set("Kids", kids);
        let annots: Vec<Object> = vec![child.into()];
        doc.get_dictionary_mut(page).unwrap().set("Annots", annots);
        let fields: Vec<Object> = vec![parent.into()];
        doc.get_dictionary_mut(root)
            .unwrap()
            .set("AcroForm", dictionary! { "Fields" => fields });
        *kid = child;
    })
}

#[test]
fn a_kid_of_a_signed_field_is_neither_listed_nor_signed() {
    let mut kid = (0, 0);
    let base = signed_parent(&mut kid);
    assert!(empty_fields(&base).unwrap().is_empty());
    let mut into_kid = spec(visible());
    into_kid.target = Target::Field(kid);
    assert_eq!(sign(&base, &into_kid), Err(SignError::FieldSigned));
}

#[test]
fn a_field_mdp_of_an_earlier_signature_is_refused() {
    let base = with(|doc, root, page| {
        let signed = field(doc, "first", "Sig");
        let reference: Vec<Object> = vec![dictionary! { "TransformMethod" => "FieldMDP" }.into()];
        let value = doc.add_object(dictionary! { "Type" => "Sig", "Reference" => reference });
        doc.get_dictionary_mut(signed).unwrap().set("V", value);
        let annots: Vec<Object> = vec![signed.into()];
        doc.get_dictionary_mut(page).unwrap().set("Annots", annots);
        let fields: Vec<Object> = vec![signed.into()];
        doc.get_dictionary_mut(root)
            .unwrap()
            .set("AcroForm", dictionary! { "Fields" => fields });
    });
    assert_eq!(
        sign(&base, &spec(visible())),
        Err(SignError::Locked(Blocked::NewField { by: "first".into() }))
    );
}

#[test]
fn what_keeps_a_field_from_being_seen() {
    let mut doc = document(1, 0);
    let widget = |f: Object, rect: Vec<Object>| dictionary! { "F" => f, "Rect" => rect };
    let rect = |x1: i64, y1: i64| vec![10.into(), 10.into(), x1.into(), y1.into()];
    let hidden = doc.add_object(Object::Integer(2));
    let plain = |f: i64| widget(f.into(), rect(110, 50));
    assert_eq!(unseen(&doc, &plain(4), Some(0)), None);
    // The Print flag alone is no reason, neither is its absence.
    assert_eq!(unseen(&doc, &plain(0), Some(0)), None);
    assert_eq!(unseen(&doc, &plain(4), None), Some(Unseen::NoPage));
    for f in [2, 32, 2 | 4] {
        assert_eq!(
            unseen(&doc, &plain(f), Some(0)),
            Some(Unseen::Hidden),
            "{f}"
        );
    }
    let indirect = widget(hidden.into(), rect(110, 50));
    assert_eq!(unseen(&doc, &indirect, Some(0)), Some(Unseen::Hidden));
    for r in [rect(10, 50), rect(110, 10), vec![0.into()]] {
        let found = unseen(&doc, &widget(4.into(), r), Some(0));
        assert_eq!(found, Some(Unseen::NoSize));
    }
    let bare = dictionary! { "F" => 4 };
    assert_eq!(unseen(&doc, &bare, Some(0)), Some(Unseen::NoSize));
    // Corners in any order have a size.
    let turned = widget(4.into(), vec![110.into(), 50.into(), 10.into(), 10.into()]);
    assert_eq!(unseen(&doc, &turned, Some(0)), None);
}

#[test]
fn an_unseen_field_is_listed_as_such_and_still_signed() {
    let base = with(|doc, root, _| {
        let lost = field(doc, "lost", "Sig");
        let fields: Vec<Object> = vec![lost.into()];
        doc.get_dictionary_mut(root)
            .unwrap()
            .set("AcroForm", dictionary! { "Fields" => fields });
    });
    let found = empty_fields(&base).unwrap();
    assert_eq!(found[0].unseen, Some(Unseen::NoPage));
    // The check of the file names the same object.
    assert_eq!(entries(&base)[0].field_id, Some(found[0].id));
    let out = sign(&base, &spec(Target::Field(found[0].id))).unwrap();
    assert_signed_over(&out, &entries(&out)[0]);
}
