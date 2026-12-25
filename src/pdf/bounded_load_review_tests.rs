//! Ways around the count of #240 that an independent review found. In each file lopdf reads the length of a
//! stream from an object stream that was not counted.

use lopdf::{EncryptionState, EncryptionVersion, Permissions, dictionary};

use super::*;

const LENGTH_ELSEWHERE: &str = "<</Length 99 0 R>>stream\nabcde\nendstream";

/// A file with a cross-reference stream.
#[derive(Default)]
struct File {
    data: Vec<u8>,
    rows: Vec<(u32, [u8; 6])>,
}

impl File {
    fn new() -> Self {
        let mut file = Self {
            data: b"%PDF-1.7\n".to_vec(),
            ..Self::default()
        };
        file.object(1, 1, b"<</Type/Catalog/Pages 2 0 R>>");
        file.object(2, 2, b"<</Type/Pages/Count 1/Kids[3 0 R]>>");
        file.object(3, 3, b"<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]>>");
        file
    }

    /// The number of the row may be another one than that in the header.
    fn object(&mut self, row: u32, number: u32, body: &[u8]) {
        let [a, b, c, d] = (self.data.len() as u32).to_be_bytes();
        self.rows.push((row, [1, a, b, c, d, 0]));
        self.data.extend(format!("{number} 0 obj\n").bytes());
        self.data.extend(body);
        self.data.extend(b"\nendobj\n");
    }

    fn stream(&mut self, number: u32, head: &str, content: &[u8]) {
        let mut body = format!("<<{head}/Length {}>>stream\n", content.len()).into_bytes();
        body.extend(content);
        body.extend(b"\nendstream");
        self.object(number, number, &body);
    }

    /// The object is in the object stream 4.
    fn packed(&mut self, number: u32) {
        self.rows.push((number, [2, 0, 0, 0, 4, 0]));
    }

    fn end(mut self, trailer: &str) -> Vec<u8> {
        self.rows.sort_unstable();
        let at = self.data.len();
        let index: String = self.rows.iter().map(|r| format!("{} 1 ", r.0)).collect();
        let (size, length) = (self.rows.last().unwrap().0 + 1, self.rows.len() * 6);
        self.data.extend(
            format!("900 0 obj\n<</Type/XRef/W[1 4 1]/Index[{index}]/Size {size}/Root 1 0 R{trailer}/Length {length}>>stream\n")
                .bytes(),
        );
        self.data.extend(self.rows.iter().flat_map(|r| r.1));
        self.data
            .extend(format!("\nendstream\nendobj\nstartxref\n{at}\n%%EOF\n").bytes());
        self.data
    }
}

/// The dictionary and the content of an object stream: 99 is the number 5, and 5000 numbers lead to one list.
fn many(between: &str) -> (String, String) {
    let place = 1 + between.len();
    let list: String = (0..5000)
        .map(|k| format!("{} {place} ", 1000 + k))
        .collect();
    let list = format!("99 0 {list}");
    let head = format!("/N 5001/First {}", list.len());
    (head, format!("{list}5{between}[{}]", "0 ".repeat(1000)))
}

/// `file` with an encryption for the empty password, and the end of its trailer for an update.
fn encrypted(file: File, id: &str) -> (File, String) {
    let mut doc = Document::load_mem(&file.end("")).unwrap();
    doc.objects.remove(&(900, 0));
    doc.reference_table.cross_reference_type = lopdf::xref::XrefType::CrossReferenceTable;
    let id = Object::string_literal(id);
    doc.trailer = dictionary! { "Root" => (1, 0), "ID" => vec![id.clone(), id] };
    let version = EncryptionVersion::V2 {
        document: &doc,
        owner_password: "owner",
        user_password: "",
        key_length: 128,
        permissions: Permissions::all(),
    };
    let state = EncryptionState::try_from(version).unwrap();
    doc.encrypt(&state).unwrap();
    let mut data = Vec::new();
    doc.save_to(&mut data).unwrap();
    // (lopdf would write the members one by one.)
    let at = data.windows(7).position(|w| w == b"/ObjStx").unwrap();
    data[at..at + 7].copy_from_slice(b"/ObjStm");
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
    let rows = Vec::new();
    (File { data, rows }, format!("/Prev {prev}{trailer}"))
}

fn refused(name: &str, data: &[u8]) {
    let answer = load(data, None).map(|doc| doc.objects.len());
    let why = answer.map_err(|e| e.to_string());
    assert!(
        why.as_ref().is_err_and(|e| e.contains("hold too much")),
        "{name}: {why:?}"
    );
}

#[test]
fn the_encryption_dictionary_is_a_stream() {
    let (head, content) = many("   ");
    let mut file = File::new();
    file.stream(4, &format!("/Type/ObjStm{head}"), content.as_bytes());
    file.object(5, 5, LENGTH_ELSEWHERE.as_bytes());
    file.packed(99);
    refused("stream", &file.end("/Encrypt 5 0 R"));
}

