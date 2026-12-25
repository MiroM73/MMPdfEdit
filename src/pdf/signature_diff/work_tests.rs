//! Files made to be slow (#215): what they cost is counted, and refused before it takes long.

use std::time::Instant;

use super::ChangeKind::*;
use super::relaxed_tests::replaced;
use super::review_tests::{GROWN, last_start, tagged};
use super::review2_tests::Encrypted;
use super::tests::*;
use super::work::Work;
use super::work::tests::with_limit;
use super::{LIST_COMPARISONS, Side, Usage, compare};
use crate::pdf::field_lock::Restriction;
use crate::pdf::signature::load;
use crate::pdf::signature::tests::{fake_cms, page, revise, sign_at, signed};
use crate::pdf::signature_raw::look_for_gaps;
use crate::sigverify::{Later, Note, verify_bytes};

const LIST: &str = "7 0 R 9 0 R";

pub(super) fn zip(data: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    z.write_all(data).unwrap();
    z.finish().unwrap()
}
/// `saves` small saves on top of one packed table with many free entries.
pub(super) fn many_entries(rows: usize, saves: u32) -> Vec<u8> {
    let mut data = signed();
    let prev = last_start(&data);
    let at = data.len();
    // 200000.. are free, and one row for itself
    let id = 199_999u32;
    let mut raw = vec![1u8];
    raw.extend((at as u32).to_be_bytes());
    raw.push(0);
    raw.extend(std::iter::repeat_n(0u8, rows * 6));
    let z = zip(&raw);
    data.extend(format!("{id} 0 obj\n<</Type/XRef/W[1 4 1]/Index[{id} {}]/Size {}/Root 1 0 R/Info 10 0 R/Prev {prev}/Filter/FlateDecode/Length {}>>\nstream\n", rows + 1, id as usize + rows + 1, z.len()).bytes());
    data.extend(&z);
    data.extend(format!("\nendstream\nendobj\nstartxref\n{at}\n%%EOF\n").bytes());
    saved_again(data, saves, id + rows as u32 + 1, "")
}

/// Fills the field in again and again, each time with a new look.
fn saved_again(mut data: Vec<u8>, saves: u32, size: u32, look: &str) -> Vec<u8> {
    for i in 0..saves {
        let number = 1000 + i;
        let value = field(&format!("/V(v{i})/AP<</N {number} 0 R{look}>>"));
        data = revise(&data, |b| {
            b.obj(9, &value);
            b.obj(number, FORM);
            b.finish(1, size, Some(10));
        });
    }
    data
}

/// A few KB: every save has the table with all these rows.
#[test]
fn rows_of_a_table_many_revisions_share_are_counted() {
    let (few, many) = (many_entries(10, 20), many_entries(20_000, 20));
    with_limit(1_000_000, || {
        allowed_as(&few, &[FormFill]);
        not_examined(&many);
    });
    allowed_as(&many, &[FormFill]);
}

/// `saves` small saves of a file with an object stream of `count` lists of zeros.
fn many_unpacked(count: usize, saves: u32) -> Vec<u8> {
    let mut data = signed();
    let prev = last_start(&data);
    let list = "61 0 ";
    let zeros = format!("{list}[{}]", "0 ".repeat(count));
    let place = data.len();
    let packed = zip(zeros.as_bytes());
    let entries = format!("/N 1/First {}/Filter/FlateDecode", list.len());
    data.extend(
        format!(
            "80 0 obj\n<</Type/ObjStm{entries}/Length {}>>\nstream\n",
            packed.len()
        )
        .bytes(),
    );
    data.extend(&packed);
    data.extend(b"\nendstream\nendobj\n");
    let at = data.len();
    let mut rows = vec![2, 0, 0, 0, 80, 0];
    for place in [place, at] {
        rows.push(1);
        rows.extend((place as u32).to_be_bytes());
        rows.push(0);
    }
    let head = format!(
        "/Type/XRef/W[1 4 1]/Index[61 1 80 2]/Size 200/Root 1 0 R/Info 10 0 R/Prev {prev}/Length 18"
    );
    data.extend(format!("81 0 obj\n<<{head}>>\nstream\n").bytes());
    data.extend(rows);
    data.extend(format!("\nendstream\nendobj\nstartxref\n{at}\n%%EOF\n").bytes());
    saved_again(data, saves, 5000, "/D 61 0 R")
}

