//! Signatures found by the bytes of a file alone (#215), without a parser, a password or a table:
//! an update can make the document forget its signature (no `/AcroForm`, an empty field) or make
//! everything encrypted unreadable (another `/ID`), but the signed bytes are still there. What is found
//! says only that something was signed once. It is not verified, and no state is derived from it.

use std::collections::{HashMap, HashSet};

use lopdf::Object;

use super::signature::{Locate, locate};

pub const KEY: &[u8] = b"/ByteRange";
/// More gaps than this are not looked at (each one takes up to twice `AROUND` bytes), the first ones of
/// the file count.
const MAX_GAPS: usize = 1000;
/// How far around the gap the signature dictionary is looked at.
const AROUND: usize = 64 * 1024;

/// The hex strings with a signature or a time stamp: where they start and end, in the order of the
/// file. A signature that gives rights to a reader (`/UR3`) signs nothing for a person and is
/// left out. The work grows with the size of the file only.
pub fn signed_gaps(bytes: &[u8]) -> Vec<(usize, usize)> {
    look_for_gaps(bytes).0
}

/// [`signed_gaps`], and how many gaps were looked at.
pub(super) fn look_for_gaps(bytes: &[u8]) -> (Vec<(usize, usize)>, usize) {
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    // Where the hex string at a place ends. Two that start at different places never overlap, so every
    // byte is read once, however many ranges name them.
    let mut ends: HashMap<usize, Option<usize>> = HashMap::new();
    let mut at = 0;
    while let Some(next) = find(&bytes[at..], KEY) {
        at += next + KEY.len();
        let Some([0, a, b, c]) = numbers(&bytes[at..]) else {
            continue;
        };
        // The range covers itself.
        let fits = b.checked_add(c).is_some_and(|end| end <= bytes.len()) && at < b + c;
        if !fits || a >= b || seen.contains(&a) {
            continue;
        }
        if *ends.entry(a).or_insert_with(|| hex_end(bytes, a)) != Some(b) {
            continue;
        }
        if seen.len() >= MAX_GAPS {
            break;
        }
        seen.insert(a);
        let range = [0, a, b, c].map(|n| Object::Integer(n as i64)).to_vec();
        // (A blob with an indefinite length is a signature this program does not check.)
        let signed = matches!(
            locate(bytes, &Object::Array(range)),
            Ok(_) | Err(Locate::Indefinite)
        );
        if signed && !gives_rights(bytes, a, b) {
            found.push((a, b));
        }
    }
    found.sort_unstable();
    (found, seen.len())
}

fn find(bytes: &[u8], word: &[u8]) -> Option<usize> {
    bytes.windows(word.len()).position(|w| w == word)
}

fn is_space(b: u8) -> bool {
    matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}

/// `[0 a b c]` with white space around the numbers.
fn numbers(bytes: &[u8]) -> Option<[usize; 4]> {
    let mut rest = bytes;
    let skip = |rest: &mut &[u8]| {
        let spaces = rest.iter().take_while(|b| is_space(**b)).count();
        *rest = &rest[spaces..];
    };
    skip(&mut rest);
    rest = rest.strip_prefix(b"[")?;
    let mut out = [0; 4];
    for number in &mut out {
        skip(&mut rest);
        // (Longer ones do not fit a file.)
        let digits = rest.iter().take(16).take_while(|b| b.is_ascii_digit());
        let length = digits.count();
        *number = std::str::from_utf8(&rest[..length]).ok()?.parse().ok()?;
        rest = &rest[length..];
    }
    skip(&mut rest);
    rest.starts_with(b"]").then_some(out)
}

/// The end of the hex string that starts here.
fn hex_end(bytes: &[u8], at: usize) -> Option<usize> {
    let body = bytes.get(at..)?.strip_prefix(b"<")?;
    let length = body
        .iter()
        .position(|b| !b.is_ascii_hexdigit() && !is_space(*b))?;
    (body[length] == b'>').then_some(at + length + 2)
}

/// Whether the object around the gap says that it is a signature of usage rights. Its own bytes say
/// so, which are signed like the rest.
fn gives_rights(bytes: &[u8], start: usize, end: usize) -> bool {
    let before = &bytes[start.saturating_sub(AROUND)..start];
    let from = before.windows(4).rposition(|w| w == b" obj").unwrap_or(0);
    let after = &bytes[end..bytes.len().min(end + AROUND)];
    let to = find(after, b"endobj").unwrap_or(after.len());
    [&before[from..], &after[..to]].into_iter().any(|part| {
        const METHOD: &[u8] = b"/TransformMethod";
        let mut at = 0;
        while let Some(next) = find(&part[at..], METHOD) {
            at += next + METHOD.len();
            let name = &part[at..];
            let name = &name[name.iter().take_while(|b| is_space(**b)).count()..];
            let length = name
                .iter()
                .skip(1)
                .take_while(|b| b.is_ascii_alphanumeric());
            if matches!(
                &name[..name.len().min(length.count() + 1)],
                b"/UR" | b"/UR3"
            ) {
                return true;
            }
        }
        false
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::signature::tests::{Builder, fake_cms, sign_at, signed};

    #[test]
    fn a_signature_is_found_by_its_bytes() {
        let data = signed();
        let found = signed_gaps(&data);
        assert_eq!(found.len(), 1);
        assert_eq!((data[found[0].0], data[found[0].1 - 1]), (b'<', b'>'));
        // The same range again is the same signature; one that fits nothing is none.
        let (a, b) = found[0];
        let text = format!("/ByteRange[0 {a} {b} 9]/ByteRange [ 0 {a} {b} 5 ] /ByteRange[0 1 9 2]");
        assert_eq!(signed_gaps(&[&data, text.as_bytes()].concat()), found);
        // Without the end of the range the file is another one.
        assert!(signed_gaps(&data[..data.len() - 1]).is_empty());
        for odd in [
            "",
            "/ByteRange",
            "/ByteRange[",
            "/ByteRange[0 1 2",
            "/ByteRange[0 0 0 0]",
        ] {
            assert!(signed_gaps(odd.as_bytes()).is_empty(), "{odd}");
        }
    }

    /// Forms with rights for Adobe Reader hold such a signature, which the document does not list.
    #[test]
    fn usage_rights_are_no_signature() {
        let made = |method: &str| {
            let mut b = Builder::new();
            let (slot, space) = ("0".repeat(1200), " ".repeat(10));
            b.obj(
                1,
                &format!(
                    "<</Type/Sig/ByteRange[0 {space} {space} {space}]/Contents<{slot}>\
                     /Reference[<</TransformMethod /{method}/Type/SigRef>>]>>"
                ),
            );
            b.finish(1, 2, None);
            sign_at(&mut b.data, 0, "Contents", &fake_cms(300));
            signed_gaps(&b.data).len()
        };
        assert_eq!((made("UR3"), made("UR"), made("DocMDP")), (0, 0, 1));
    }

    #[test]
    fn many_ranges_over_one_long_string_end() {
        let blob = "0".repeat(4_000_000);
        let mut data = format!("%PDF-1.7\n<{blob}>").into_bytes();
        let end = data.len();
        for i in 0..100_000 {
            data.extend(format!("/ByteRange[0 9 {} {}]", end - i % 7, i).bytes());
        }
        let start = std::time::Instant::now();
        assert!(signed_gaps(&data).is_empty());
        assert!(start.elapsed().as_secs() < 30, "{:?}", start.elapsed());
    }
}
