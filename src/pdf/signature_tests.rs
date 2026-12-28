//! Tests of the signature parsing and of the comparison of revisions (#109). The files are built
//! here with a fake CMS blob (the structure is what is tested; the cryptography is tested in
//! `sigverify_tests`); the real signed samples are in `tests/signatures/`.

use std::collections::BTreeMap;

use lopdf::Object;

use super::*;
use crate::pdf::signature_diff::{self, ChangeKind, Changes, Side, Usage, allowed};

/// Bytes reserved for the blob (the hex string has twice as many characters).
const SLOT: usize = 600;
const WIDTH: usize = 10;

/// A file with a classic cross-reference table that can grow by incremental updates.
pub(crate) struct Builder {
    pub data: Vec<u8>,
    offsets: BTreeMap<u32, usize>,
    pending: Vec<u32>,
    prev: Option<usize>,
}

impl Builder {
    pub fn new() -> Self {
        Self {
            data: b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec(),
            offsets: BTreeMap::new(),
            pending: Vec::new(),
            prev: None,
        }
    }

    /// Continues a file written by `Builder` or by the sample script (classic table).
    pub fn resume(data: Vec<u8>) -> Self {
        let text = String::from_utf8_lossy(&data[data.len().saturating_sub(64)..]).into_owned();
        let at = text.rfind("startxref").expect("startxref");
        let prev: usize = text[at + 9..]
            .split_whitespace()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        Self {
            data,
            offsets: BTreeMap::new(),
            pending: Vec::new(),
            prev: Some(prev),
        }
    }

    pub fn obj(&mut self, n: u32, body: &str) {
        self.offsets.insert(n, self.data.len());
        self.pending.push(n);
        self.data
            .extend(format!("{n} 0 obj\n{body}\nendobj\n").as_bytes());
    }

    pub fn finish(&mut self, root: u32, size: u32, info: Option<u32>) {
        let start = self.data.len();
        let mut x = String::from("xref\n");
        if self.prev.is_none() {
            x += &format!("0 {size}\n0000000000 65535 f \n");
            for n in 1..size {
                x += &format!("{:010} 00000 n \n", self.offsets[&n]);
            }
        } else {
            self.pending.sort_unstable();
            self.pending.dedup();
            let mut runs: Vec<Vec<u32>> = Vec::new();
            for &n in &self.pending {
                match runs.last_mut() {
                    Some(r) if *r.last().unwrap() + 1 == n => r.push(n),
                    _ => runs.push(vec![n]),
                }
            }
            for r in runs {
                x += &format!("{} {}\n", r[0], r.len());
                for n in r {
                    x += &format!("{:010} 00000 n \n", self.offsets[&n]);
                }
            }
        }
        x += &format!("trailer\n<</Size {size}/Root {root} 0 R");
        if let Some(info) = info {
            x += &format!("/Info {info} 0 R");
        }
        if let Some(prev) = self.prev {
            x += &format!("/Prev {prev}");
        }
        x += &format!(">>\nstartxref\n{start}\n%%EOF\n");
        self.data.extend(x.as_bytes());
        self.pending.clear();
        self.prev = Some(start);
    }
}

pub(crate) fn placeholder(slot_key: &str) -> String {
    format!(
        "/ByteRange[0 {w} {w} {w}]/{slot_key}<{zeros}>",
        w = " ".repeat(WIDTH),
        zeros = "0".repeat(SLOT * 2)
    )
}

/// A fake CMS: a DER sequence of `len` content bytes.
pub(crate) fn fake_cms(len: usize) -> Vec<u8> {
    assert!((128..65536).contains(&len));
    let mut v = vec![0x30, 0x82, (len >> 8) as u8, len as u8];
    v.extend((0..len).map(|i| (i % 251) as u8 + 1));
    v
}

/// Writes the byte range of the placeholder after `start` and puts `blob` into its hex string.
/// Returns the gap.
pub(crate) fn sign_at(
    data: &mut Vec<u8>,
    start: usize,
    slot_key: &str,
    blob: &[u8],
) -> (usize, usize) {
    let marker = find(data, b"/ByteRange[0 ", start);
    let key = format!("/{slot_key}<");
    let hex_at = find(data, key.as_bytes(), marker) + key.len();
    let (a, b) = (hex_at - 1, hex_at + SLOT * 2 + 1);
    let c = data.len() - b;
    let text = format!("/ByteRange[0 {a:<WIDTH$} {b:<WIDTH$} {c:<WIDTH$}]");
    let old_len = text.len();
    data.splice(marker..marker + old_len, text.bytes());
    let hex: String = blob.iter().map(|x| format!("{x:02X}")).collect();
    let hex = format!("{hex:0<width$}", width = SLOT * 2);
    data.splice(hex_at..hex_at + SLOT * 2, hex.bytes());
    (a, b)
}