#[test]
fn what_an_object_stream_unpacks_to_is_counted() {
    let (few, many) = (many_unpacked(10, 20), many_unpacked(50_000, 20));
    assert!(many.len() < few.len() + 300);
    with_limit(1_000_000, || {
        allowed_as(&few, &[FormFill]);
        not_examined(&many);
    });
    allowed_as(&many, &[FormFill]);
}

/// One revision that is too large by itself is refused before it is read: nothing is free.
#[test]
fn the_first_revision_is_paid_too() {
    let (many, wide) = (many_entries(200_000, 1), many_unpacked(200_000, 1));
    with_limit(150_000, || {
        not_examined(&many);
        not_examined(&wide);
        allowed_as(&many_entries(10, 1), &[FormFill]);
    });
}

/// A tagged file with `n` nodes of the parent tree that name the same list of `n` keys.
fn shared_keys(n: u32) -> Vec<u8> {
    let nums: String = (0..n).map(|i| format!("{i} 0 ")).collect();
    let kids: String = (0..n).map(|i| format!("{} 0 R ", 100 + i)).collect();
    let (nums, kids) = (format!("[{nums}]"), format!("<</Kids[{kids}]>>"));
    let mut objects: Vec<(u32, &str)> = vec![(22, &kids), (50, &nums)];
    objects.extend((0..n).map(|i| (100 + i, "<</Nums 50 0 R>>")));
    later(&tagged(3, &objects), &GROWN[1..2])
}

/// Read once for each node it would take the square of the size. Nothing else is wrong with the file.
#[test]
fn a_list_two_nodes_of_the_parent_tree_share_refuses() {
    let list = page("7 0 R 9 0 R 31 0 R").replace("/Type/Page", "/Type/Page/StructParents 0");
    let comment = note("/StructParent 1/Contents(a)");
    let grown = "<</Nums[0[23 0 R]1 32 0 R]>>";
    let update = |second: &str| {
        let base = tagged(
            3,
            &[
                (22, "<</Kids[24 0 R 25 0 R 26 0 R]>>"),
                (24, "<</Nums[0[23 0 R]]>>"),
                (25, "<</Nums 27 0 R>>"),
                (26, second),
                (27, "[0[23 0 R]]"),
                (28, "[0[23 0 R]]"),
            ],
        );
        let mut objects = vec![(3, &*list), (31, &*comment), (24, grown)];
        objects.extend(GROWN.iter().filter(|o| o.0 != 22));
        later(&base, &objects)
    };
    allowed_as(&update("<</Nums 28 0 R>>"), &[Comment]);
    refused(&update("<</Nums 27 0 R>>"));
}

/// `count` further signatures.
pub(super) fn signed_often(mut data: Vec<u8>, count: u32, size: u32) -> Vec<u8> {
    let (slot, space) = ("0".repeat(1200), " ".repeat(10));
    let mut fields = String::from(LIST);
    for i in 0..count {
        let (number, value) = (4000 + 2 * i, 4001 + 2 * i);
        fields += &format!(" {number} 0 R");
        let start = data.len();
        data = revise(&data, |b| {
            b.obj(6, &format!("<</Fields[{fields}]/SigFlags 3>>"));
            b.obj(number, &format!("<</FT/Sig/T(S{i})/V {value} 0 R>>"));
            b.obj(
                value,
                &format!(
                    "<</Type/Sig/Filter/Adobe.PPKLite/SubFilter/adbe.pkcs7.detached\
                     /ByteRange[0 {space} {space} {space}]/Contents<{slot}>>>"
                ),
            );
            b.finish(1, size, Some(10));
        });
        sign_at(&mut data, start, "Contents", &fake_cms(300));
    }
    data
}

