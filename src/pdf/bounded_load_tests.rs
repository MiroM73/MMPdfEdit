//! Files whose object streams hold too much (#240), and ordinary ones that are read as lopdf reads them.

use lopdf::{Dictionary, ObjectStream, Permissions, dictionary};

use super::*;

/// A page and one object stream for each of these: the numbers it lists with their places, and the content.
/// The table is a classic one, so lopdf takes everything that is in the streams.
fn file(streams: &[(Vec<(u32, usize)>, String)]) -> Vec<u8> {
    let mut data = b"%PDF-1.7\n".to_vec();
    let mut places = Vec::new();
    let mut add = |head: String, stream: Option<&[u8]>| {
        places.push(data.len());
        data.extend(format!("{} 0 obj\n{head}", places.len()).bytes());
        if let Some(stream) = stream {
            data.extend(b"stream\n");
            data.extend(stream);
            data.extend(b"\nendstream");
        }
        data.extend(b"\nendobj\n");
    };
    add("<</Type/Catalog/Pages 2 0 R>>".into(), None);
    add("<</Type/Pages/Count 1/Kids[3 0 R]>>".into(), None);
    add("<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]>>".into(), None);
    for (members, content) in streams {
        let list: String = members
            .iter()
            .map(|m| format!("{} {} ", m.0, m.1))
            .collect();
        let mut packed = Stream::new(Dictionary::new(), (list.clone() + content).into_bytes());
        packed.compress().unwrap();
        let filter = if packed.dict.has(b"Filter") {
            "/Filter/FlateDecode"
        } else {
            ""
        };
        let head = format!(
            "<</Type/ObjStm/N {}/First {}{filter}/Length {}>>",
            members.len(),
            list.len(),
            packed.content.len()
        );
        add(head, Some(&packed.content));
    }
    let at = data.len();
    let rows: String = places
        .iter()
        .map(|p| format!("{p:010} 00000 n \n"))
        .collect();
    let size = places.len() + 1;
    data.extend(
        format!(
            "xref\n0 {size}\n0000000000 65535 f \n{rows}trailer\n<</Size {size}/Root 1 0 R>>\nstartxref\n{at}\n%%EOF\n"
        )
        .bytes(),
    );
    data
}

fn zeros(count: usize) -> String {
    format!("[{}]", "0 ".repeat(count))
}

fn refused(data: &[u8]) {
    let e = load(data, None).unwrap_err().to_string();
    assert!(e.contains("hold too much"), "{e}");
}

