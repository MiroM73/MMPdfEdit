//! Files whose object streams hold too many values (#240), and ordinary ones that are read as lopdf reads them.

use std::collections::HashSet;
use std::path::PathBuf;

use lopdf::{Dictionary, Object, Permissions, Stream};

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
    assert!(e.contains("hold too many values"), "{e}");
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

/// The length of an object stream must not be in one, but lopdf reads it.
#[test]
fn an_object_stream_with_such_a_length_is_read() {
    let head = "/Type/ObjStm/N 1/First 4/Length";
    let data = with_length_in_stream(1, head, "7 0 1");
    let doc = load(&data, None).unwrap();
    assert_eq!(doc.get_object((7, 0)).unwrap(), &Object::Integer(1));
}

/// Each stream is harmless by itself.
#[test]
fn all_streams_count_together() {
    let stream = |n: u32| (vec![(100 + n, 0)], zeros(500_000));
    let streams = |count| (0..count).map(stream).collect::<Vec<_>>();
    refused(&file(&streams(20)));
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
        "[null1null2true3 0R4false5null1null2null3null4null5null6true7true8]",
        "[1 >> 3]",
    ] {
        let data = file(&[(vec![(100, 0)], text.into())]);
        let with = |limit| {
            let options = LoadOptions {
                max_object_stream_values: limit,
                ..LoadOptions::default()
            };
            Document::load_mem_with_options(&data, options)
        };
        let made = with(None).unwrap().get_object((100, 0)).map_or(0, made);
        assert!(with(Some(made)).is_err(), "{text}: less than {made}");
        assert!(with(Some(5 * made.max(4) + 1)).is_ok(), "{text}: {made}");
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
    refused(&data);
}

/// Whether `file` is declared as a test module: with `#[cfg(test)]`, or by a file that is one.
fn test_files(sources: &[(PathBuf, String)]) -> HashSet<String> {
    let mut found = HashSet::new();
    loop {
        let before = found.len();
        for (path, text) in sources {
            let in_test = found.contains(&file_name(path));
            let (mut attributes, mut named) = (false, None);
            for line in text.lines().map(str::trim) {
                if line.starts_with("#[") {
                    attributes |=
                        line.starts_with("#[cfg(test)") || line.starts_with("#[cfg(all(test");
                    if let Some(rest) = line.strip_prefix("#[path = \"") {
                        named = rest.strip_suffix("\"]").map(str::to_owned);
                    }
                    continue;
                }
                let module = line.strip_suffix(';').and_then(|line| {
                    let (before, module) = line.rsplit_once("mod ")?;
                    (before.is_empty() || before.starts_with("pub")).then_some(module)
                });
                if let Some(module) = module
                    && (attributes || in_test)
                {
                    let file = named.take().unwrap_or_else(|| format!("{module}.rs"));
                    let file = file.rsplit('/').next().unwrap_or_default();
                    // Only a name that says so: a file that is also used elsewhere stays checked.
                    if file.contains("tests") {
                        found.insert(file.to_owned());
                    }
                }
                (attributes, named) = (false, None);
            }
        }
        if found.len() == before {
            return found;
        }
    }
}

fn file_name(path: &std::path::Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}

/// The sources of the program without its tests: test modules in files and the `mod tests` blocks.
fn program_sources() -> Vec<(PathBuf, String)> {
    let mut folders = vec![PathBuf::from("src")];
    let mut sources = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                sources.push((path, text.replace("\r\n", "\n")));
            }
        }
    }
    let tests = test_files(&sources);
    sources.retain(|(path, _)| !tests.contains(&file_name(path)));
    for (_, text) in &mut sources {
        *text = program_code(text);
    }
    assert!(sources.len() > 100, "{}", sources.len());
    sources
}

/// `text` without the blocks of `mod tests { … }` and without comment lines.
fn program_code(text: &str) -> String {
    let mut rest = text;
    let mut code = String::new();
    while let Some((before, block)) = rest.split_once("#[cfg(test)]\nmod tests {") {
        code += before;
        // (rustfmt puts the closing brace of the block at the start of its line.)
        rest = block.split_once("\n}").map_or("", |(_, after)| after);
    }
    code += rest;
    let lines = code
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"));
    lines.collect::<Vec<_>>().join("\n")
}