/// The revisions of the signatures and those between them are paid from one purse.
#[test]
fn signatures_that_share_a_large_table_are_counted() {
    let states = |rows: usize, limit: usize| {
        let data = saved_again(many_entries(rows, 0), 5, 300_000, "");
        let data = signed_often(data, 10, 300_000);
        let checked = with_limit(limit, || verify_bytes(&data, None)).unwrap();
        let open = checked
            .signatures
            .iter()
            .filter(|s| s.later == Later::NotExamined);
        (checked.signatures.len(), open.count())
    };
    assert_eq!(states(10, 1_000_000), (11, 0));
    let (all, open) = states(50_000, 1_000_000);
    assert!(all == 11 && open >= 5, "{open}");
}

/// Gaps that look like signatures of usage rights: only the first ones are looked at.
#[test]
fn only_so_many_gaps_are_looked_at() {
    // (An empty sequence of 128 bytes.)
    let hex = format!("<30820080{}>", "01".repeat(128));
    let gap = |data: &mut Vec<u8>, method: &str| {
        let start = data.len() + 60;
        let end = start + hex.len();
        let head = format!("{method}/ByteRange[0 {start} {end} 99]");
        data.extend(format!("{head:<60}{hex}").bytes());
    };
    let made = |rights: usize| {
        let mut data = b"%PDF-1.7\n".to_vec();
        gap(&mut data, "");
        for i in 0..rights {
            gap(
                &mut data,
                if i % 100 == 0 {
                    "/TransformMethod/UR3"
                } else {
                    ""
                },
            );
        }
        data.extend([b' '; 200]);
        data
    };
    for (gaps, looked_at) in [(10, 11), (999, 1000), (1500, 1000)] {
        let (found, seen) = look_for_gaps(&made(gaps));
        assert_eq!(seen, looked_at);
        assert!(found.len() < seen);
    }
}

/// Object streams lopdf unpacks from `packed`, `count` of them.
fn odd_streams(count: u32, filter: &str, packed: &[u8]) -> Vec<u8> {
    odd_streams_after(signed(), filter, &vec![packed; count as usize])
}

fn odd_streams_after(mut data: Vec<u8>, filter: &str, streams: &[&[u8]]) -> Vec<u8> {
    let prev = last_start(&data);
    let mut rows: Vec<(u32, [u8; 6])> = Vec::new();
    let row = |kind: u8, a: u32| {
        let a = a.to_be_bytes();
        [kind, a[0], a[1], a[2], a[3], 0]
    };
    for (n, packed) in (0..).zip(streams) {
        let (member, container) = (200 + n, 1000 + n);
        rows.push((container, row(1, data.len() as u32)));
        rows.push((member, row(2, container)));
        let head = format!(
            "/Type/ObjStm/N 1/First 5/Filter{filter}/Length {}",
            packed.len()
        );
        data.extend(format!("{container} 0 obj\n<<{head}>>\nstream\n").bytes());
        data.extend(*packed);
        data.extend(b"\nendstream\nendobj\n");
    }
    let at = data.len();
    rows.push((1999, row(1, at as u32)));
    rows.sort_unstable();
    let index: String = rows.iter().map(|r| format!("{} 1 ", r.0)).collect();
    let head = format!(
        "/Type/XRef/W[1 4 1]/Index[{index}]/Size 2000/Root 1 0 R/Info 10 0 R/Prev {prev}/Length {}",
        rows.len() * 6
    );
    data.extend(format!("1999 0 obj\n<<{head}>>\nstream\n").bytes());
    data.extend(rows.iter().flat_map(|r| r.1));
    data.extend(format!("\nendstream\nendobj\nstartxref\n{at}\n%%EOF\n").bytes());
    data
}

/// `size` blanks, packed twice.
fn packed_twice(count: u32, size: usize, signatures: u32) -> Vec<u8> {
    let packed = zip(&zip(format!("200 0 1{}", " ".repeat(size))[..].as_bytes()));
    let data = odd_streams(count, "[/FlateDecode/FlateDecode]", &packed);
    signed_often(data, signatures, 6000)
}

/// Such a stream proves nothing, so the revision with it is not read at all.
#[test]
fn an_object_stream_packed_twice_is_not_read() {
    let data = packed_twice(1, 10, 1);
    let mut work = Work::default();
    let first = find_end(&data, 0);
    assert!(work.before_reading(&data[..first]).is_ok());
    let left = work.left();
    for _ in 0..3 {
        assert!(work.before_reading(&data).is_err());
    }
    // (The bytes and the rows only: it is not unpacked again to find that out.)
    assert!(left - work.left() < 1000);
    not_examined(&data);
}