pub(crate) fn find(data: &[u8], needle: &[u8], from: usize) -> usize {
    from + data[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .unwrap_or_else(|| panic!("{:?} not found", String::from_utf8_lossy(needle)))
}

/// What the base file looks like.
#[derive(Clone)]
pub(crate) struct Opts {
    pub sub_filter: &'static str,
    /// `P` of a DocMDP reference (and `/Perms` in the catalog when `perms`).
    pub docmdp: Option<u8>,
    pub perms: bool,
    pub unsigned: bool,
}

impl Default for Opts {
    fn default() -> Self {
        Self {
            sub_filter: "adbe.pkcs7.detached",
            docmdp: None,
            perms: false,
            unsigned: false,
        }
    }
}

const PAGE: &str = "<</Type/Page/Parent 2 0 R/MediaBox[0 0 612 792]/Contents 4 0 R\
/Resources<</Font<</F1 5 0 R>>>>/Annots[ANNOTS]>>";

pub(crate) fn page(annots: &str) -> String {
    PAGE.replace("ANNOTS", annots)
}

/// A one page file: a signature field (signed unless `unsigned`) and a text field; Info as 10.
pub(crate) fn base(opts: &Opts) -> Vec<u8> {
    let mut b = Builder::new();
    let perms = if opts.perms {
        "/Perms<</DocMDP 8 0 R>>"
    } else {
        ""
    };
    b.obj(
        1,
        &format!("<</Type/Catalog/Pages 2 0 R/AcroForm 6 0 R{perms}>>"),
    );
    b.obj(2, "<</Type/Pages/Kids[3 0 R]/Count 1>>");
    b.obj(3, &page("7 0 R 9 0 R"));
    b.obj(
        4,
        "<</Length 25>>\nstream\nBT /F1 24 Tf 72 700 Td ET\nendstream",
    );
    b.obj(5, "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>");
    b.obj(6, "<</Fields[7 0 R 9 0 R]/SigFlags 3>>");
    let value = if opts.unsigned { "" } else { "/V 8 0 R" };
    b.obj(
        7,
        &format!(
            "<</Type/Annot/Subtype/Widget/FT/Sig/T(Sig1){value}/Rect[72 600 272 650]/P 3 0 R/F 132>>"
        ),
    );
    let reference = match opts.docmdp {
        Some(p) => format!(
            "/Reference[<</Type/SigRef/TransformMethod/DocMDP/TransformParams\
<</Type/TransformParams/P {p}/V/1.2>>>>]"
        ),
        None => String::new(),
    };
    b.obj(
        8,
        &format!(
            "<</Type/Sig/Filter/Adobe.PPKLite/SubFilter/{}{}{reference}\
/Name(Tester \\(not real\\))/Reason(Sample)/Location(Bratislava)/M(D:20261218120000+01'00')>>",
            opts.sub_filter,
            placeholder("Contents")
        ),
    );
    b.obj(
        9,
        "<</Type/Annot/Subtype/Widget/FT/Tx/T(name)/V(old)/Rect[72 500 272 550]/P 3 0 R>>",
    );
    b.obj(10, "<</Producer(Test)/ModDate(D:20261218120000+01'00')>>");
    b.finish(1, 11, Some(10));
    if !opts.unsigned {
        sign_at(&mut b.data, 0, "Contents", &fake_cms(300));
    }
    b.data
}

pub(crate) fn signed() -> Vec<u8> {
    base(&Opts::default())
}

fn scan_of(data: &[u8]) -> Scan {
    scan(data, None).expect("a readable file")
}

fn first(data: &[u8]) -> SigEntry {
    scan_of(data).entries.remove(0)
}

fn located(data: &[u8]) -> Located {
    match first(data).content {
        Content::Cms(l) => l,
        other => panic!("not a located signature: {other:?}"),
    }
}

// --- the structure of a normal signature ------------------------------------------------------

#[test]
fn a_signature_is_found_with_its_data_and_blob() {
    let data = signed();
    let s = scan_of(&data);
    assert_eq!(s.entries.len(), 2 - 1);
    let e = &s.entries[0];
    assert_eq!(e.field, "Sig1");
    assert_eq!(e.page, Some(0));
    assert_eq!(e.sub_filter, "adbe.pkcs7.detached");
    assert_eq!(e.reason.as_deref(), Some("Sample"));
    assert_eq!(e.location.as_deref(), Some("Bratislava"));
    assert_eq!(e.name.as_deref(), Some("Tester (not real)"));
    assert_eq!(e.date.as_deref(), Some("D:20261218120000+01'00'"));
    let Content::Cms(l) = &e.content else {
        panic!("{:?}", e.content)
    };
    assert_eq!(l.der, fake_cms(300));
    assert!(l.covers_whole_file);
    assert_eq!(l.bytes_after, 0);
    assert_eq!(l.covered.end, data.len());
    assert!(!s.encrypted && !s.damaged);
}

#[test]
fn an_unsigned_field_is_listed_as_not_signed() {
    let e = first(&base(&Opts {
        unsigned: true,
        ..Opts::default()
    }));
    assert_eq!(e.content, Content::Unsigned);
    assert_eq!(e.field, "Sig1");
}

#[test]
fn unknown_and_unsupported_sub_filters_are_listed_only() {
    for (sub, expected) in [
        (
            "adbe.x509.rsa_sha1",
            Unsupported::SubFilter("adbe.x509.rsa_sha1".into()),
        ),
        ("Whatever", Unsupported::SubFilter("Whatever".into())),
    ] {
        let e = first(&base(&Opts {
            sub_filter: sub,
            ..Opts::default()
        }));
        assert_eq!(e.content, Content::Unsupported(expected), "{sub}");
    }
    for sub in ["adbe.pkcs7.sha1", "ETSI.CAdES.detached"] {
        let e = first(&base(&Opts {
            sub_filter: sub,
            ..Opts::default()
        }));
        assert!(matches!(e.content, Content::Cms(_)), "{sub}");
    }
    let e = first(&base(&Opts {
        sub_filter: "ETSI.RFC3161",
        ..Opts::default()
    }));
    assert!(matches!(e.content, Content::TimeStamp(_)));
}

#[test]
fn docmdp_levels_are_read_from_the_reference_and_the_catalog() {
    for p in [1u8, 2, 3] {
        let data = base(&Opts {
            docmdp: Some(p),
            perms: true,
            ..Opts::default()
        });
        let s = scan_of(&data);
        assert_eq!(s.entries[0].docmdp, Some(p));
        assert!(s.entries[0].certifying);
        assert_eq!(s.doc_mdp, Some(p));
    }
    let plain = scan_of(&signed());
    assert_eq!(plain.entries[0].docmdp, None);
    assert!(!plain.entries[0].certifying);
    assert_eq!(plain.doc_mdp, None);
}

// --- ByteRange ---------------------------------------------------------------------------------

fn range(numbers: &[i64]) -> Object {
    Object::Array(numbers.iter().map(|n| Object::Integer(*n)).collect())
}

/// A file of 100 bytes with a hex string at 10..30 and the rest of the file after it.
fn small_file() -> Vec<u8> {
    let mut f = vec![b'x'; 100];
    f[10] = b'<';
    for b in &mut f[11..29] {
        *b = b'0';
    }
    f[11] = b'3';
    f[12] = b'0';
    f[13] = b'0';
    f[14] = b'2';
    f[15] = b'0';
    f[16] = b'1';
    f[17] = b'0';
    f[18] = b'1';
    f[29] = b'>';
    f
}

#[test]
fn a_well_formed_range_gives_the_blob() {
    let l = locate(&small_file(), &range(&[0, 10, 30, 70])).unwrap();
    assert_eq!(l.der, [0x30, 0x02, 0x01, 0x01]);
    assert!(l.covers_whole_file);
}

#[test]
fn a_byte_range_that_is_not_exactly_right_is_a_structure_problem() {
    let f = small_file();
    let bad = |r: Object| match locate(&f, &r) {
        Err(Locate::Structure(s)) => s,
        other => panic!("{other:?}"),
    };
    use Structure::*;
    assert_eq!(
        bad(range(&[0, 10, 30, -70])),
        ByteRangeMalformed,
        "negative"
    );
    assert_eq!(
        bad(range(&[0, -10, 30, 70])),
        ByteRangeMalformed,
        "negative start"
    );
    assert_eq!(bad(range(&[0, 30, 10, 70])), ByteRangeMalformed, "swapped");
    assert_eq!(
        bad(range(&[0, 10, 30, 71])),
        ByteRangeOutsideFile,
        "longer than the file"
    );
    assert_eq!(
        bad(range(&[0, 10, i64::MAX, i64::MAX])),
        ByteRangeOutsideFile,
        "overflow"
    );
    assert_eq!(
        bad(range(&[0, 10, 30])),
        ByteRangeMalformed,
        "three numbers"
    );
    assert_eq!(
        bad(range(&[0, 10, 30, 40, 70, 0])),
        ByteRangeMalformed,
        "six numbers"
    );
    assert_eq!(
        bad(range(&[1, 10, 30, 69])),
        ByteRangeMalformed,
        "does not start at 0"
    );
    assert_eq!(bad(Object::Real(1.0)), ByteRangeMalformed, "not an array");
    assert_eq!(
        bad(Object::Array(vec![
            Object::Integer(0),
            Object::Real(10.0),
            Object::Integer(30),
            Object::Integer(70)
        ])),
        ByteRangeMalformed,
        "a real number"
    );
    assert_eq!(
        bad(range(&[0, 0, 30, 70])),
        GapNotOneHexString,
        "the gap starts at 0"
    );
}

#[test]
fn the_gap_must_be_exactly_one_hex_string() {
    let bad = |f: &[u8], r: &[i64]| match locate(f, &range(r)) {
        Err(Locate::Structure(s)) => s,
        other => panic!("{other:?}"),
    };
    let f = small_file();
    // A gap with more than the hex string: it starts before or ends after it.
    assert_eq!(bad(&f, &[0, 9, 30, 70]), Structure::GapNotOneHexString);
    assert_eq!(bad(&f, &[0, 10, 31, 69]), Structure::GapNotOneHexString);
    assert_eq!(bad(&f, &[0, 10, 29, 71]), Structure::GapNotOneHexString);
    // Two hex strings.
    let mut two = small_file();
    two[20] = b'>';
    two[21] = b'<';
    assert_eq!(bad(&two, &[0, 10, 30, 70]), Structure::GapNotOneHexString);
    // A dictionary start inside.
    let mut dict = small_file();
    dict[20] = b'<';
    assert_eq!(bad(&dict, &[0, 10, 30, 70]), Structure::GapNotOneHexString);
    // A comment, a name or other bytes inside.
    let mut other = small_file();
    other[20] = b'%';
    assert_eq!(bad(&other, &[0, 10, 30, 70]), Structure::GapNotOneHexString);
    // An odd number of digits.
    let mut odd = small_file();
    odd[28] = b' ';
    odd[27] = b'0';
    odd[26] = b' ';
    odd[25] = b' ';
    odd[24] = b'1';
    assert_eq!(bad(&odd, &[0, 10, 30, 70]), Structure::GapNotOneHexString);
    // No string at all.
    assert_eq!(bad(&f, &[0, 40, 60, 40]), Structure::GapNotOneHexString);
}

#[test]
fn white_space_inside_the_hex_string_is_allowed() {
    let mut f = small_file();
    f[19] = b' ';
    f[20] = b'\n';
    let l = locate(&f, &range(&[0, 10, 30, 70])).unwrap();
    assert_eq!(l.der, [0x30, 0x02, 0x01, 0x01]);
}

#[test]
fn the_blob_is_trimmed_by_the_length_of_its_sequence() {
    // Garbage, a wrong tag, a length that does not fit, bytes after the sequence.
    let cases: [(&[u8], bool); 5] = [
        (b"AABBCC", true),                                   // not a sequence
        (&[0x31, 0x02, 0x01, 0x01], true),                   // a set
        (&[0x30, 0x09, 0x01, 0x01, 0x00, 0x00], true),       // does not fit
        (&[0x30, 0x02, 0x01, 0x01, 0x00, 0x00, 0x07], true), // junk after the padding
        (&[0x30, 0x02, 0x01, 0x01, 0x00, 0x00, 0x00], false),
    ];
    for (blob, bad) in cases {
        let mut f = vec![b'x'; 200];
        f[10] = b'<';
        let hex: String = blob.iter().map(|b| format!("{b:02X}")).collect();
        f[11..11 + hex.len()].copy_from_slice(hex.as_bytes());
        f[11 + hex.len()] = b'>';
        let gap_end = 12 + hex.len();
        let r = range(&[0, 10, gap_end as i64, (200 - gap_end) as i64]);
        let result = locate(&f, &r);
        assert_eq!(result.is_err(), bad, "{blob:02X?}: {result:?}");
        if bad {
            assert!(matches!(result, Err(Locate::Structure(Structure::BadBlob))));
        }
    }
}

#[test]
fn an_indefinite_length_is_reported_as_unsupported() {
    let mut f = vec![b'x'; 100];
    f[10..20].copy_from_slice(b"<30800000>");
    let r = range(&[0, 10, 20, 80]);
    assert!(matches!(locate(&f, &r), Err(Locate::Indefinite)));
}

#[test]
fn a_blob_longer_than_the_slot_with_long_form_lengths_is_read() {
    let mut f = vec![b'x'; 2000];
    let blob = fake_cms(300);
    let hex: String = blob.iter().map(|b| format!("{b:02X}")).collect();
    f[100] = b'<';
    f[101..101 + hex.len()].copy_from_slice(hex.as_bytes());
    f[101 + hex.len()] = b'>';
    let end = 102 + hex.len();
    let l = locate(&f, &range(&[0, 100, end as i64, (2000 - end) as i64])).unwrap();
    assert_eq!(l.der, blob);
}

#[test]
fn contents_that_differ_from_the_gap_are_a_structure_problem() {
    // The byte range points at a decoy hex string; /Contents holds something else.
    let mut b = Builder::new();
    b.obj(1, "<</Type/Catalog/Pages 2 0 R/AcroForm 6 0 R>>");
    b.obj(2, "<</Type/Pages/Kids[3 0 R]/Count 1>>");
    b.obj(3, &page("7 0 R"));
    b.obj(4, "<</Length 0>>\nstream\n\nendstream");
    b.obj(5, "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>");
    b.obj(6, "<</Fields[7 0 R]/SigFlags 3>>");
    b.obj(
        7,
        "<</Type/Annot/Subtype/Widget/FT/Sig/T(S)/V 8 0 R/Rect[0 0 1 1]/P 3 0 R>>",
    );
    let other: String = fake_cms(200).iter().map(|x| format!("{x:02X}")).collect();
    b.obj(
        8,
        &format!(
            "<</Type/Sig/SubFilter/adbe.pkcs7.detached/Contents<{other}>{}>>",
            placeholder("Decoy")
        ),
    );
    b.finish(1, 9, None);
    let mut data = b.data;
    sign_at(&mut data, 0, "Decoy", &fake_cms(300));
    assert_eq!(
        first(&data).content,
        Content::Invalid(Structure::ContentsDiffer)
    );
}

#[test]
fn a_range_that_does_not_reach_the_end_of_the_file_is_not_the_whole_file() {
    let mut data = signed();
    data.extend(b"\n");
    let l = located(&data);
    assert!(!l.covers_whole_file);
    assert_eq!(l.bytes_after, 1);
}

#[test]
fn a_signature_that_only_the_catalog_names_is_found() {
    // The certification has no field: the catalog's /Perms names it.
    let mut b = Builder::new();
    b.obj(1, "<</Type/Catalog/Pages 2 0 R/Perms<</DocMDP 8 0 R>>>>");
    b.obj(2, "<</Type/Pages/Kids[3 0 R]/Count 1>>");
    b.obj(3, &page(""));
    b.obj(4, "<</Length 0>>\nstream\n\nendstream");
    b.obj(5, "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>");
    b.obj(6, "<<>>");
    b.obj(7, "<<>>");
    b.obj(
        8,
        &format!(
            "<</Type/Sig/SubFilter/adbe.pkcs7.detached{}\
/Reference[<</TransformMethod/DocMDP/TransformParams<</P 1>>>>]>>",
            placeholder("Contents")
        ),
    );
    b.finish(1, 9, None);
    let mut data = b.data;
    sign_at(&mut data, 0, "Contents", &fake_cms(250));
    let s = scan_of(&data);
    assert_eq!(s.entries.len(), 1);
    assert_eq!(s.entries[0].origin, Origin::Perms);
    assert!(s.entries[0].certifying);
    assert_eq!(s.doc_mdp, Some(1));
}

#[test]
fn a_cycle_in_the_field_tree_ends() {
    let mut b = Builder::new();
    b.obj(1, "<</Type/Catalog/Pages 2 0 R/AcroForm 6 0 R>>");
    b.obj(2, "<</Type/Pages/Kids[3 0 R]/Count 1>>");
    b.obj(3, &page(""));
    b.obj(4, "<</Length 0>>\nstream\n\nendstream");
    b.obj(5, "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>");
    b.obj(6, "<</Fields[7 0 R]>>");
    b.obj(7, "<</T(a)/Kids[7 0 R 8 0 R]/FT/Sig>>");
    b.obj(8, "<</T(b)/Kids[7 0 R]>>");
    b.finish(1, 9, None);
    let s = scan_of(&b.data);
    assert!(s.entries.len() <= 2);
}

#[test]
fn pdf_dates_are_read() {
    assert_eq!(pdf_date_to_unix("D:19700101000000Z"), Some(0));
    assert_eq!(pdf_date_to_unix("D:19700101010000+01'00'"), Some(0));
    assert_eq!(pdf_date_to_unix("D:19691231230000-01'00'"), Some(0));
    assert_eq!(pdf_date_to_unix("D:20000101000000Z"), Some(946_684_800));
    assert_eq!(pdf_date_to_unix("D:2000"), Some(946_684_800));
    assert_eq!(pdf_date_to_unix("D:20001301000000Z"), None);
    assert_eq!(pdf_date_to_unix("nonsense"), None);
}

/// The comparison with everything it needs worked out here.
fn compare(prefix: &Document, full: &Document, lock: &Restriction) -> Changes {
    let (p, f) = (Usage::of(prefix), Usage::of(full));
    let signed = Side {
        doc: prefix,
        usage: &p,
    };
    let full = Side {
        doc: full,
        usage: &f,
    };
    signature_diff::compare(signed, full, lock)
}

// --- what changed after signing ------------------------------------------------------------------

/// The changes between the revision of the first signature and the whole file.
pub(crate) fn changes_after(data: &[u8]) -> Changes {
    let l = located(data);
    let prefix = load(&data[..l.covered.end], None).unwrap();
    let full = load(data, None).unwrap();
    compare(&prefix.doc, &full.doc, &Restriction::default())
}

pub(crate) fn revise(base: &[u8], f: impl FnOnce(&mut Builder)) -> Vec<u8> {
    let mut b = Builder::resume(base.to_vec());
    f(&mut b);
    b.data
}

fn kinds(c: &Changes) -> Vec<ChangeKind> {
    c.kinds().collect()
}

const TEXT_ANNOT: &str =
    "<</Type/Annot/Subtype/Text/Rect[10 10 30 30]/Contents(Note)/P 3 0 R/AP<</N 12 0 R>>>>";
const FORM_XOBJECT: &str =
    "<</Type/XObject/Subtype/Form/BBox[0 0 20 20]/Length 0>>\nstream\n\nendstream";

pub(crate) fn with_comment(base: &[u8]) -> Vec<u8> {
    revise(base, |b| {
        b.obj(3, &page("7 0 R 9 0 R 11 0 R"));
        b.obj(11, TEXT_ANNOT);
        b.obj(12, FORM_XOBJECT);
        b.finish(1, 13, Some(10));
    })
}

#[test]
fn nothing_after_the_signature_is_no_change() {
    let c = changes_after(&signed());
    assert!(c.is_empty());
}

#[test]
fn a_comment_added_later_is_a_comment() {
    let c = changes_after(&with_comment(&signed()));
    assert_eq!(kinds(&c), [ChangeKind::Comment]);
    assert!(c.others.is_empty());
}

#[test]
fn a_comment_that_runs_an_action_is_not_a_comment() {
    let data = revise(&signed(), |b| {
        b.obj(3, &page("7 0 R 9 0 R 11 0 R"));
        b.obj(
            11,
            "<</Type/Annot/Subtype/Text/Rect[0 0 1 1]/A<</S/JavaScript/JS(app.alert\\(1\\))>>>>",
        );
        b.finish(1, 12, Some(10));
    });
    assert!(kinds(&changes_after(&data)).contains(&ChangeKind::Other));
}

#[test]
fn a_link_added_later_is_not_a_comment() {
    let data = revise(&signed(), |b| {
        b.obj(3, &page("7 0 R 9 0 R 11 0 R"));
        b.obj(
            11,
            "<</Type/Annot/Subtype/Link/Rect[0 0 1 1]/Border[0 0 0]>>",
        );
        b.finish(1, 12, Some(10));
    });
    assert_eq!(kinds(&changes_after(&data)), [ChangeKind::Other]);
}

#[test]
fn a_filled_in_form_field_is_form_filling() {
    let data = revise(&signed(), |b| {
        b.obj(
            9,
            "<</Type/Annot/Subtype/Widget/FT/Tx/T(name)/V(new value)/Rect[72 500 272 550]/P 3 0 R>>",
        );
        b.finish(1, 11, Some(10));
    });
    assert_eq!(kinds(&changes_after(&data)), [ChangeKind::FormFill]);
}

#[test]
fn changing_the_flags_of_a_field_is_not_form_filling() {
    let data = revise(&signed(), |b| {
        b.obj(
            9,
            "<</Type/Annot/Subtype/Widget/FT/Tx/T(name)/V(old)/Ff 1/Rect[72 500 272 550]/P 3 0 R>>",
        );
        b.finish(1, 11, Some(10));
    });
    assert_eq!(kinds(&changes_after(&data)), [ChangeKind::Other]);
}

#[test]
fn changed_page_content_is_other() {
    let data = revise(&signed(), |b| {
        b.obj(
            4,
            "<</Length 35>>\nstream\nBT /F1 24 Tf 72 700 Td (Fake) Tj ET\nendstream",
        );
        b.finish(1, 11, Some(10));
    });
    assert_eq!(kinds(&changes_after(&data)), [ChangeKind::Other]);
}

#[test]
fn a_changed_page_or_catalog_is_other() {
    let moved = revise(&signed(), |b| {
        b.obj(
            3,
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 100]/Contents 4 0 R\
/Resources<</Font<</F1 5 0 R>>>>/Annots[7 0 R 9 0 R]>>",
        );
        b.finish(1, 11, Some(10));
    });
    assert_eq!(kinds(&changes_after(&moved)), [ChangeKind::Other]);
    let catalog = revise(&signed(), |b| {
        b.obj(
            1,
            "<</Type/Catalog/Pages 2 0 R/AcroForm 6 0 R/OpenAction<</S/JavaScript/JS(1)>>>>",
        );
        b.finish(1, 11, Some(10));
    });
    assert_eq!(kinds(&changes_after(&catalog)), [ChangeKind::Other]);
}

