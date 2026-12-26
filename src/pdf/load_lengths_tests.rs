//! Streams whose `/Length` is in another object, in plain and in encrypted files (our copy of lopdf reads those
//! lengths, `vendor/lopdf/PATCHES.md`).

use lopdf::encryption::encrypt_object;
use lopdf::{
    Dictionary, EncryptionState, EncryptionVersion, Object, Permissions, Stream, dictionary,
};

use super::*;

/// The number of the cross-reference stream.
const XREF: u32 = 999_999;

/// A file of one page with a cross-reference stream. An encrypted one is a file that lopdf encrypted, with an
/// update to which the further objects belong.
pub(super) struct Pdf {
    pub(super) data: Vec<u8>,
    rows: Vec<(u32, [u8; 6])>,
    trailer: String,
    key: Option<EncryptionState>,
}

impl Pdf {
    /// `password`: the user password of an encrypted file, `None` for a plain one.
    pub(super) fn new(password: Option<&str>) -> Self {
        let mut pdf = Self {
            data: b"%PDF-1.7\n".to_vec(),
            rows: Vec::new(),
            trailer: String::new(),
            key: None,
        };
        pdf.object(1, "<</Type/Catalog/Pages 2 0 R>>");
        pdf.object(2, "<</Type/Pages/Count 1/Kids[3 0 R]>>");
        pdf.object(3, "<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]>>");
        match password {
            None => pdf,
            Some(password) => pdf.encrypted(password),
        }
    }

    fn encrypted(self, password: &str) -> Self {
        let mut doc = Document::load_mem(&self.end()).unwrap();
        doc.objects.remove(&(XREF, 0));
        doc.reference_table.cross_reference_type = lopdf::xref::XrefType::CrossReferenceTable;
        let id = Object::string_literal("0123456789abcdef");
        doc.trailer = dictionary! { "Root" => (1, 0), "ID" => vec![id.clone(), id] };
        let version = EncryptionVersion::V2 {
            document: &doc,
            owner_password: "owner",
            user_password: password,
            key_length: 128,
            permissions: Permissions::all(),
        };
        let state = EncryptionState::try_from(version).unwrap();
        doc.encrypt(&state).unwrap();
        let mut data = Vec::new();
        doc.save_to(&mut data).unwrap();
        let start = data.windows(9).rposition(|w| w == b"startxref").unwrap();
        let prev = String::from_utf8_lossy(&data[start + 9..]).into_owned();
        let prev = prev.split_whitespace().next().unwrap();
        let trailer = data[..start].windows(7).rposition(|w| w == b"trailer");
        let trailer = String::from_utf8_lossy(&data[trailer.unwrap() + 7..start]).into_owned();
        let trailer = trailer
            .trim()
            .trim_start_matches("<<")
            .trim_end_matches(">>");
        let trailer = trailer.replace("/Size", "/Old").replace("/Root", "/Old2");
        let trailer = format!("/Prev {prev}{trailer}");
        Self {
            data,
            rows: Vec::new(),
            trailer,
            key: Some(state),
        }
    }

    /// The table says that object `number` starts here.
    pub(super) fn here(&mut self, number: u32) {
        let [a, b, c, d] = (self.data.len() as u32).to_be_bytes();
        self.rows.push((number, [1, a, b, c, d, 0]));
    }

    /// An object without strings and streams.
    pub(super) fn object(&mut self, number: u32, body: &str) {
        self.here(number);
        self.data
            .extend(format!("{number} 0 obj\n{body}\nendobj\n").bytes());
    }

    /// The table says that object `number` is in the object stream `container`.
    pub(super) fn packed(&mut self, number: u32, container: u32) {
        let [a, b, c, d] = container.to_be_bytes();
        self.rows.push((number, [2, a, b, c, d, 0]));
    }

    /// A stream with these entries, its `/Length` among them.
    pub(super) fn stream(&mut self, number: u32, entries: &str, content: &[u8]) {
        let mut content = content.to_vec();
        if let Some(key) = &self.key {
            let mut object = Object::Stream(Stream::new(Dictionary::new(), content));
            encrypt_object(key, (number, 0), &mut object).unwrap();
            content = object.as_stream().unwrap().content.clone();
        }
        self.here(number);
        self.data
            .extend(format!("{number} 0 obj\n<<{entries}>>stream\n").bytes());
        self.data.extend(content);
        self.data.extend(b"\nendstream\nendobj\n");
    }

    /// An object stream with these numbers, its `/Length` as written here (`None`: the number itself).
    pub(super) fn object_stream(
        &mut self,
        number: u32,
        members: &[(u32, usize)],
        length: Option<u32>,
    ) {
        let (entries, content) = object_stream(members);
        let length = match length {
            Some(id) => format!("{id} 0 R"),
            None => content.len().to_string(),
        };
        self.stream(
            number,
            &format!("{entries}/Length {length}"),
            content.as_bytes(),
        );
        for &(member, _) in members {
            self.packed(member, number);
        }
    }