/// Written so oddly that nobody can tell before it is read: from the second time on it is paid.
#[test]
fn an_object_stream_nobody_knows_is_paid_after_the_first_time() {
    // (A key twice; lopdf takes the last one.)
    let packed = zip(format!("200 0 [{}]", "0 ".repeat(50_000)).as_bytes());
    let data = odd_streams(1, "/FlateDecode/Filter/FlateDecode", &packed);
    let doc = load(&data, None).unwrap().doc;
    assert!(
        doc.objects.contains_key(&(200, 0)),
        "lopdf does not read it"
    );
    let mut work = Work::default();
    let mut price = || {
        let before = work.left();
        let paid = work.before_reading(&data).unwrap();
        let between = work.left();
        work.was_read(&paid, &data, &doc).unwrap();
        (before - between, before - work.left())
    };
    let (first, second) = (price(), price());
    assert!(first.0 < 1000 && first.1 > 50_000, "{first:?}");
    assert!(second.0 > 50_000, "{second:?}");
}

/// A revision that cannot be read may have been unpacked for nothing, for every signature again.
#[test]
fn a_revision_that_cannot_be_read_is_not_free() {
    let price = |filter: &str| {
        let e = Encrypted::new("secret");
        let base = later(&signed(), &[(12, &e.handler)]);
        let data = odd_streams_after(base, filter, &[&zip(b"200 0 1")]);
        let end = "/Root 1 0 R/Info 10 0 R/Prev";
        let locked = e.trailer.clone() + "/Prev";
        let data = replaced(&data, end, locked.as_bytes());
        let mut work = Work::default();
        let before = work.left();
        let read = work.load(&data, None).unwrap();
        assert!(read.is_err() || read.is_ok_and(|(l, _)| l.doc.is_encrypted()));
        let price = before - work.left();
        let read = work.load(&data, Some("secret")).unwrap();
        assert!(read.unwrap().0.doc.encryption_state.is_some());
        price
    };
    assert!(price("/FlateDecode/Filter/FlateDecode") > 1_000_000);
    assert!(price("/FlateDecode") < 1000);
}

/// How much was unpacked before it went wrong is not known, so nothing like it is read again: neither the
/// same streams nor others.
#[test]
fn after_a_revision_that_went_wrong_no_other_is_guessed() {
    let twice = "/FlateDecode/Filter/FlateDecode";
    // (lopdf gives up at 256 MB.)
    let large = zip(&[&b"200 0 1"[..], &vec![b' '; 257 << 20]].concat());
    let large = odd_streams(1, twice, &large);
    let odd = odd_streams(2, twice, &zip(b"200 0 1"));
    let mut no_header = signed();
    no_header[0] = b' ';
    assert!(Work::default().load(&odd, None).unwrap().is_ok());
    for wrong in [&large, &no_header] {
        let mut work = Work::default();
        assert!(work.load(wrong, None).unwrap().is_err());
        for next in [&large, &odd, &no_header] {
            assert!(work.load(next, None).is_err());
        }
        // What its table tells the price of is read.
        assert!(work.load(&signed(), None).unwrap().is_ok());
    }
}

/// The end of the first revision after `from`.
fn find_end(data: &[u8], from: usize) -> usize {
    let word = b"%%EOF\n";
    let at = data[from..].windows(word.len()).position(|w| w == word);
    from + at.unwrap() + word.len()
}