/// A second save leaves such objects behind (#212). The trailer counts as pointing to it.
#[test]
fn a_new_object_that_nothing_points_to_is_no_change() {
    let hidden = |info: u32| {
        revise(&signed(), |b| {
            b.obj(11, "<</Hidden true>>");
            b.finish(1, 12, Some(info));
        })
    };
    assert!(changes_after(&hidden(10)).is_empty());
    assert_eq!(kinds(&changes_after(&hidden(11))), [ChangeKind::Other]);
}

#[test]
fn a_removed_object_is_other() {
    // The update leaves the object out of the table by not rewriting it and freeing it: lopdf
    // sees the object missing when the table says so; here an object is simply dropped.
    let mut data = signed();
    let l = located(&data);
    let full = load(&data, None).unwrap();
    let mut shrunk = full.doc.clone();
    shrunk.objects.remove(&(5, 0));
    let prefix = load(&data[..l.covered.end], None).unwrap();
    let c = compare(&prefix.doc, &shrunk, &Restriction::default());
    assert_eq!(kinds(&c), [ChangeKind::Other]);
    data.clear();
}

#[test]
fn a_second_signature_is_a_signature() {
    let data = revise(&signed(), |b| {
        b.obj(3, &page("7 0 R 9 0 R 12 0 R"));
        b.obj(6, "<</Fields[7 0 R 9 0 R 12 0 R]/SigFlags 3>>");
        b.obj(
            12,
            "<</Type/Annot/Subtype/Widget/FT/Sig/T(Sig2)/V 13 0 R/Rect[300 600 500 650]/P 3 0 R/F 132>>",
        );
        b.obj(
            13,
            "<</Type/Sig/SubFilter/adbe.pkcs7.detached/Contents<3000>>>",
        );
        b.finish(1, 14, Some(10));
    });
    let c = changes_after(&data);
    assert_eq!(kinds(&c), [ChangeKind::Signature]);
}