#[test]
fn an_encrypted_object_stream_the_filter_does_not_see() {
    let (head, content) = many("%yyyyyyyy\n");
    for trick in [
        "another object 4",
        "endobj in the data",
        "the text in the ID",
    ] {
        let mut file = File::new();
        file.stream(4, &format!("/Type/ObjStx{head}"), content.as_bytes());
        let id = match trick {
            "the text in the ID" => "/Length 99 0 R..",
            _ => "0123456789abcdef",
        };
        let (mut file, trailer) = encrypted(file, id);
        file.object(50, 50, LENGTH_ELSEWHERE.as_bytes());
        match trick {
            "another object 4" => file.object(60, 4, b"null"),
            "endobj in the data" => {
                let data = &mut file.data;
                let head = data.windows(7).position(|w| w == b"/ObjStm").unwrap();
                let start = data[head..].windows(7).position(|w| w == b"stream\n");
                let at = head + start.unwrap() + 7 + content.find("yyy").unwrap();
                data[at..at + 6].copy_from_slice(b"endobj");
            }
            _ => {}
        }
        file.packed(99);
        refused(trick, &file.end(&trailer));
    }
}

/// The text of a length in the data of the stream, where a letter is the length of what follows.
#[test]
fn a_length_in_the_data_of_an_object_stream() {
    let literal = |bytes: &[u8]| -> Vec<u8> {
        let runs = bytes.chunks(128);
        runs.flat_map(|c| [&[c.len() as u8 - 1], c].concat())
            .collect()
    };
    // `R` (82): 83 characters. With another letter everything after it moves.
    let comment = b"%/Length 99 0 ";
    let after = "x".repeat(83);
    let place = comment.len() + after.len() + 1;
    let list: String = (0..5000)
        .map(|k| format!("{} {place} ", 1000 + k))
        .collect();
    let mut data = literal(list.as_bytes());
    data.extend(literal(comment));
    data.push(b'R');
    data.extend(after.bytes());
    data.extend(literal(format!("\n[{}]", "0 ".repeat(1000)).as_bytes()));
    let head = format!(
        "/Type/ObjStm/N 5000/First {}/Filter/RunLengthDecode",
        list.len()
    );
    let mut file = File::new();
    file.stream(4, &head, &data);
    file.packed(99);
    refused("run length", &file.end(""));
}

/// What stands there instead must not change what is counted or where it is, so also harmless files are refused.
#[test]
fn the_text_of_a_length_in_data_is_refused() {
    let with = |text: &str| {
        let mut file = File::new();
        let content = format!("99 0 5 %{text}\n");
        file.stream(4, "/Type/ObjStm/N 1/First 5", content.as_bytes());
        file.packed(99);
        file.end("")
    };
    assert!(load(&with("/Length 99 0 X"), None).is_ok());
    refused("object stream", &with("/Length 99 0 R"));

    // In a row of the table: a place far behind the end of the file.
    let with = |text: &str| {
        let mut file = File::new();
        file.stream(4, "/Type/ObjStm/N 1/First 5", b"98 0 5");
        let at = file.data.len();
        let mut rows = Vec::new();
        for (_, [kind, a, b, c, d, _]) in &file.rows {
            rows.extend([*kind, 0, 0, 0, 0, *a, *b, *c, *d]);
            rows.extend([0; 8]);
        }
        rows.extend(format!("\x01  {text}").bytes());
        let length = rows.len();
        file.data.extend(
            format!("900 0 obj\n<</Type/XRef/W[1 8 8]/Index[1 4 300 1]/Size 301/Root 1 0 R/Length {length}>>stream\n")
                .bytes(),
        );
        file.data.extend(rows);
        file.data
            .extend(format!("\nendstream\nendobj\nstartxref\n{at}\n%%EOF\n").bytes());
        file.data
    };
    assert!(load(&with("/Length 99 0 X"), None).is_ok());
    refused("table", &with("/Length 99 0 R"));
}

/// In a damaged file lopdf looks for the lengths of streams without an end in the bytes of the file.
#[test]
fn a_length_that_moves_the_search_for_objects() {
    let (head, content) = many("\nendstream\nendobj\n(   ");
    let content = content.replace("5\nendstream\nendobj\n(   ", "(\nendstream\nendobj\n)   ");
    let mut file = File::new();
    file.object(7, 7, b"10");
    let body = format!("<</Type/ObjStm{head}/Length 7 0 R>>stream\n{content}\nendstream");
    file.object(4, 4, body.as_bytes());
    file.packed(99);
    let mut data = file.end("");
    let start = data.windows(9).rposition(|w| w == b"startxref").unwrap();
    data.truncate(start);
    data.extend(b"8 0 obj\n<</Length 300/Length 99 0 R>>stream\n7 0 obj\n");
    data.extend(format!("{}\nendobj\n{}", content.len(), " ".repeat(400)).bytes());
    refused("repair", &data);
}

/// lopdf is content with the file as it is when it cannot repair it.
#[test]
fn a_repair_that_fails_leaves_the_file_as_it_is() {
    let mut file = File {
        data: b"%PDF-1.7\n".to_vec(),
        rows: Vec::new(),
    };
    file.object(1, 1, b"<</Type/Catalog>>");
    file.object(6, 6, b"<</First 1>>");
    let key = "01234567890123456789012345678901";
    let handler = format!("<</Filter/Standard/V 1/R 2/P -4/O({key})/U({key})>>");
    file.object(9, 9, handler.as_bytes());
    let trailer = b"null\ntrailer\n<</Root 1 0 R/Size 20/Encrypt 9 0 R/ID[(a)(a)]>>";
    file.object(7, 7, trailer);
    let data = file.end("");
    for password in [None, Some("x")] {
        let options = LoadOptions {
            password: password.map(str::to_owned),
            ..LoadOptions::default()
        };
        let theirs = Document::load_mem_with_options(&data, options).unwrap();
        assert_eq!(load(&data, password).unwrap().objects, theirs.objects);
    }
}
