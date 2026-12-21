//! Tests of the form data files (#123): round trips of the three formats with awkward text, and
//! files that are damaged or hostile.

use std::path::Path;

use super::*;

fn entry(name: &str, values: &[&str], button: bool) -> Entry {
    Entry {
        name: name.into(),
        values: values.iter().map(|v| (*v).to_owned()).collect(),
        button,
    }
}

/// Text that has been the trouble of every format: a newline, a carriage return, quotes, the
/// separators of CSV, Slovak letters, characters outside the basic plane, a lone space.
const NASTY: [&str; 9] = [
    "Čťľňĺŕôžšď ÁÄÉÍÓÚÝ",
    "two\nlines",
    "windows\r\nlines and\rmore",
    "a,b;c\td",
    "say \"hello\" & <b>'x'</b>",
    "emoji 😀 and clef 𝄞",
    "  padded  ",
    "(parentheses) \\ and #hash /slash %percent",
    "",
];

fn sample() -> FormData {
    let mut entries: Vec<Entry> = NASTY
        .iter()
        .enumerate()
        .map(|(i, text)| entry(&format!("form.text{i}"), &[text], false))
        .collect();
    entries.extend([
        entry("form.address.street", &["Hlavná 1"], false),
        entry("form.address.city", &["Košice"], false),
        entry("agree", &["Yes"], true),
        entry("later", &["Off"], true),
        entry("colour", &["g"], false),
        entry("tags", &["a", "b c"], false),
        entry("none", &[], false),
        entry("Čudné.meno", &["x"], false),
    ]);
    FormData { entries }
}

/// What a format keeps of an entry: the name and the values (CSV joins several in one cell).
fn plain(data: &FormData, csv: bool) -> Vec<(String, Vec<String>)> {
    data.entries
        .iter()
        .map(|e| {
            let values = if csv {
                vec![e.values.join("\n")]
            } else {
                e.values.clone()
            };
            (e.name.clone(), values)
        })
        .collect()
}

#[test]
fn xfdf_round_trip() {
    let data = sample();
    let bytes = write(Format::Xfdf, &data);
    let text = String::from_utf8(bytes.clone()).unwrap();
    assert!(text.contains("xmlns=\"http://ns.adobe.com/xfdf/\""));
    // The names are nested by their dots.
    assert!(text.contains("<field name=\"address\">"));
    let read = read(Format::Xfdf, &bytes).unwrap();
    // The tree puts the fields of a group together, so compare as sets of pairs.
    let mut want = plain(&data, false);
    let mut got = plain(&read.data, false);
    want.sort();
    got.sort();
    assert_eq!(got, want);
}

#[test]
fn fdf_round_trip_keeps_names_and_buttons() {
    let data = sample();
    let bytes = write(Format::Fdf, &data);
    assert!(bytes.starts_with(b"%FDF"));
    let read = read(Format::Fdf, &bytes).unwrap();
    let mut want = data.entries.clone();
    let mut got = read.data.entries;
    want.sort_by(|a, b| a.name.cmp(&b.name));
    got.sort_by(|a, b| a.name.cmp(&b.name));
    assert_eq!(got, want);
}

#[test]
fn csv_round_trip() {
    let mut data = sample();
    // One column per field: the names with a dot stay whole.
    data.entries.retain(|e| !e.name.is_empty());
    let bytes = write(Format::Csv, &data);
    assert!(bytes.starts_with(&[0xef, 0xbb, 0xbf]), "a byte order mark");
    let text = String::from_utf8(bytes.clone()).unwrap();
    assert!(text.contains("\r\n"));
    let read = read(Format::Csv, &bytes).unwrap();
    assert_eq!(plain(&read.data, true), plain(&data, true));
    assert_eq!(read.extra_rows, 0);
}