#[test]
fn a_document_time_stamp_is_a_time_stamp() {
    let data = revise(&signed(), |b| {
        b.obj(3, &page("7 0 R 9 0 R 12 0 R"));
        b.obj(6, "<</Fields[7 0 R 9 0 R 12 0 R]/SigFlags 3>>");
        b.obj(
            12,
            "<</Type/Annot/Subtype/Widget/FT/Sig/T(TS)/V 13 0 R/Rect[0 0 0 0]/P 3 0 R/F 132>>",
        );
        b.obj(
            13,
            "<</Type/DocTimeStamp/SubFilter/ETSI.RFC3161/Contents<3000>>>",
        );
        b.finish(1, 14, Some(10));
    });
    assert_eq!(kinds(&changes_after(&data)), [ChangeKind::TimeStamp]);
}

#[test]
fn signing_an_empty_signature_field_is_a_signature() {
    let unsigned = base(&Opts {
        unsigned: true,
        ..Opts::default()
    });
    // The first signature of this file is a different one: add a field, sign it later.
    let first = revise(&unsigned, |b| {
        b.obj(3, &page("7 0 R 9 0 R"));
        b.finish(1, 11, Some(10));
    });
    let _ = first;
    // The empty field 7 gets its value after the text field was signed...
    let data = revise(&unsigned, |b| {
        b.obj(
            7,
            "<</Type/Annot/Subtype/Widget/FT/Sig/T(Sig1)/V 11 0 R/Rect[72 600 272 650]/P 3 0 R/F 132>>",
        );
        b.obj(
            11,
            "<</Type/Sig/SubFilter/adbe.pkcs7.detached/Contents<3000>>>",
        );
        b.finish(1, 12, Some(10));
    });
    let prefix = load(&unsigned, None).unwrap();
    let full = load(&data, None).unwrap();
    assert_eq!(
        kinds(&compare(&prefix.doc, &full.doc, &Restriction::default())),
        [ChangeKind::Signature]
    );
}