/// The file with an encryption for the empty password.
fn encrypted(data: &[u8]) -> Vec<u8> {
    let mut doc = Document::load_mem(data).unwrap();
    let id = Object::string_literal("0123456789abcdef");
    doc.trailer.set("ID", vec![id.clone(), id]);
    let version = lopdf::EncryptionVersion::V2 {
        document: &doc,
        owner_password: "owner",
        user_password: "",
        key_length: 128,
        permissions: Permissions::all(),
    };
    let state = lopdf::EncryptionState::try_from(version).unwrap();
    doc.encrypt(&state).unwrap();
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

#[test]
fn many_numbers_with_one_place_are_counted_each() {
    let members = |count: u32| (0..count).map(|n| (100 + n, 0)).collect();
    let data = file(&[(members(3000), zeros(5000))]);
    assert!(data.len() < 30_000, "{}", data.len());
    refused(&data);
    let few = file(&[(members(3), zeros(5000))]);
    assert_eq!(load(&few, None).unwrap().objects.len(), 4 + 3);
}

/// A stream whose length is the number 99 in the object stream 4, after which the same list comes `count` times.
fn length_in_stream(count: u32, key: &str) -> Vec<u8> {
    with_length_in_stream(count, key, "abcde")
}

/// The same with this in the stream (five characters, or the length is wrong).
fn with_length_in_stream(count: u32, key: &str, content: &str) -> Vec<u8> {
    let mut members = vec![(99, 0)];
    members.extend((0..count).map(|n| (100 + n, 4)));
    let mut data = file(&[(members, format!("5   {}", zeros(5000)))]);
    let start = data.windows(9).rposition(|w| w == b"startxref").unwrap();
    let prev = String::from_utf8_lossy(&data[start + 9..]).into_owned();
    let prev = prev.split_whitespace().next().unwrap();
    let body = (data.len() as u32).to_be_bytes();
    data.extend(format!("5 0 obj\n<<{key} 99 0 R>>stream\n{content}\nendstream\nendobj\n").bytes());
    let at = data.len();
    data.extend(format!("80 0 obj\n<</Type/XRef/W[1 4 1]/Index[5 1 99 1]/Size 200/Root 1 0 R/Prev {prev}/Length 12>>stream\n").bytes());
    data.extend([1, body[0], body[1], body[2], body[3], 0]);
    data.extend([2, 0, 0, 0, 4, 0]);
    data.extend(format!("\nendstream\nendobj\nstartxref\n{at}\n%%EOF\n").bytes());
    data
}

/// lopdf reads the stream with the length before a filter sees it.
#[test]
fn a_length_in_an_object_stream_is_no_way_around() {
    for key in ["/Length", "/L#65ngt#68", "/Length %(\n"] {
        refused(&length_in_stream(3000, key));
        let doc = load(&length_in_stream(3, key), None).unwrap();
        let stream = doc.get_object((5, 0)).unwrap().as_stream().unwrap();
        assert_eq!(stream.content, b"abcde", "{key}");
    }
    // Bearable once, but lopdf keeps the stream it read for the length.
    refused(&length_in_stream(450, "/Length"));
}

/// (That the file is refused would not show it: lopdf reads the stream first, and it is counted after.)
#[test]
fn only_lengths_in_object_streams_are_hidden() {
    let hidden = |data: &[u8]| {
        let countable = countable(data, &LoadOptions::default()).ok().unwrap();
        countable
            .windows(6)
            .filter(|w| *w == b"(9\x01\x01\x01)")
            .count()
    };
    assert_eq!(hidden(&length_in_stream(3, "/Length")), 1);
    let data = file(&[(vec![(99, 0)], "5".into())]);
    assert_eq!(hidden(&data), 0);
    let elsewhere = length_in_stream(3, "/Length");
    let at = elsewhere.windows(6).rposition(|w| w == b"99 0 R").unwrap();
    let mut elsewhere = elsewhere;
    elsewhere[at..at + 6].copy_from_slice(b" 1 0 R");
    assert_eq!(hidden(&elsewhere), 0);
}

/// The length of an object stream must not be in one: nobody can count what it holds.
#[test]
fn an_object_stream_with_such_a_length_is_refused() {
    let head = "/Type/ObjStm/N 1/First 4/Length";
    let data = with_length_in_stream(1, head, "7 0 1");
    let theirs = Document::load_mem(&data).unwrap();
    assert_eq!(theirs.get_object((7, 0)).unwrap(), &Object::Integer(1));
    refused(&data);
}

#[test]
fn lengths_that_are_references_are_found() {
    let found = |text: &str| {
        let found = lengths_elsewhere(text.as_bytes()).ok().unwrap();
        found
            .into_iter()
            .map(|(at, n)| (at.start, at.end, n))
            .collect::<Vec<_>>()
    };
    assert_eq!(found("/Length 5 0 R"), [(8, 13, 5)]);
    assert_eq!(found("/#4Cength%a\r007%\n0R"), [(12, 19, 7)]);
    assert_eq!(
        found("(/Length %)/Length 5 0 R\n 6 0 R"),
        [(26, 31, 6), (19, 24, 5)]
    );
    for other in [
        "/Length 5",
        "/Length1 5 0 R",
        "/Length 5 0 obj",
        "/Length 50R",
        "/Length",
    ] {
        assert_eq!(found(other), [], "{other}");
    }
    assert!(lengths_elsewhere("/Length %".repeat(20_000).as_bytes()).is_err());
}

/// Each stream is harmless by itself.
#[test]
fn all_streams_count_together() {
    let stream = |n: u32| (vec![(100 + n, 0)], zeros(500_000));
    let streams = |count| (0..count).map(stream).collect::<Vec<_>>();
    refused(&file(&streams(20)));
    // (An encrypted file, or one that is repaired, is in memory twice.)
    let two = file(&streams(5));
    assert!(load(&two, None).is_ok());
    assert!(check(&two, LoadOptions::default(), true).is_err());
}

#[test]
fn blanks_read_again_and_again_are_not_free() {
    let members = (0..3000).map(|n| (100 + n, 0)).collect();
    refused(&file(&[(members, " ".repeat(1_000_000) + "1")]));
}

#[test]
fn streams_of_an_encrypted_file_are_counted() {
    let stored = |count: u32| {
        // (lopdf would write the members one by one, so the stream is no `/ObjStm` until it is encrypted.)
        let members = (0..count).map(|n| (100 + n, 0)).collect();
        let plain = file(&[(members, zeros(5000))]);
        let hidden = plain.windows(7).position(|w| w == b"/ObjStm").unwrap();
        let mut data = plain.clone();
        data[hidden..hidden + 7].copy_from_slice(b"/ObjStx");
        let mut data = encrypted(&data);
        let hidden = data.windows(7).position(|w| w == b"/ObjStx").unwrap();
        data[hidden..hidden + 7].copy_from_slice(b"/ObjStm");
        // A row that leads into the stream, or lopdf leaves it alone.
        let start = data.windows(9).rposition(|w| w == b"startxref").unwrap();
        let text = String::from_utf8_lossy(&data[start + 9..]).into_owned();
        let prev = text.split_whitespace().next().unwrap().to_owned();
        let old = Document::load_mem(&data).unwrap();
        let trailer = data[..start].windows(7).rposition(|w| w == b"trailer");
        let trailer = data[trailer.unwrap() + 7..start].to_vec();
        let trailer = String::from_utf8_lossy(&trailer).into_owned();
        let entries = trailer
            .trim()
            .trim_start_matches("<<")
            .trim_end_matches(">>");
        let at = data.len();
        let size = old.max_id + 100;
        let row = [2, 0, 0, 0, 4, 0];
        data.extend(
            format!("90 0 obj\n<</Type/XRef/W[1 4 1]/Index[100 1]{entries}/Prev {prev}/Length 6>>stream\n")
                .replace("/Size", &format!("/Size {size}/Old"))
                .bytes(),
        );
        data.extend(row);
        data.extend(format!("\nendstream\nendobj\nstartxref\n{at}\n%%EOF\n").bytes());
        data
    };
    let few = load(&stored(3), None).unwrap();
    assert!(!few.is_encrypted());
    assert_eq!(
        few.get_object((100, 0)).unwrap().as_array().unwrap().len(),
        5000
    );
    refused(&stored(3000));
    // Bearable once, but lopdf copies what is in the streams of an encrypted file.
    let plain = file(&[((0..450).map(|n| (100 + n, 0)).collect(), zeros(5000))]);
    assert!(load(&plain, None).is_ok());
    refused(&stored(450));
}

/// What is counted is never less than what lopdf makes, and not much more.
#[test]
fn values_are_counted_as_lopdf_makes_them() {
    fn made(object: &Object) -> usize {
        1 + match object {
            Object::Array(items) => items.iter().map(made).sum(),
            Object::Dictionary(d) => d.iter().map(|(_, value)| made(value)).sum(),
            _ => 0,
        }
    }
    for text in [
        "1",
        "null",
        "[]",
        "<<>>",
        "[1 2 3]4 5",
        "[1 0 R 2 0 R]",
        "[0+0+0.0.0.0truefalsenull]",
        "[/A/B/C#20d]",
        "[(a]b)(a\\)]b)(a(])b)1 2]",
        "[<5D>1<5d 3e>2]",
        "<</A[1 2]/B<</C(>>)/D 1>>/E 2>>",
        "[%]\n1 2 3]",
        "[[1][2[3]]<</A[4]>>]",
        "  \0\t%x\r[1 2]",
        "[1 2 3",
        "[null1null2true3 0R4false5]",
        "[1 >> 3]",
    ] {
        let head = dictionary! { "Type" => "ObjStm", "N" => 1, "First" => 4 };
        let stream = Stream::new(head, format!("7 0 {text}").into_bytes());
        let read = ObjectStream::new(&stream).unwrap();
        let made: usize = read.objects.values().map(made).sum();
        let counted = values(text.as_bytes(), 1000);
        assert!(counted >= made, "{text}: {counted} < {made}");
        assert!(counted <= 5 * made.max(4), "{text}: {counted}, {made}");
        assert_eq!(price(&stream, 1000), 1 + counted, "{text}");
        assert!(values(text.as_bytes(), 0) >= 1);
    }
}

#[test]
fn a_file_is_read_as_lopdf_reads_it() {
    let catalog = "<</Type/Catalog/Pages 101 0 R>>";
    let pages = "<</Type/Pages/Count 1/Kids[3 0 R]>>";
    let members = vec![(100, 0), (101, catalog.len())];
    let plain = file(&[(members, format!("{catalog}{pages}"))]);
    let changed = |from: &str, to: &str| {
        assert_eq!(from.len(), to.len());
        let at = plain
            .windows(from.len())
            .rposition(|w| w == from.as_bytes());
        let mut data = plain.clone();
        let at = at.unwrap();
        data[at..at + to.len()].copy_from_slice(to.as_bytes());
        data
    };
    let rows = "0000000009 00000 n";
    for (name, data) in [
        ("as it is", plain.clone()),
        // The table leads past the catalog, so lopdf looks for the objects itself.
        ("wrong row", changed(rows, "0000000011 00000 n")),
        ("no table", changed("startxref", "startxxxx")),
        ("name in another spelling", {
            let mut data = plain.clone();
            let at = data.windows(6).position(|w| w == b"/First").unwrap();
            data.splice(at..at + 6, *b"/F#69rst");
            data
        }),
    ] {
        let ours = load(&data, None).unwrap();
        let theirs = Document::load_mem(&data).unwrap();
        assert_eq!(ours.objects, theirs.objects, "{name}");
        assert_eq!(ours.trailer, theirs.trailer, "{name}");
        assert_eq!(ours.xref_recovery, theirs.xref_recovery, "{name}");
        assert_eq!(ours.xref_start, theirs.xref_start, "{name}");
        assert_eq!(ours.max_id, theirs.max_id, "{name}");
        assert!(ours.objects.contains_key(&(101, 0)), "{name}");
    }
}

/// The stream the table does not know is found only when lopdf repairs the file.
#[test]
fn a_repair_is_counted_too() {
    let members = (0..3000).map(|n| (100 + n, 0)).collect();
    let mut data = file(&[(members, zeros(5000))]);
    let row = |data: &[u8], row: &[u8]| data.windows(row.len()).rposition(|w| w == row).unwrap();
    let catalog = row(&data, b"0000000009 00000 n");
    data[catalog..catalog + 10].copy_from_slice(b"0000000011");
    let container = data.windows(8).position(|w| w == b"\n4 0 obj").unwrap() + 1;
    let at = row(&data, format!("{container:010} 00000 n").as_bytes());
    data[at..at + 18].copy_from_slice(b"0000000000 00000 f");
    // The table as it is leads to no object stream.
    assert!(check(&data, LoadOptions::default(), false).is_ok());
    refused(&data);
}

/// Measures the second reading (run with `--release --ignored --nocapture`, files in `MMPDF_FILES`).
#[test]
#[ignore = "a measurement"]
fn time_of_reading() {
    for path in std::env::var("MMPDF_FILES").unwrap_or_default().split(';') {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        let start = std::time::Instant::now();
        let theirs = Document::load_mem(&bytes).map(|doc| doc.objects);
        let lopdf = start.elapsed();
        let start = std::time::Instant::now();
        let ours = load(&bytes, None).map(|doc| doc.objects);
        println!(
            "{} MB: lopdf {lopdf:?}, here {:?}, the same: {}, {:?}",
            bytes.len() >> 20,
            start.elapsed(),
            theirs.as_ref().ok() == ours.as_ref().ok(),
            ours.err()
        );
    }
}