/// `pages` pages that name one list with an entry of `values` values, and then another one like it.
fn shared_entry(values: usize, pages: u32, more: &str) -> Vec<u8> {
    let big = format!(
        "[<</Type/Annot/Subtype/Link/Rect[0 0 1 1]/X[{}]>>]",
        "0 ".repeat(values)
    );
    let kids: String = (0..pages).map(|i| format!("{} 0 R ", 100 + i)).collect();
    let one = |id: u32| format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 9 9]/Annots {id} 0 R>>");
    let tree = format!("<</Type/Pages/Kids[3 0 R {kids}]/Count {}>>", pages + 1);
    let (before, now) = (
        one(50),
        one(1000).replace("/Annots", &format!("{more}/Annots")),
    );
    let mut objects: Vec<(u32, &str)> = vec![(2, &tree), (50, &big)];
    objects.extend((0..pages).map(|i| (100 + i, before.as_str())));
    let base = prepared(&objects);
    let mut update: Vec<(u32, &str)> = vec![(1000, &big)];
    update.extend((0..pages).map(|i| (100 + i, now.as_str())));
    later(&base, &update)
}

/// The answer of a pair of lists is kept: one comparison for all pages.
#[test]
fn a_list_many_pages_share_is_compared_once() {
    let judged = |pages: u32, more: &str| {
        let data = shared_entry(10, pages, more);
        let end = find_end(&data, 0);
        let (p, f) = (
            load(&data[..end], None).unwrap(),
            load(&data, None).unwrap(),
        );
        let (pu, fu) = (Usage::of(&p.doc), Usage::of(&f.doc));
        LIST_COMPARISONS.set(0);
        let side = |doc, usage| Side { doc, usage };
        let changes = compare(
            side(&p.doc, &pu),
            side(&f.doc, &fu),
            &Restriction::default(),
        );
        assert_eq!(changes.is_empty(), more.is_empty(), "{changes:?}");
        LIST_COMPARISONS.get()
    };
    assert_eq!((judged(1, ""), judged(30, "")), (1, 1));
    // (Whether comments came or went is asked for each page with another order.)
    let order = "/Tabs/S";
    assert_eq!((judged(1, order), judged(30, order)), (2, 2));
}

/// The bound is a warning of its own, not a reason among others.
#[test]
fn an_empty_purse_says_so() {
    let data = many_entries(10, 3);
    let r = with_limit(50, || report(&data));
    assert_eq!(r.later, Later::NotExamined);
    assert!(r.notes.contains(&Note::TooMuchWork), "{:?}", r.notes);
}

/// A signed revision with object streams nobody knows the price of, all but the last of them with this
/// content. The last one is larger than lopdf unpacks. Later nothing uses them, so the file itself opens at
/// once.
fn unreadable_revision(count: usize, content: &str) -> Vec<u8> {
    let many = zip(format!("200 0 {content}").as_bytes());
    let mut streams = vec![&many[..]; count];
    let large = zip(&vec![b' '; 257 << 20]);
    streams.push(&large);
    let data = odd_streams_after(signed(), "/FlateDecode/Filter/FlateDecode", &streams);
    let data = signed_often(data, 1, 6000);
    let numbers = (0..=count as u32).flat_map(|n| [200 + n, 1000 + n]);
    let gone: Vec<(u32, &str)> = numbers.map(|n| (n, "null")).collect();
    revise(&data, |b| {
        for (number, body) in &gone {
            b.obj(*number, body);
        }
        b.finish(1, 6000, Some(10));
    })
}

/// Five lists of two million values in a few KB: lopdf would ask for more than a GB (#240). Later nothing uses
/// them, so only the signed revision is not read.
#[test]
fn a_revision_that_would_take_too_much_memory_is_not_examined() {
    let revision = |count: usize| {
        let content = format!("[{}]", "0 ".repeat(count));
        let many = zip(format!("200 0 {content}").as_bytes());
        let data = odd_streams_after(signed(), "/FlateDecode/Filter/FlateDecode", &[&many[..]; 5]);
        let data = signed_often(data, 1, 6000);
        revise(&data, |b| {
            for n in 0..5 {
                b.obj(200 + n, "null");
                b.obj(1000 + n, "null");
            }
            b.finish(1, 6000, Some(10));
        })
    };
    let data = revision(2_000_000);
    assert!(data.len() < 100_000, "{}", data.len());
    let end = find_end(&data, find_end(&data, 0));
    let why = match load(&data[..end], None) {
        Err(e) => format!("{e:?}"),
        Ok(_) => "it was read".into(),
    };
    assert!(why.contains("hold too many values"), "{why}");
    let last = |data: &[u8]| verify_bytes(data, None).unwrap().signatures.pop();
    assert_eq!(last(&data).unwrap().later, Later::NotExamined);
    assert!(load(&revision(10), None).is_ok());
}