#[test]
fn csv_with_one_empty_value_keeps_its_row() {
    let data = FormData {
        entries: vec![entry("only", &[""], false)],
    };
    let read = read(Format::Csv, &write(Format::Csv, &data)).unwrap();
    assert_eq!(read.data, data);
}

#[test]
fn csv_takes_the_delimiter_of_the_header() {
    for (delimiter, name) in [(";", "semicolon"), ("\t", "tab"), (",", "comma")] {
        let text = format!(
            "a{delimiter}\"b{delimiter}c\"{delimiter}d\r\n1{delimiter}2{delimiter}\"x\ny\"\r\n"
        );
        let read = read(Format::Csv, text.as_bytes()).unwrap();
        let names: Vec<_> = read.data.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["a", &format!("b{delimiter}c"), "d"], "{name}");
        assert_eq!(read.data.entries[2].values, ["x\ny"], "{name}");
    }
}

#[test]
fn csv_uses_the_first_row_and_counts_the_others() {
    let text = "a,b\n1,2\n3,4\n\n5,6\n";
    let read = read(Format::Csv, text.as_bytes()).unwrap();
    assert_eq!(read.extra_rows, 2);
    assert_eq!(read.data.entries[0].values, ["1"]);
    // A short row leaves the rest empty, a long one is cut.
    let read = read_csv("a,b,c\n1\n");
    assert_eq!(read.data.entries[2].values, [""]);
    let read = read_csv("a\n1,2,3\n");
    assert_eq!(read.data.entries.len(), 1);
}

fn read_csv(text: &str) -> Read {
    read(Format::Csv, text.as_bytes()).unwrap()
}

#[test]
fn csv_damage_is_refused() {
    assert_eq!(
        read(Format::Csv, b"a,b\n\"never closed,1\n"),
        Err(FormDataError::NotFormData)
    );
    assert_eq!(read(Format::Csv, b"a,b\n"), Err(FormDataError::NoValues));
    assert_eq!(read(Format::Csv, b""), Err(FormDataError::NotFormData));
    assert_eq!(
        read(Format::Csv, &[0xff, 0xfe, b'a']),
        Err(FormDataError::NotFormData)
    );
    let wide = format!(
        "{}\n{}\n",
        "a,".repeat(MAX_FIELDS + 5),
        "1,".repeat(MAX_FIELDS + 5)
    );
    assert_eq!(
        read(Format::Csv, wide.as_bytes()),
        Err(FormDataError::TooLarge)
    );
}

#[test]
fn every_format_refuses_what_is_too_large() {
    let big = vec![b' '; MAX_BYTES as usize + 1];
    for format in [Format::Xfdf, Format::Fdf, Format::Csv] {
        assert_eq!(read(format, &big), Err(FormDataError::TooLarge));
    }
}

#[test]
fn xfdf_refuses_a_document_type_and_other_files() {
    let evil = "<?xml version=\"1.0\"?>\n<!DOCTYPE xfdf [<!ENTITY a \"boom\">]>\n<xfdf xmlns=\"http://ns.adobe.com/xfdf/\"><fields><field name=\"x\"><value>&a;</value></field></fields></xfdf>";
    assert_eq!(
        read(Format::Xfdf, evil.as_bytes()),
        Err(FormDataError::NotFormData)
    );
    for bad in [
        "",
        "<html/>",
        "not xml at all",
        "<xfdf><fields><field></xfdf>",
    ] {
        assert_eq!(
            read(Format::Xfdf, bad.as_bytes()),
            Err(FormDataError::NotFormData),
            "{bad}"
        );
    }
    assert_eq!(
        read(Format::Xfdf, &[0xff, 0xfe, 0x00]),
        Err(FormDataError::NotFormData)
    );
}