    pub(super) fn end(&self) -> Vec<u8> {
        let mut rows = self.rows.clone();
        rows.sort_unstable();
        let mut data = self.data.clone();
        let at = data.len();
        let index: String = rows.iter().map(|r| format!("{} 1 ", r.0)).collect();
        let (trailer, length) = (&self.trailer, rows.len() * 6);
        data.extend(
            format!(
                "{XREF} 0 obj\n<</Type/XRef/W[1 4 1]/Index[{index}]/Size 1000000/Root 1 0 R{trailer}/Length {length}>>stream\n"
            )
            .bytes(),
        );
        data.extend(rows.iter().flat_map(|r| r.1));
        data.extend(format!("\nendstream\nendobj\nstartxref\n{at}\n%%EOF\n").bytes());
        data
    }
}

/// The entries without `/Length`, and the content, of an object stream in which each number has this value.
pub(super) fn object_stream(members: &[(u32, usize)]) -> (String, String) {
    let (mut list, mut values) = (String::new(), String::new());
    for &(number, value) in members {
        list += &format!("{number} {} ", values.len());
        values += &format!("{value} ");
    }
    let entries = format!("/Type/ObjStm/N {}/First {}", members.len(), list.len());
    (entries, list + &values)
}

pub(super) fn content(doc: &Document, number: u32) -> &[u8] {
    &doc.get_object((number, 0))
        .unwrap()
        .as_stream()
        .unwrap()
        .content
}

#[test]
fn lengths_in_objects_of_their_own_and_in_object_streams() {
    for password in [None, Some(""), Some("secret")] {
        let mut pdf = Pdf::new(password);
        pdf.stream(10, "/Length 11 0 R", b"abcde");
        pdf.object(11, "5");
        pdf.stream(12, "/Length 13 0 R", b"fghij");
        pdf.object_stream(20, &[(13, 5)], None);
        // The length of the object stream 30 is in the object stream 31.
        pdf.stream(14, "/Length 15 0 R", b"klmno");
        let inner = object_stream(&[(15, 5)]).1.len();
        pdf.object_stream(30, &[(15, 5)], Some(16));
        pdf.object_stream(31, &[(16, inner)], None);
        let doc = load(&pdf.end(), password).unwrap();
        assert_eq!(content(&doc, 10), b"abcde", "{password:?}");
        assert_eq!(content(&doc, 12), b"fghij", "{password:?}");
        assert_eq!(content(&doc, 14), b"klmno", "{password:?}");
        for number in [13, 15, 16] {
            assert!(doc.get_object((number, 0)).is_ok(), "{number}");
        }
    }
}

/// Some programs write `5.` (only a plain file is read that way).
#[test]
fn a_length_written_as_a_real() {
    let mut pdf = Pdf::new(None);
    pdf.stream(10, "/Length 11 0 R", b"abcde");
    pdf.object(11, "5.");
    assert_eq!(content(&load(&pdf.end(), None).unwrap(), 10), b"abcde");
}

/// A length that is no number, or nowhere to be found, leaves the rest of the file readable.
#[test]
fn a_length_that_is_no_number() {
    for password in [None, Some("")] {
        let mut pdf = Pdf::new(password);
        pdf.stream(10, "/Length 11 0 R", b"abcde");
        pdf.object(11, "[5]");
        pdf.stream(12, "/Length 77 0 R", b"abcde");
        pdf.stream(13, "/Length 14 0 R", b"abcde");
        pdf.stream(14, "/Length 5", b"abcde");
        let doc = load(&pdf.end(), password).unwrap();
        assert_eq!(content(&doc, 10), b"");
        assert_eq!(content(&doc, 14), b"abcde");
        assert_eq!(doc.get_pages().len(), 1);
    }
}

/// Lengths that lead back to themselves.
#[test]
fn lengths_in_a_circle() {
    for password in [None, Some("")] {
        let mut pdf = Pdf::new(password);
        pdf.stream(10, "/Length 10 0 R", b"abcde");
        pdf.stream(11, "/Length 12 0 R", b"abcde");
        pdf.stream(12, "/Length 11 0 R", b"abcde");
        // An object stream with its own length, and two with each other's.
        pdf.object_stream(20, &[(21, 5)], Some(21));
        pdf.object_stream(30, &[(31, 5)], Some(41));
        pdf.object_stream(40, &[(41, 5)], Some(31));
        pdf.stream(13, "/Length 31 0 R", b"abcde");
        let doc = load(&pdf.end(), password).unwrap();
        for number in [10, 11, 12, 13] {
            assert_eq!(content(&doc, number), b"", "{number}");
        }
        assert_eq!(doc.get_pages().len(), 1);
    }
}