/// The first of `names` that `code` uses. A name is a whole word: `get_plain_content` is not found in
/// `get_plain_content_with_limit`. One that ends with `*` may go on.
fn used<'a>(code: &str, names: &[&'a str]) -> Option<&'a str> {
    let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    names.iter().copied().find(|name| {
        let (name, open) = match name.strip_suffix('*') {
            Some(name) => (name, true),
            None => (*name, false),
        };
        code.match_indices(name).any(|(at, _)| {
            let starts = !word(name.chars().next()) || !word(code[..at].chars().next_back());
            let after = code[at + name.len()..].chars().next();
            let ends = open || !word(name.chars().next_back()) || !word(after);
            starts && ends
        })
    })
}

/// Loading a file; only this module may do it, with its limit.
const LOADING: &[&str] = &[
    "Document::load*",
    "IncrementalDocument::load*",
    "ObjectStream::new*",
    ".decrypt",
    ".decrypt_raw",
];

/// What of lopdf unpacks or reads something without a limit; the forms with one are used instead.
const UNLIMITED: &[&str] = &[
    "decompressed_content",
    "get_plain_content",
    "get_page_content",
    "get_and_decode_page_content",
    // flate2's `decompress` takes its buffers, lopdf's takes nothing.
    ".decompress()",
    "Stream::decompress",
    "Document::decompress",
    "extract_stream",
    "extract_text",
    "extract_text_chunks",
    "get_font_encoding",
    "replace_text",
    "replace_partial_text",
    "ObjectStream::new",
    "decode_xref_stream",
    "Content::decode",
    "Content::decode_iter",
    "Content::decode_strict",
    "decode_content",
    "content_strict",
    "Document::decrypt",
    ".decrypt",
    ".decrypt_raw",
];

/// lopdf has no limit unless it is given one, so only this module may load a file with it.
#[test]
fn nothing_else_in_the_program_loads_a_file_with_lopdf() {
    for (path, code) in program_sources() {
        if file_name(&path) != "bounded_load.rs" {
            assert_eq!(used(&code, LOADING), None, "{}", path.display());
        }
    }
}

#[test]
fn nothing_in_the_program_unpacks_a_stream_without_a_limit() {
    for (path, code) in program_sources() {
        assert_eq!(used(&code, UNLIMITED), None, "{}", path.display());
    }
}

/// The two checks above find what they are meant to.
#[test]
fn the_check_of_the_sources_finds_what_it_should() {
    let found = |code: &str| used(&program_code(code), UNLIMITED);
    for code in [
        "stream.get_plain_content()",
        ".and_then(Stream::get_plain_content)",
        "map(lopdf::Stream::decompressed_content);",
        "doc.replace_text(1, a, b, None)",
        "doc.replace_partial_text(1, a, b, None)",
        "ObjectStream::new(&stream)",
        "lopdf::xref::decode_xref_stream(stream)",
        "Content::decode(&data)",
        "#[cfg(test)]\nmod tests {\n    fn a() {}\n}\nfn b(s: &Stream) { s.decompress(); }",
    ] {
        assert!(found(code).is_some(), "{code}");
    }
    for code in [
        "stream.get_plain_content_with_limit(MAX)",
        "doc.get_page_content_with_limit(id, MAX)",
        "ObjectStream::new_with_limit(&stream, Some(MAX))",
        "decode_xref_stream_with_limit(stream, Some(MAX))",
        "Content::decode_iter_limited(data, MAX)",
        "// get_plain_content() is not used",
        "decompress.decompress(input, &mut out, FlushDecompress::None)",
        "#[cfg(test)]\nmod tests {\n    fn a(s: &Stream) {\n        s.get_plain_content();\n    }\n}\n",
    ] {
        assert_eq!(found(code), None, "{code}");
    }
    let load = |code: &str| used(code, LOADING);
    assert!(load("Document::load_mem(&bytes)").is_some());
    assert_eq!(load("PdfDocument::load(bytes)"), None);
    let file = |name: &str, text: &str| (PathBuf::from(name), text.to_owned());
    let tests = test_files(&[
        file(
            "a.rs",
            "#[cfg(test)]\n#[path = \"a_tests.rs\"]\nmod tests;\nmod tests_of_users;",
        ),
        file("a_tests.rs", "#[path = \"b_tests.rs\"]\nmod more;"),
    ]);
    let mut tests: Vec<_> = tests.into_iter().collect();
    tests.sort();
    assert_eq!(tests, ["a_tests.rs", "b_tests.rs"]);
}

/// Measures the reading (run with `--release --ignored --nocapture`, files in `MMPDF_FILES`).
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