#[test]
fn a_signed_field_that_is_changed_is_other() {
    let data = revise(&signed(), |b| {
        b.obj(
            7,
            "<</Type/Annot/Subtype/Widget/FT/Sig/T(Sig1)/V 8 0 R/Rect[0 0 600 800]/P 3 0 R/F 132/AP<</N 12 0 R>>>>",
        );
        b.obj(12, FORM_XOBJECT);
        b.finish(1, 13, Some(10));
    });
    assert!(kinds(&changes_after(&data)).contains(&ChangeKind::Other));
}

#[test]
fn a_new_form_field_is_other() {
    let data = revise(&signed(), |b| {
        b.obj(3, &page("7 0 R 9 0 R 12 0 R"));
        b.obj(6, "<</Fields[7 0 R 9 0 R 12 0 R]/SigFlags 3>>");
        b.obj(
            12,
            "<</Type/Annot/Subtype/Widget/FT/Tx/T(extra)/V(x)/Rect[0 0 1 1]/P 3 0 R>>",
        );
        b.finish(1, 13, Some(10));
    });
    assert_eq!(kinds(&changes_after(&data)), [ChangeKind::Other]);
}

#[test]
fn validation_data_is_dss() {
    let data = revise(&signed(), |b| {
        b.obj(1, "<</Type/Catalog/Pages 2 0 R/AcroForm 6 0 R/DSS 11 0 R>>");
        b.obj(11, "<</Certs[12 0 R]>>");
        b.obj(12, "<</Length 3>>\nstream\nabc\nendstream");
        b.finish(1, 13, Some(10));
    });
    assert_eq!(kinds(&changes_after(&data)), [ChangeKind::Dss]);
}