#[test]
fn xfdf_reads_files_of_other_programs() {
    let text = "\u{feff}<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<xfdf xmlns=\"http://ns.adobe.com/xfdf/\" xml:space=\"preserve\">\n<f href=\"form.pdf\"/>\n<fields>\n<field name=\"a\"><field name=\"b\"><value>1 &amp; 2</value></field><value>top</value></field>\n<field name=\"list\"><value>x</value><value>y</value></field>\n<field name=\"empty\"/>\n</fields>\n<ids original=\"1\"/>\n</xfdf>";
    let read = read(Format::Xfdf, text.as_bytes()).unwrap();
    let got = plain(&read.data, false);
    assert_eq!(
        got,
        [
            ("a".to_owned(), vec!["top".to_owned()]),
            ("a.b".to_owned(), vec!["1 & 2".to_owned()]),
            ("list".to_owned(), vec!["x".to_owned(), "y".to_owned()]),
            ("empty".to_owned(), vec![]),
        ]
    );
}

#[test]
fn xfdf_nesting_is_limited() {
    let depth = 5_000;
    let text = format!(
        "<xfdf><fields>{}{}</fields></xfdf>",
        "<field name=\"a\">".repeat(depth),
        "</field>".repeat(depth)
    );
    // Too deep for the parser, or cut by the depth limit: an answer, never a panic.
    let _ = read(Format::Xfdf, text.as_bytes());
    let ok = format!(
        "<xfdf><fields>{}<value>v</value>{}</fields></xfdf>",
        "<field name=\"a\">".repeat(MAX_DEPTH + 10),
        "</field>".repeat(MAX_DEPTH + 10)
    );
    let read = read(Format::Xfdf, ok.as_bytes()).unwrap();
    assert!(
        read.data
            .entries
            .iter()
            .all(|e| e.name.split('.').count() <= MAX_DEPTH + 1)
    );
}

fn fdf(body: &str) -> Vec<u8> {
    format!("%FDF-1.2\n{body}").into_bytes()
}

#[test]
fn fdf_strings_names_and_numbers() {
    let file = fdf("1 0 obj\n<< /FDF << /Fields [\n\
         << /T (plain) /V (a\\(b\\)\\\\ (nested) \\101\\11\\n\\\nz) >>\n\
         << /T <FEFF004800690141> /V <FEFF00480069D834DD1E> >>\n\
         << /T (latin) /V (\\344\\366) >>\n\
         << /T (hex) /V <4> >>\n\
         << /T (name) /V /Y#65s#20x >>\n\
         << /T (list) /V [(a) /b <FEFF0063>] /Ff 12 /X [1 2.5 -3 +4 .5 true null] >>\n\
         << /T (null) /V null >>\n\
         ] >> >>\nendobj\ntrailer\n<< /Root 1 0 R >>\n%%EOF");
    let read = read(Format::Fdf, &file).unwrap();
    let got = plain(&read.data, false);
    let expect = |name: &str| -> Vec<String> {
        got.iter()
            .find(|(n, _)| n == name)
            .unwrap_or_else(|| panic!("no {name}"))
            .1
            .clone()
    };
    assert_eq!(expect("plain"), ["a(b)\\ (nested) A\t\nz"]);
    assert_eq!(expect("Hi\u{141}"), ["Hi𝄞"]);
    assert_eq!(expect("latin"), ["äö"]);
    assert_eq!(expect("hex"), ["@"]);
    assert_eq!(expect("name"), ["Yes x"]);
    assert_eq!(expect("list"), ["a", "b", "c"]);
    assert!(got.iter().all(|(n, _)| n != "null"));
}

