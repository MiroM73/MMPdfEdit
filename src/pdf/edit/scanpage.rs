//! Pages made of scanned pictures (#17): one page per picture, as large on paper as the picture
//! is at its resolution, showing the encoded picture (`crate::scan::encode_page`) as an image
//! object. The same pages go into an open document (the insert path) or, made a file of their own
//! by [`ImportSet::into_pdf`], become a new document.

use std::collections::BTreeMap;

use lopdf::{Dictionary, Document, Object, ObjectId, Stream};

use super::EditError;
use super::import::{ImportSet, ImportedPage};
use crate::pdf::annot::{PageGeometry, Rotation, UserRect};
use crate::scan::{PageData, ScannedPage, page_points};

impl ImportSet {
    /// The scanned pages, in order. Page `i` is object `3i+1`, its content `3i+2`, its picture `3i+3`.
    pub fn from_scans(scans: Vec<ScannedPage>) -> Self {
        let count = scans.len() as u32;
        let mut objects = BTreeMap::new();
        let mut pages = Vec::new();
        for (i, scan) in scans.into_iter().enumerate() {
            let base = 3 * i as u32;
            let (page_id, content_id, image_id) = ((base + 1, 0), (base + 2, 0), (base + 3, 0));
            let (w, h) = page_points(scan.width, scan.height, scan.dpi);
            let mut image = Dictionary::new();
            image.set("Type", Object::Name(b"XObject".to_vec()));
            image.set("Subtype", Object::Name(b"Image".to_vec()));
            image.set("Width", i64::from(scan.width));
            image.set("Height", i64::from(scan.height));
            let (space, bits, filter): (&[u8], i64, &[u8]) = match scan.data {
                PageData::Jpeg { components: 3 } => (b"DeviceRGB", 8, b"DCTDecode"),
                PageData::Jpeg { .. } => (b"DeviceGray", 8, b"DCTDecode"),
                PageData::Bilevel => (b"DeviceGray", 1, b"FlateDecode"),
            };
            image.set("ColorSpace", Object::Name(space.to_vec()));
            image.set("BitsPerComponent", bits);
            image.set("Filter", Object::Name(filter.to_vec()));
            let mut image = Stream::new(image, scan.bytes);
            image.allows_compression = false;
            objects.insert(image_id, Object::Stream(image));
            let draw = format!("q {w} 0 0 {h} 0 0 cm /Scan Do Q");
            let mut content = Stream::new(Dictionary::new(), draw.into_bytes());
            content.allows_compression = false;
            objects.insert(content_id, Object::Stream(content));

            let mut xobjects = Dictionary::new();
            xobjects.set("Scan", Object::Reference(image_id));
            let mut resources = Dictionary::new();
            resources.set("XObject", xobjects);
            let mut dict = Dictionary::new();
            dict.set("Type", Object::Name(b"Page".to_vec()));
            let rect = vec![0.into(), 0.into(), w.into(), h.into()];
            dict.set("MediaBox", rect.clone());
            dict.set("CropBox", rect);
            dict.set("Rotate", i64::from(scan.turn));
            dict.set("Resources", resources);
            dict.set("Contents", Object::Reference(content_id));
            pages.push(ImportedPage {
                id: page_id,
                dict,
                geometry: PageGeometry::new(
                    UserRect {
                        x0: 0.0,
                        y0: 0.0,
                        x1: w,
                        y1: h,
                    },
                    None,
                    Rotation::from_degrees(i64::from(scan.turn)),
                ),
            });
        }
        Self {
            objects,
            size: 3 * count,
            pages,
            layers: Default::default(),
            protected: false,
        }
    }

    /// The pages as a file of their own.
    pub fn into_pdf(self) -> Result<Vec<u8>, EditError> {
        let mut doc = Document::with_version("1.5");
        doc.max_id = self.size;
        for (id, object) in self.objects {
            doc.objects.insert(id, object);
        }
        let tree: ObjectId = doc.new_object_id();
        let mut kids = Vec::new();
        for page in self.pages {
            let mut dict = page.dict;
            dict.set("Parent", Object::Reference(tree));
            doc.objects.insert(page.id, Object::Dictionary(dict));
            kids.push(Object::Reference(page.id));
        }
        let mut node = Dictionary::new();
        node.set("Type", Object::Name(b"Pages".to_vec()));
        node.set("Count", kids.len() as i64);
        node.set("Kids", kids);
        doc.objects.insert(tree, Object::Dictionary(node));
        let mut catalog = Dictionary::new();
        catalog.set("Type", Object::Name(b"Catalog".to_vec()));
        catalog.set("Pages", Object::Reference(tree));
        let root = doc.add_object(catalog);
        doc.trailer.set("Root", Object::Reference(root));
        let mut out = Vec::new();
        doc.save_to(&mut out)
            .map_err(|e| EditError::Unreadable(e.to_string()))?;
        Ok(out)
    }
}
