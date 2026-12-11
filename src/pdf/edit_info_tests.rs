//! Tests of the document information (#91): what an update writes and what the engine and a
//! second reader make of it.

use lopdf::{Document, Object, Stream, dictionary};

use super::tests::{document, saved, session, whole};
use super::*;
use crate::pdf::pdfium::{PdfiumBackend, lock_engine};

fn fields() -> InfoFields {
    InfoFields {
        title: "Žltý kôň".into(),
        author: "Ján Mrkvička".into(),
        subject: "Príbeh".into(),
        keywords: "kôň, lúka".into(),
    }
}

/// What PDFium reads as Title / Author / Subject / Keywords, `None` without the engine.
fn engine_reads(bytes: &[u8]) -> Option<[String; 4]> {
    use pdfium_render::prelude::PdfDocumentMetadataTagType as Tag;
    let _engine = lock_engine();
    if PdfiumBackend::load().is_err() {
        return None;
    }
    let doc = crate::pdf::pdfium::shared()
        .load_pdf_from_byte_slice(bytes, None)
        .expect("PDFium opens the file");
    let meta = doc.metadata();
    let get = |tag| {
        meta.get(tag)
            .map(|t| t.value().to_owned())
            .unwrap_or_default()
    };
    Some([
        get(Tag::Title),
        get(Tag::Author),
        get(Tag::Subject),
        get(Tag::Keywords),
    ])
}

#[test]
fn a_document_without_info_gets_one_that_the_engine_reads_with_diacritics() {
    let base = saved(document(1, 0));
    let mut s = session(&base, None);
    assert!(!s.is_dirty());
    let change = s.apply_info(&fields());
    assert_eq!(change.before, InfoFields::default());
    assert!(s.is_dirty());
    let bytes = whole(&mut s);
    assert!(bytes.starts_with(&base));
    let doc = Document::load_mem(&bytes).unwrap();
    assert_eq!(info::read(&doc), fields());
    if let Some(got) = engine_reads(&bytes) {
        assert_eq!(got, ["Žltý kôň", "Ján Mrkvička", "Príbeh", "kôň, lúka"]);
    }
    // Back to what the file had: nothing is written.
    s.apply_info(&change.before);
    assert!(!s.is_dirty() && s.tail().unwrap().bytes.is_empty());
}

#[test]
fn an_indirect_info_keeps_its_other_entries_and_an_empty_field_removes_its_entry() {
    let mut doc = document(1, 0);
    let id = doc.add_object(dictionary! {
        "Title" => Object::string_literal("Old"),
        "Producer" => Object::string_literal("Maker"),
        "Author" => Object::string_literal("Someone"),
    });
    doc.trailer.set("Info", id);
    let base = saved(doc);
    let mut s = session(&base, None);
    s.apply_info(&InfoFields {
        title: "New".into(),
        ..Default::default()
    });
    let bytes = whole(&mut s);
    let doc = Document::load_mem(&bytes).unwrap();
    let dict = doc.get_dictionary(id).unwrap();
    assert_eq!(
        dict.get(b"Producer").unwrap(),
        &Object::string_literal("Maker")
    );
    assert!(!dict.has(b"Author"));
    assert!(dict.has(b"ModDate"));
    assert_eq!(info::read(&doc).title, "New");
}

#[test]
fn the_xmp_packet_follows_the_info() {
    let mut doc = document(1, 0);
    let xmp = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title><rdf:Alt><rdf:li xml:lang="x-default">Old</rdf:li></rdf:Alt></dc:title></rdf:Description></rdf:RDF></x:xmpmeta>"#;
    let meta = doc.add_object(Stream::new(
        dictionary! { "Type" => "Metadata", "Subtype" => "XML" },
        xmp.as_bytes().to_vec(),
    ));
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    doc.get_object_mut(root)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("Metadata", meta);
    let base = saved(doc);
    let mut s = session(&base, None);
    s.apply_info(&fields());
    let bytes = whole(&mut s);
    let doc = Document::load_mem(&bytes).unwrap();
    let Ok(Object::Stream(stream)) = doc.get_object(meta) else {
        panic!("the packet is gone")
    };
    let text = String::from_utf8(stream.content.clone()).unwrap();
    assert!(text.contains("Žltý kôň</rdf:li>"));
    assert!(!text.contains(">Old<"));
}