#[test]
fn fdf_follows_references_and_kids() {
    let file = fdf("1 0 obj\n<< /FDF 2 0 R >>\nendobj\n\
         2 0 obj\n<< /Fields 3 0 R >>\nendobj\n\
         3 0 obj\n[4 0 R 5 0 R]\nendobj\n\
         4 0 obj\n<< /T (form) /Kids [6 0 R << /T (direct) /V (d) >>] >>\nendobj\n\
         5 0 obj\n<< /T (single) /V (s) >>\nendobj\n\
         6 0 obj\n<< /T (leaf) /V (l) /Parent 4 0 R >>\nendobj\n\
         trailer\n<< /Root 1 0 R >>");
    let read = read(Format::Fdf, &file).unwrap();
    assert_eq!(
        plain(&read.data, false),
        [
            ("form.leaf".to_owned(), vec!["l".to_owned()]),
            ("form.direct".to_owned(), vec!["d".to_owned()]),
            ("single".to_owned(), vec!["s".to_owned()]),
        ]
    );
    // Without a trailer the object that has an `/FDF` is the root.
    let bare = fdf("7 0 obj\n<< /FDF << /Fields [<< /T (x) /V (1) >>] >> >>\nendobj");
    assert_eq!(read_fdf(&bare).data.entries.len(), 1);
}

fn read_fdf(bytes: &[u8]) -> Read {
    read(Format::Fdf, bytes).unwrap()
}

#[test]
fn fdf_damage_is_refused_and_never_loops() {
    let cases: [&[u8]; 9] = [
        b"",
        b"%PDF-1.4\n1 0 obj\n<< >>\nendobj",
        b"%FDF-1.2\n1 0 obj\n<< /FDF << /Fields [ (unterminated",
        b"%FDF-1.2\n1 0 obj\n<< /FDF << /Fields [ << /T (a) /V <ZZ> >> ] >> >>\nendobj",
        b"%FDF-1.2\n1 0 obj\n<< /FDF >>\nendobj",
        b"%FDF-1.2\n1 0 obj\n<< >>\nstream\nxx\nendstream\nendobj",
        b"%FDF-1.2\nxref\n0 1\n",
        b"%FDF-1.2\n1 0 obj\n<< /FDF << /Fields [ 99999999999999999999 ] >> >>\nendobj",
        b"%FDF-1.2\n1 0 obj\n<< /A 1 0 R",
    ];
    for case in cases {
        let _ = read(Format::Fdf, case);
    }
    assert!(read(Format::Fdf, cases[1]).is_err());
    assert!(read(Format::Fdf, cases[2]).is_err());
    assert!(read(Format::Fdf, cases[3]).is_err());
    assert!(read(Format::Fdf, cases[5]).is_err());
    assert!(read(Format::Fdf, cases[6]).is_err());
}

#[test]
fn fdf_deep_nesting_is_cut() {
    let depth = 100_000;
    let deep = fdf(&format!(
        "1 0 obj\n{}{}\nendobj",
        "[".repeat(depth),
        "]".repeat(depth)
    ));
    assert_eq!(read(Format::Fdf, &deep), Err(FormDataError::TooLarge));
    let dicts = fdf(&format!("1 0 obj\n{}\nendobj", "<< /A ".repeat(depth)));
    assert!(read(Format::Fdf, &dicts).is_err());
}

#[test]
fn fdf_cycles_and_shared_kids_are_read_once() {
    // A field that is its own kid, and a ladder of nodes that each name the next one twice: without
    // a note of what was read the second would take 2^40 steps.
    let mut body = String::from(
        "1 0 obj\n<< /FDF << /Fields [10 0 R] >> >>\nendobj\n\
         10 0 obj\n<< /T (loop) /V (v) /Kids [10 0 R] >>\nendobj\n",
    );
    for i in 0..40 {
        body.push_str(&format!(
            "{} 0 obj\n<< /T (n) /V (x) /Kids [{} 0 R {} 0 R] >>\nendobj\n",
            100 + i,
            101 + i,
            101 + i
        ));
    }
    let mut ladder = fdf(&body);
    ladder.extend(b"trailer\n<< /Root 1 0 R >>");
    let started = std::time::Instant::now();
    let _ = read(Format::Fdf, &ladder);
    assert!(started.elapsed().as_secs() < 5);
    let top = fdf(&(body.replace("[10 0 R]", "[100 0 R 10 0 R]") + "trailer\n<< /Root 1 0 R >>"));
    let read = read_fdf(&top);
    assert!(read.data.entries.len() <= 42, "{}", read.data.entries.len());
}