#[test]
fn the_modification_date_is_metadata_but_other_info_is_not() {
    let date = revise(&signed(), |b| {
        b.obj(10, "<</Producer(Test)/ModDate(D:20270101120000+01'00')>>");
        b.finish(1, 11, Some(10));
    });
    assert_eq!(kinds(&changes_after(&date)), [ChangeKind::Metadata]);
    let title = revise(&signed(), |b| {
        b.obj(
            10,
            "<</Producer(Test)/Title(Fake)/ModDate(D:20261218120000+01'00')>>",
        );
        b.finish(1, 11, Some(10));
    });
    assert_eq!(kinds(&changes_after(&title)), [ChangeKind::Other]);
}

#[test]
fn what_each_docmdp_level_allows() {
    use ChangeKind::*;
    // (kind, no DocMDP, P=1, P=2, P=3)
    let table = [
        (Signature, true, false, true, true),
        (TimeStamp, true, true, true, true),
        (Dss, true, true, true, true),
        (FormFill, true, false, true, true),
        (Comment, true, false, false, true),
        (Metadata, true, false, true, true),
        (Other, false, false, false, false),
        (LockedField, false, false, false, false),
    ];
    for (kind, none, p1, p2, p3) in table {
        assert_eq!(allowed(kind, None), none, "{kind:?} without DocMDP");
        assert_eq!(allowed(kind, Some(1)), p1, "{kind:?} P=1");
        assert_eq!(allowed(kind, Some(2)), p2, "{kind:?} P=2");
        assert_eq!(allowed(kind, Some(3)), p3, "{kind:?} P=3");
    }
    let comment = changes_after(&with_comment(&signed()));
    assert!(comment.all_allowed(None) && comment.all_allowed(Some(3)));
    assert!(!comment.all_allowed(Some(1)) && !comment.all_allowed(Some(2)));
}

#[test]
fn a_changed_object_cannot_hide_as_a_cross_reference_stream() {
    // Cross-reference and object streams of a new revision are structure; an old object that
    // becomes one is a change.
    let data = revise(&signed(), |b| {
        b.obj(
            4,
            "<</Type/XRef/Length 15>>\nstream\nBT (Fake) Tj ET\nendstream",
        );
        b.finish(1, 11, Some(10));
    });
    assert_eq!(kinds(&changes_after(&data)), [ChangeKind::Other]);
}
