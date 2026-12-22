//! Tests of `--convert fillform` (#197): the copies of a form made from the rows of a CSV file are
//! read back and compared with the rows; the rules of the names; what is refused; what is reported.

use std::path::{Path, PathBuf};

use lopdf::Document;

use super::formdata_tests::{data_of, form, pairs};
use super::tests::encrypted_with;
use crate::fillform::{FillOptions, Source, names, run};
use crate::pdf::formdata_csv::Table;

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mmpdfedit-fill-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The pdf `form.pdf` (blank form) and the data file in a new folder.
fn setup(name: &str, csv: &[u8]) -> (PathBuf, PathBuf, PathBuf) {
    let dir = temp(name);
    let pdf = dir.join("form.pdf");
    std::fs::write(&pdf, form(false)).unwrap();
    let data = dir.join("people.csv");
    std::fs::write(&data, csv).unwrap();
    (dir, pdf, data)
}

fn options(data: &Path) -> FillOptions {
    FillOptions {
        data: Some(data.to_path_buf()),
        ..FillOptions::default()
    }
}

fn files_of(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn value_of(bytes: &[u8], field: &str) -> Vec<String> {
    pairs(&data_of(bytes))
        .into_iter()
        .find(|(name, _)| name == field)
        .unwrap_or_else(|| panic!("no field {field}"))
        .1
}

const HEADER: &str = "name,notes,agree,shape,colour,tags,size,address.street,address.city";

fn rows() -> Vec<[&'static str; 9]> {
    vec![
        [
            "Čťľňĺŕôžšď",
            "He said \"hi\"\nsecond, line",
            "Yes",
            "A",
            "g",
            "a\nc",
            "S",
            "Hlavná 1",
            "Košice",
        ],
        [
            "Jan", "plain", "Off", "B", "Red", "b", "M", "Ulica; 2", "Žilina",
        ],
        ["Ľuboš", "", "Yes", "Off", "g", "", "L", "", "Šamorín"],
    ]
}

fn csv_of(rows: &[[&str; 9]], delimiter: char) -> String {
    let quote = |c: &str| {
        if c.contains([delimiter, '"', '\n', '\r']) {
            format!("\"{}\"", c.replace('"', "\"\""))
        } else {
            c.to_owned()
        }
    };
    let sep = delimiter.to_string();
    let mut out = String::from("\u{feff}");
    out.push_str(&HEADER.replace(',', &sep));
    out.push_str("\r\n");
    for row in rows {
        let cells: Vec<String> = row.iter().map(|c| quote(c)).collect();
        out.push_str(&cells.join(&sep));
        out.push_str("\r\n");
    }
    out
}

fn check_copies(out: &Path, rows: &[[&str; 9]]) {
    let fields = HEADER.split(',');
    let expected_names: Vec<String> = (1..=rows.len())
        .map(|n| format!("form - {n}.pdf"))
        .collect();
    assert_eq!(files_of(out), expected_names);
    for (n, row) in rows.iter().enumerate() {
        let bytes = std::fs::read(out.join(&expected_names[n])).unwrap();
        for (field, value) in fields.clone().zip(row) {
            let got = value_of(&bytes, field);
            let want: Vec<String> = match field {
                "tags" => value
                    .split('\n')
                    .filter(|v| !v.is_empty())
                    .map(str::to_owned)
                    .collect(),
                _ => vec![(*value).to_owned()],
            };
            assert_eq!(got, want, "row {} field {field}", n + 1);
        }
    }
}

#[test]
fn three_rows_make_three_filled_copies_whose_data_equal_the_rows() {
    for delimiter in [',', ';'] {
        let (dir, pdf, data) = setup("rows", csv_of(&rows(), delimiter).as_bytes());
        let out = dir.join("out");
        let report = run(&pdf, &options(&data), Some(&out)).unwrap();
        assert!(report.contains("3 file(s)"), "{report}");
        check_copies(&out, &rows());
        // The original is not touched, and no copy starts from another one: row 3 has no tags
        // although row 1 had some.
        assert_eq!(std::fs::read(&pdf).unwrap(), form(false));
        let third = std::fs::read(out.join("form - 3.pdf")).unwrap();
        assert!(value_of(&third, "tags").is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn xfdf_is_one_record_and_the_default_folder_is_that_of_the_pdf() {
    let (dir, pdf, _) = setup("xfdf", b"");
    let xfdf = dir.join("one.xfdf");
    let filled = data_of(&form(true));
    std::fs::write(
        &xfdf,
        crate::pdf::formdata::write(crate::pdf::formdata::Format::Xfdf, &filled),
    )
    .unwrap();
    run(&pdf, &options(&xfdf), None).unwrap();
    let bytes = std::fs::read(dir.join("form - 1.pdf")).unwrap();
    assert_eq!(value_of(&bytes, "name"), ["Čťľňĺŕôžšď"]);
    assert_eq!(value_of(&bytes, "shape"), ["B"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_number_is_padded_to_the_digits_of_the_row_count() {
    let mut csv = String::from("name\n");
    for i in 0..12 {
        csv.push_str(&format!("p{i}\n"));
    }
    let (dir, pdf, data) = setup("pad", csv.as_bytes());
    let out = dir.join("out");
    run(&pdf, &options(&data), Some(&out)).unwrap();
    let files = files_of(&out);
    assert_eq!(files.len(), 12);
    assert_eq!(files[0], "form - 01.pdf");
    assert_eq!(files[11], "form - 12.pdf");
    let _ = std::fs::remove_dir_all(&dir);
}

fn table(header: &[&str], rows: &[&[&str]]) -> Source {
    Source::Table(Table {
        header: header.iter().map(|c| (*c).to_owned()).collect(),
        rows: rows
            .iter()
            .map(|r| r.iter().map(|c| (*c).to_owned()).collect())
            .collect(),
    })
}

#[test]
fn the_template_uses_columns_n_and_file() {
    let source = table(
        &["Surname", "n", "file", "City"],
        &[&["Novák", "x", "y", "Brno"], &["Kováč", "x", "y", "Nitra"]],
    );
    // Exact name first, then case does not matter; {n} and {file} win over columns of that name.
    assert_eq!(
        names("{Surname} {city} {n} {file}", &source, "form").unwrap(),
        ["Novák Brno 1 form.pdf", "Kováč Nitra 2 form.pdf"]
    );
    // `.pdf` is not added twice.
    assert_eq!(
        names("{Surname}.PDF", &source, "form").unwrap(),
        ["Novák.pdf", "Kováč.pdf"]
    );
    // Unknown placeholders are an error; a lone brace is text.
    let error = names("{nothing}", &source, "form").unwrap_err();
    assert!(error.contains("{nothing}"), "{error}");
    assert_eq!(
        names("a{b", &source, "form").unwrap(),
        ["a{b.pdf", "a{b (2).pdf"]
    );
}

#[test]
fn names_clash_regardless_of_case_and_empty_names_fall_back() {
    let source = table(&["x"], &[&["Ab"], &["aB"], &[""], &["  "], &["..."]]);
    assert_eq!(
        names("{x}", &source, "form").unwrap(),
        [
            "Ab.pdf",
            "aB (2).pdf",
            "form - 3.pdf",
            "form - 4.pdf",
            "form - 5.pdf"
        ]
    );
}

#[test]
fn a_value_never_leads_out_of_the_folder() {
    let hostile = [
        "..\\..\\evil",
        "../evil",
        "C:\\Windows\\evil",
        "\\\\server\\share\\x",
        "/etc/passwd",
        "CON",
        "nul.txt",
        "LPT1",
        "a:b",
    ];
    let rows: Vec<Vec<&str>> = hostile.iter().map(|h| vec![*h]).collect();
    let refs: Vec<&[&str]> = rows.iter().map(Vec::as_slice).collect();
    let source = table(&["x"], &refs);
    for name in names("{x}", &source, "form").unwrap() {
        assert!(!name.contains(['/', '\\', ':']), "{name}");
        let path = Path::new("out").join(&name);
        assert_eq!(path.parent(), Some(Path::new("out")), "{name}");
        let stem = name.trim_end_matches(".pdf").to_ascii_uppercase();
        assert!(!["CON", "NUL", "LPT1"].contains(&stem.split('.').next().unwrap()));
    }
}

#[test]
fn an_existing_file_stops_the_run_before_anything_is_written() {
    let (dir, pdf, data) = setup("exists", csv_of(&rows(), ',').as_bytes());
    let out = dir.join("out");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join("form - 2.pdf"), b"mine").unwrap();
    let error = run(&pdf, &options(&data), Some(&out)).unwrap_err();
    assert!(error.contains("form - 2.pdf"), "{error}");
    assert_eq!(files_of(&out), ["form - 2.pdf"]);
    assert_eq!(std::fs::read(out.join("form - 2.pdf")).unwrap(), b"mine");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_inputs_are_never_the_targets() {
    let (dir, pdf, data) = setup("inputs", csv_of(&rows(), ',').as_bytes());
    // The copy of row 1 would be the PDF itself.
    let mut same = options(&data);
    same.name = Some("form".into());
    let error = run(&pdf, &same, None).unwrap_err();
    assert!(error.contains("form.pdf"), "{error}");
    assert_eq!(std::fs::read(&pdf).unwrap(), form(false));
    // A data file that ends in .pdf and is named by the template.
    let as_pdf = dir.join("people.pdf");
    std::fs::rename(&data, &as_pdf).unwrap();
    let mut same = options(&as_pdf);
    same.name = Some("people".into());
    let before = std::fs::read(&as_pdf).unwrap();
    assert!(run(&pdf, &same, None).is_err());
    assert_eq!(std::fs::read(&as_pdf).unwrap(), before);
    assert_eq!(files_of(&dir), ["form.pdf", "people.pdf"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn fields_that_were_not_used_are_reported_per_row() {
    let csv = "name,locked,nosuch,size,agree\r\n\
               This name is much longer than twenty characters,x,y,M,Yes\r\n\
               Jan,,,L,No\r\n";
    let (dir, pdf, data) = setup("skipped", csv.as_bytes());
    let out = dir.join("out");
    let report = run(&pdf, &options(&data), Some(&out)).unwrap();
    let lines: Vec<&str> = report.lines().collect();
    assert!(lines[0].contains("2 file(s)"), "{report}");
    assert_eq!(lines.len(), 3, "{report}");
    for field in ["name", "locked", "nosuch"] {
        assert!(lines[1].contains(field), "{report}");
    }
    assert!(lines[1].starts_with("Row 1"), "{report}");
    assert!(lines[2].starts_with("Row 2"), "{report}");
    // The empty cell of the read-only field is skipped too, as in the window.
    assert!(lines[2].contains("locked"), "{report}");
    let first = std::fs::read(out.join("form - 1.pdf")).unwrap();
    assert_eq!(value_of(&first, "size"), ["M"]);
    assert_eq!(value_of(&first, "locked"), ["orig"]);
    assert_eq!(value_of(&first, "name"), [""]);
    let second = std::fs::read(out.join("form - 2.pdf")).unwrap();
    assert_eq!(value_of(&second, "agree"), ["Off"]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn short_rows_are_padded_and_long_rows_are_refused() {
    let (dir, pdf, data) = setup("ragged", b"name,size,agree\r\nJan,M\r\nEva\r\n");
    let out = dir.join("out");
    run(&pdf, &options(&data), Some(&out)).unwrap();
    let first = std::fs::read(out.join("form - 1.pdf")).unwrap();
    assert_eq!(value_of(&first, "size"), ["M"]);
    assert_eq!(value_of(&first, "agree"), ["Off"]);
    let second = std::fs::read(out.join("form - 2.pdf")).unwrap();
    assert_eq!(value_of(&second, "name"), ["Eva"]);
    assert_eq!(value_of(&second, "size"), [""]);
    let _ = std::fs::remove_dir_all(&dir);

    let (dir, pdf, data) = setup("long", b"name,size\r\nJan,M\r\nEva,S,extra\r\n");
    let out = dir.join("out");
    let error = run(&pdf, &options(&data), Some(&out)).unwrap_err();
    assert!(error.contains("Row 2") && error.contains('3'), "{error}");
    assert!(!out.exists() || files_of(&out).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn what_cannot_be_done_is_told() {
    // No data rows, no data file, a document without fields, no data file at all.
    let (dir, pdf, data) = setup("errors", b"name,size\r\n");
    let error = run(&pdf, &options(&data), None).unwrap_err();
    assert!(error.contains("people.csv"), "{error}");
    assert_eq!(files_of(&dir), ["form.pdf", "people.csv"]);
    assert!(run(&pdf, &FillOptions::default(), None).is_err());
    std::fs::write(&data, b"name\r\nJan\r\n").unwrap();
    let plain = dir.join("plain.pdf");
    std::fs::write(&plain, super::tests::saved(super::tests::document(1, 0))).unwrap();
    let error = run(&plain, &options(&data), None).unwrap_err();
    assert!(error.contains("plain.pdf"), "{error}");
    assert!(!dir.join("plain - 1.pdf").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn permissions_and_passwords_are_respected() {
    let (dir, pdf, data) = setup("rights", b"name\r\nJan\r\n");
    let make = |aes, user: &str, permissions| {
        encrypted_with(aes, user, permissions, |d| {
            *d = Document::load_mem(&form(false)).unwrap();
        })
    };
    use lopdf::Permissions;
    std::fs::write(&pdf, make(false, "", Permissions::PRINTABLE)).unwrap();
    assert!(run(&pdf, &options(&data), None).is_err());
    assert!(!dir.join("form - 1.pdf").exists());
    std::fs::write(&pdf, make(true, "secret", Permissions::all())).unwrap();
    assert!(run(&pdf, &options(&data), None).is_err());
    assert!(!dir.join("form - 1.pdf").exists());
    std::fs::write(&pdf, make(false, "", Permissions::FILLABLE)).unwrap();
    run(&pdf, &options(&data), None).unwrap();
    assert!(dir.join("form - 1.pdf").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn flattened_copies_have_no_fields_left() {
    let (dir, pdf, data) = setup("flat", csv_of(&rows(), ',').as_bytes());
    let out = dir.join("out");
    let mut flat = options(&data);
    flat.flatten = true;
    run(&pdf, &flat, Some(&out)).unwrap();
    assert_eq!(files_of(&out).len(), 3);
    for file in files_of(&out) {
        let bytes = std::fs::read(out.join(file)).unwrap();
        assert!(data_of(&bytes).entries.is_empty());
        assert!(Document::load_mem(&bytes).is_ok());
    }
    let _ = std::fs::remove_dir_all(&dir);
}
