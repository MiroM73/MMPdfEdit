//! Files made to be slow (#215): what they cost is counted, and refused before it takes long.

use std::time::{Duration, Instant};

use super::ChangeKind::*;
use super::review_tests::{GROWN, last_start, tagged};
use super::tests::*;
use super::work::tests::with_limit;
use crate::pdf::signature::tests::{fake_cms, revise, sign_at, signed};
use crate::pdf::signature_raw::signed_gaps;
use crate::sigverify::{Later, verify_bytes};

const LIST: &str = "7 0 R 9 0 R";

fn zip(data: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    z.write_all(data).unwrap();
    z.finish().unwrap()
}
/// `saves` small saves on top of one packed table with many free entries.
fn many_entries(rows: usize, saves: u32) -> Vec<u8> {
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

#[test]
fn a_list_all_nodes_of_the_parent_tree_share_is_read_once() {
    let data = shared_keys(5_000);
    let start = Instant::now();
    refused(&data);
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "{:?}",
        start.elapsed()
    );
}

/// `count` further signatures.
fn signed_often(mut data: Vec<u8>, count: u32, size: u32) -> Vec<u8> {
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
    let start = Instant::now();
    let data = made(3_000);
    assert!(signed_gaps(&data).len() < 1000);
    assert!(
        start.elapsed() < Duration::from_secs(20),
        "{:?}",
        start.elapsed()
    );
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
