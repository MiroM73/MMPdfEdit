//! A small reader of strict DER (X.690): bounds-checked, without recursion, for the few structures the
//! program reads itself (the signed attributes of a signature and time stamps, #173). Whatever is not DER is
//! `None`: an indefinite or needlessly long length, a tag of more than one byte, bytes left over.

pub const BOOLEAN: u8 = 0x01;
pub const INTEGER: u8 = 0x02;
pub const BIT_STRING: u8 = 0x03;
pub const OCTET_STRING: u8 = 0x04;
pub const OID: u8 = 0x06;
pub const UTF8_STRING: u8 = 0x0C;
pub const GENERALIZED_TIME: u8 = 0x18;
pub const SEQUENCE: u8 = 0x30;
pub const SET: u8 = 0x31;

/// One element: its tag and its content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Element<'a> {
    pub tag: u8,
    pub body: &'a [u8],
}

/// Reads the elements of a content one after the other.
#[derive(Clone, Copy, Debug)]
pub struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { rest: data }
    }

    pub fn is_empty(&self) -> bool {
        self.rest.is_empty()
    }

    /// The tag of the next element, without reading it.
    pub fn peek(&self) -> Option<u8> {
        self.rest.first().copied()
    }

    /// The next element; `None` at the end and for anything that is not DER.
    pub fn element(&mut self) -> Option<Element<'a>> {
        let (&tag, rest) = self.rest.split_first()?;
        // 0x1F: the number of the tag follows in more bytes; 0: "end of contents" of BER.
        if tag & 0x1F == 0x1F || tag == 0 {
            return None;
        }
        let (&first, rest) = rest.split_first()?;
        let (length, rest) = if first < 0x80 {
            (usize::from(first), rest)
        } else {
            let count = usize::from(first & 0x7F);
            if count == 0 || count > 4 || count > rest.len() {
                return None;
            }
            let (bytes, rest) = rest.split_at(count);
            let length = bytes.iter().fold(0u64, |n, &b| n << 8 | u64::from(b));
            // The shortest form only.
            if bytes[0] == 0 || length < 0x80 {
                return None;
            }
            (usize::try_from(length).ok()?, rest)
        };
        if length > rest.len() {
            return None;
        }
        let (body, rest) = rest.split_at(length);
        self.rest = rest;
        Some(Element { tag, body })
    }

    /// The next element, which must have this tag, with its header: the bytes as they are.
    pub fn raw(&mut self, tag: u8) -> Option<&'a [u8]> {
        let before = self.rest;
        self.take(tag)?;
        Some(&before[..before.len() - self.rest.len()])
    }

    /// The content of the next element when it has this tag; `Some(None)` for another tag or the end.
    pub fn optional(&mut self, tag: u8) -> Option<Option<&'a [u8]>> {
        if self.peek() != Some(tag) {
            return Some(None);
        }
        self.take(tag).map(Some)
    }

    /// The content of the next element, which must have this tag.
    pub fn take(&mut self, tag: u8) -> Option<&'a [u8]> {
        let element = self.element()?;
        (element.tag == tag).then_some(element.body)
    }
}

/// The content of the one element `data` consists of.
pub fn single(data: &[u8], tag: u8) -> Option<&[u8]> {
    let mut reader = Reader::new(data);
    let body = reader.take(tag)?;
    reader.is_empty().then_some(body)
}

/// The content of an integer, when it is written as DER asks: no needless leading byte.
pub fn integer(body: &[u8]) -> Option<&[u8]> {
    match body {
        [] => None,
        [0, second, ..] if *second < 0x80 => None,
        [0xFF, second, ..] if *second >= 0x80 => None,
        _ => Some(body),
    }
}

/// A small integer that is not negative.
pub fn small(body: &[u8]) -> Option<u32> {
    let body = integer(body)?;
    if body[0] >= 0x80 || body.len() > 4 {
        return None;
    }
    Some(body.iter().fold(0, |n, &b| n << 8 | u32::from(b)))
}

/// Real object identifiers have about ten bytes. The dotted form of a giant one would be made, compared
/// and shown.
const MAX_OID: usize = 64;

/// The content of an object identifier in dotted form; `None` also for one of more than [`MAX_OID`]
/// bytes.
pub fn oid_text(body: &[u8]) -> Option<String> {
    if body.is_empty() || body.len() > MAX_OID || body.last()? & 0x80 != 0 {
        return None;
    }
    let mut out = String::new();
    let mut arc = 0u64;
    let mut start = true;
    for &byte in body {
        // The shortest form only.
        if start && byte == 0x80 {
            return None;
        }
        arc = arc.checked_mul(128)? | u64::from(byte & 0x7F);
        start = byte & 0x80 == 0;
        if !start {
            continue;
        }
        if out.is_empty() {
            // The first number holds two arcs.
            let first = (arc / 40).min(2);
            out = format!("{first}.{}", arc - first * 40);
        } else {
            out.push_str(&format!(".{arc}"));
        }
        arc = 0;
    }
    Some(out)
}