#[test]
fn fdf_field_count_is_limited() {
    let fields = "<< /T (f) /V (1) >> ".repeat(MAX_FIELDS + 10);
    let file = fdf(&format!(
        "1 0 obj\n<< /FDF << /Fields [{fields}] >> >>\nendobj"
    ));
    assert_eq!(read(Format::Fdf, &file), Err(FormDataError::TooLarge));
}

#[test]
fn the_type_of_a_file_is_known_by_name_or_content() {
    assert_eq!(Format::from_path(Path::new("a.XFDF")), Some(Format::Xfdf));
    assert_eq!(Format::from_path(Path::new("a.fdf")), Some(Format::Fdf));
    assert_eq!(Format::from_path(Path::new("a.csv")), Some(Format::Csv));
    assert_eq!(Format::from_path(Path::new("a.txt")), None);
    assert_eq!(Format::sniff(b"  %FDF-1.2"), Format::Fdf);
    assert_eq!(Format::sniff(b"\xef\xbb\xbf<?xml"), Format::Xfdf);
    assert_eq!(Format::sniff(b"a,b\n1,2"), Format::Csv);
    // The name wins, the content decides without a known extension.
    let xfdf = write(Format::Xfdf, &sample());
    assert!(read_file(Path::new("form.data"), &xfdf).is_ok());
    assert!(read_file(Path::new("form.fdf"), &xfdf).is_err());
}

/// An FDF as PDFBox or iText write it: a binary comment, a cross-reference table and `startxref`;
/// a stream object of an annotation is skipped.
#[test]
fn fdf_with_a_cross_reference_table_and_streams_is_read() {
    let mut file = b"%FDF-1.2\n%\xe2\xe3\xcf\xd3\n".to_vec();
    file.extend_from_slice(
        b"1 0 obj\n<< /FDF << /Fields [ << /T (a) /V (x) >> << /T (b) /V /Yes >> ] /F (form.pdf) /ID [<0102><0304>] >> >>\nendobj\n\
          2 0 obj\n<< /Length 9 >>\nstream\nabcd\nendstream\nendobj\n\
          xref\n0 3\n0000000000 65535 f \n0000000015 00000 n \n0000000200 00000 n \n\
          trailer\n<< /Size 3 /Root 1 0 R >>\nstartxref\n312\n%%EOF\n",
    );
    let read = read(Format::Fdf, &file).unwrap();
    assert_eq!(
        plain(&read.data, false),
        [
            ("a".to_owned(), vec!["x".to_owned()]),
            ("b".to_owned(), vec!["Yes".to_owned()])
        ]
    );
    assert!(read.data.entries[1].button);
    // A table of something else, and a stream that never ends, are still refused.
    assert!(read_fdf_result(b"%FDF-1.2\nxref\n0 1\n(x)\ntrailer << >>").is_err());
    assert!(read_fdf_result(b"%FDF-1.2\n1 0 obj << >> stream\nabc").is_err());
}

fn read_fdf_result(bytes: &[u8]) -> Result<Read, FormDataError> {
    read(Format::Fdf, bytes)
}

#[test]
fn many_fields_with_one_large_value_are_refused() {
    let big = "x".repeat(1_000_000);
    let fields: String = (0..5_000)
        .map(|i| format!("<< /T (f{i}) /V 5 0 R >> "))
        .collect();
    let file = format!(
        "%FDF-1.2\n5 0 obj ({big}) endobj\n1 0 obj << /FDF << /Fields [{fields}] >> >> endobj\n\
         trailer << /Root 1 0 R >>"
    );
    assert_eq!(
        crate::pdf::formdata_fdf::read(file.as_bytes()).unwrap_err(),
        FormDataError::TooLarge
    );
}