/// Measures revisions that cannot be read (run with `--release --ignored --nocapture`).
#[test]
#[ignore = "a measurement"]
fn time_of_unreadable_revisions() {
    let blanks = format!("1{}", " ".repeat(250_000_000));
    let zeros = |count: usize| format!("[{}]", "0 ".repeat(count));
    for (name, data) in [
        ("1 x blanks", unreadable_revision(1, &blanks)),
        ("8 x blanks", unreadable_revision(8, &blanks)),
        ("40 x blanks", unreadable_revision(40, &blanks)),
        (
            "1 x 25000000 zeros",
            unreadable_revision(1, &zeros(25_000_000)),
        ),
        (
            "1 x 40000000 zeros",
            unreadable_revision(1, &zeros(40_000_000)),
        ),
        (
            "20 x 2000000 zeros",
            unreadable_revision(20, &zeros(2_000_000)),
        ),
    ] {
        let start = Instant::now();
        let whole = load(&data, None).is_ok();
        let opened = start.elapsed();
        let start = Instant::now();
        let checked = verify_bytes(&data, None).unwrap().signatures;
        let states: Vec<Later> = checked.iter().map(|s| s.later).collect();
        println!(
            "{name}, {} bytes: opened {whole} in {opened:?}, checked in {:?}, {states:?}",
            data.len(),
            start.elapsed(),
        );
    }
}

/// Measures the slow files (run with `--release --ignored --nocapture`).
#[test]
#[ignore = "a measurement"]
fn time_of_slow_files() {
    let rows = signed_often(many_entries(1_000_000, 20), 60, 1_300_000);
    let start = Instant::now();
    let checked = verify_bytes(&rows, None).unwrap().signatures;
    let open = checked.iter().filter(|s| s.later == Later::NotExamined);
    println!(
        "{} signatures and 1000000 rows, {} bytes: {:?}, {} not examined",
        checked.len(),
        rows.len(),
        start.elapsed(),
        open.count()
    );
    let show = |name: &str, data: &[u8]| {
        let start = Instant::now();
        let r = report(data);
        let time = start.elapsed();
        println!(
            "{name}, {} bytes: {time:?} {:?} {:?}",
            data.len(),
            r.later,
            r.notes
        );
    };
    let count = |name: &str, data: &[u8]| {
        let start = Instant::now();
        let checked = verify_bytes(data, None).unwrap().signatures;
        let time = start.elapsed();
        let open = checked.iter().filter(|s| s.later == Later::NotExamined);
        println!(
            "{name}, {} bytes: {time:?}, {} not examined",
            data.len(),
            open.count()
        );
    };
    for signatures in [1, 10, 40] {
        let name = format!("4 streams packed twice, {signatures} more signatures");
        count(&name, &packed_twice(4, 50_000_000, signatures));
    }
    let once = zip(format!("200 0 1{}", " ".repeat(50_000_000)).as_bytes());
    let odd = odd_streams(4, "/FlateDecode/Filter/FlateDecode", &once);
    count(
        "4 odd streams, 40 more signatures",
        &signed_often(odd, 40, 6000),
    );
    for pages in [10, 100, 400] {
        show(
            &format!("{pages} pages with one list"),
            &shared_entry(300_000, pages, ""),
        );
    }
    for n in [1000, 20_000, 40_000] {
        show(&format!("{n} nodes with one list"), &shared_keys(n));
    }
    for (rows, saves) in [
        (1_000_000, 0),
        (1_000_000, 10),
        (1_000_000, 40),
        (1_000_000, 200),
    ] {
        show(
            &format!("{rows} rows, {saves} saves"),
            &many_entries(rows, saves),
        );
    }
    for (count, saves) in [
        (1_000_000, 0),
        (1_000_000, 40),
        (10_000_000, 0),
        (10_000_000, 40),
    ] {
        show(
            &format!("{count} zeros, {saves} saves"),
            &many_unpacked(count, saves),
        );
    }
}