/// Writes one element with the content put together from `parts`.
pub fn tlv(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    let body = parts.concat();
    let mut out = vec![tag];
    if body.len() < 0x80 {
        out.push(body.len() as u8);
    } else {
        let bytes = (body.len() as u32).to_be_bytes();
        let skip = bytes.iter().take_while(|&&b| b == 0).count();
        out.push(0x80 | (4 - skip) as u8);
        out.extend_from_slice(&bytes[skip..]);
    }
    out.extend_from_slice(&body);
    out
}

#[cfg(test)]
pub(crate) mod tests {
    pub(crate) use super::tlv;
    use super::*;

    /// Writes an object identifier.
    pub(crate) fn oid(text: &str) -> Vec<u8> {
        let arcs: Vec<u64> = text.split('.').map(|a| a.parse().unwrap()).collect();
        let mut body = Vec::new();
        for arc in std::iter::once(arcs[0] * 40 + arcs[1]).chain(arcs[2..].iter().copied()) {
            let mut groups = vec![(arc & 0x7F) as u8];
            let mut rest = arc >> 7;
            while rest > 0 {
                groups.push(0x80 | (rest & 0x7F) as u8);
                rest >>= 7;
            }
            body.extend(groups.iter().rev());
        }
        tlv(OID, &[&body])
    }

    #[test]
    fn short_and_long_lengths_are_read() {
        for len in [0usize, 1, 0x7F, 0x80, 0xFF, 0x100, 70_000] {
            let data = tlv(OCTET_STRING, &[&vec![7; len]]);
            assert_eq!(single(&data, OCTET_STRING).map(<[u8]>::len), Some(len));
            assert_eq!(single(&data, SEQUENCE), None);
        }
    }

    #[test]
    fn integers_have_the_shortest_form() {
        for good in [&[0u8][..], &[0x7F], &[0, 0x80], &[0xFF], &[0xFF, 0x7F]] {
            assert_eq!(integer(good), Some(good));
        }
        for bad in [&[][..], &[0, 0], &[0, 0x7F], &[0xFF, 0x80], &[0xFF, 0xFF]] {
            assert_eq!(integer(bad), None);
        }
        assert_eq!(small(&[0x01, 0x02]), Some(258));
        assert_eq!(small(&[0x80]), None);
        assert_eq!(small(&[0, 0x80]), Some(128));
        assert_eq!(small(&[1, 0, 0, 0, 0]), None);
    }

    #[test]
    fn the_bytes_of_an_element_are_given_as_they_are() {
        let data = [tlv(SEQUENCE, &[&[5, 0]]), tlv(INTEGER, &[&[3]])].concat();
        let mut reader = Reader::new(&data);
        assert_eq!(reader.optional(INTEGER), Some(None));
        assert_eq!(reader.raw(SEQUENCE), Some(&data[..4]));
        assert_eq!(reader.optional(INTEGER), Some(Some(&[3u8][..])));
        assert_eq!(reader.optional(INTEGER), Some(None));
        assert_eq!(Reader::new(&[0x30, 5, 0]).raw(SEQUENCE), None);
    }

    #[test]
    fn what_is_not_der_is_refused() {
        for bad in [
            &[][..],
            &[0x04],
            &[0x04, 0x01],
            &[0x04, 0x80, 0, 0],                   // indefinite
            &[0x04, 0x81, 0x01, 7],                // needlessly long
            &[0x04, 0x82, 0x00, 0x80],             // a leading zero
            &[0x04, 0x84, 0xFF, 0xFF, 0xFF, 0xFF], // longer than the data
            &[0x04, 0x85, 1, 0, 0, 0, 0],
            &[0x04, 0xFF],
            &[0x1F, 0x01, 0x00], // a tag of several bytes
            &[0x04, 0x00, 0x00], // a byte left over
        ] {
            assert_eq!(single(bad, OCTET_STRING), None, "{bad:02X?}");
        }
        assert_eq!(Reader::new(&[0, 0]).element(), None);
    }

    #[test]
    fn object_identifiers_have_their_dotted_form() {
        for text in [
            "1.2.840.113549.1.7.1",
            "2.16.840.1.101.3.4.2.1",
            "2.999.3",
            "0.0",
            "1.3.14.3.2.26",
        ] {
            let data = oid(text);
            let body = single(&data, OID).unwrap();
            assert_eq!(oid_text(body).as_deref(), Some(text));
        }
        assert_eq!(oid_text(&[]), None);
        assert_eq!(oid_text(&[0x2A, 0x86]), None); // not finished
        assert_eq!(oid_text(&[0x2A, 0x80, 0x01]), None); // padded
        assert_eq!(oid_text(&[0xFF; 30]), None);
        assert!(oid_text(&[1; MAX_OID]).is_some());
        assert_eq!(oid_text(&[1; MAX_OID + 1]), None);
        let mut long = vec![0xFF; 30];
        long.push(1);
        assert_eq!(oid_text(&long), None); // larger than 64 bits
    }
}
