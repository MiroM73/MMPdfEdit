//! What the program and a helper process say to each other (#27): one [`Call`], one [`Answer`], over
//! the standard input and output of the helper. A message is its length (4 bytes, little endian)
//! and its `postcard` encoding. Pixels travel in the same way: a tile is 1 MB, which a pipe carries
//! in a small part of the time the page takes to draw, and no memory is shared with a process that
//! reads hostile files.

use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::pdf::edit::Stamp;
use crate::pdf::engine::{Facts, PageFacts, Which};
use crate::pdf::links::PageLink;
use crate::pdf::styles::PageStyles;
use crate::pdf::text::{PageText, TextRect};
use crate::pdf::{
    Bitmap, DocId, DocInfo, DocProperties, OutlineItem, PagePicture, PdfError, PrintId,
    PrinterSupport, RenderSpec,
};
use crate::print::{PrintSettings, devmode::Sides, layout::Side};

/// The helper writes this first; whatever a library printed before it is skipped.
pub(super) const MAGIC: [u8; 16] = *b"\x02MMPdfEngine-1\x03\n";

/// The first message of the helper.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Hello {
    /// The version of the program: after an update in place the exe on disk is another one than the
    /// program that runs.
    pub version: String,
    pub engine: Result<String, PdfError>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) enum Call {
    Open {
        doc: DocId,
        path: PathBuf,
        password: Option<String>,
    },
    /// The base of the next [`Call::Load`] of parts is made anew; no answer, like the two after it.
    BaseStart,
    BaseBytes(#[serde(with = "super::bytes")] Vec<u8>),
    /// The base is a file: a handle that is valid in the helper.
    BaseFile {
        handle: u64,
        len: usize,
        last: Option<u8>,
    },
    Load {
        doc: DocId,
        origin: WireOrigin,
        password: Option<String>,
    },
    Show(DocId),
    Discard(DocId),
    Unload(DocId),
    Reopen(DocId),
    PageFacts {
        doc: DocId,
        page: usize,
        of: Which,
    },
    Labels(DocId),
    Render(RenderSpec),
    Outline(DocId),
    PageText {
        doc: DocId,
        page: usize,
        styled: bool,
    },
    PagePictures(DocId, usize),
    PageRules(DocId, usize),
    PageSnapPoints(DocId, usize),
    PageStyles(DocId, usize),
    PageLinks(DocId, usize),
    AnnotationCount(DocId, usize),
    Properties(DocId),
    /// What a printer can do; needs no document.
    PrinterSupport(String),
    PrintOpen(DocId, PrintSettings),
    /// Starts the job with the printer that was opened by [`Call::PrintOpen`].
    PrintStart(PrintId, DocId, PrintSettings),
    PrintSide(PrintId, Side),
    PrintEnd(PrintId),
    PrintAbort(PrintId),
    Close(DocId),
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) enum WireOrigin {
    File {
        path: PathBuf,
        stamp: WireStamp,
    },
    /// The base sent before, and the update.
    Parts(#[serde(with = "super::bytes")] Vec<u8>),
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) enum Reply {
    Done,
    Opened(DocInfo),
    Facts(Facts),
    PageFacts(PageFacts),
    Labels(Vec<String>),
    Bitmap(Bitmap),
    Outline(Vec<OutlineItem>),
    Text(PageText),
    Pictures(Vec<PagePicture>),
    Rules(Vec<TextRect>),
    SnapPoints(Vec<(f32, f32)>),
    Styles(PageStyles),
    Links(Vec<PageLink>),
    Count(usize),
    Properties(DocProperties),
    PrinterSupport(PrinterSupport),
    PrintStarted(Sides),
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) enum Answer {
    Ok(Reply),
    Err(PdfError),
    /// A panic was caught in the helper: where and why, for the log.
    Panicked(String),
}

/// A [`Stamp`] with a time that may lie before 1970 (`true`), which `serde` refuses.
pub(super) type WireStamp = Option<(u64, bool, Duration)>;

pub(super) fn stamp_to_wire(stamp: Stamp) -> WireStamp {
    stamp.map(|(len, time)| match time.duration_since(UNIX_EPOCH) {
        Ok(after) => (len, false, after),
        Err(before) => (len, true, before.duration()),
    })
}

pub(super) fn stamp_from_wire(stamp: WireStamp) -> Stamp {
    stamp.and_then(|(len, before, duration)| {
        let time: Option<SystemTime> = if before {
            UNIX_EPOCH.checked_sub(duration)
        } else {
            UNIX_EPOCH.checked_add(duration)
        };
        Some((len, time?))
    })
}

/// The bytes of a message; an error when it cannot be sent (a file name that is no Unicode).
pub(super) fn encode<T: Serialize>(message: &T) -> Result<Vec<u8>, String> {
    let bytes = postcard::to_extend(message, vec![0; 4]).map_err(|e| e.to_string())?;
    framed(bytes)
}

fn framed(mut bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    let length = u32::try_from(bytes.len() - 4).map_err(|_| "the message is too long")?;
    bytes[..4].copy_from_slice(&length.to_le_bytes());
    Ok(bytes)
}

/// Reads one message. Its length is not trusted: the memory grows with what really arrives.
pub(super) fn read<T: DeserializeOwned>(from: &mut impl Read) -> io::Result<T> {
    const AT_ONCE: usize = 4 << 20;
    let mut length = [0; 4];
    from.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    let mut bytes = Vec::with_capacity(length.min(AT_ONCE));
    from.take(length as u64).read_to_end(&mut bytes)?;
    if bytes.len() != length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    postcard::from_bytes(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

pub(super) fn write(to: &mut impl Write, message: &[u8]) -> io::Result<()> {
    to.write_all(message)?;
    to.flush()
}

/// Skips everything up to and with [`MAGIC`].
pub(super) fn skip_to_magic(from: &mut impl Read) -> io::Result<()> {
    const MOST: usize = 64 << 10;
    let mut last = [0; MAGIC.len()];
    from.read_exact(&mut last)?;
    for _ in 0..MOST {
        if last == MAGIC {
            return Ok(());
        }
        last.rotate_left(1);
        from.read_exact(&mut last[MAGIC.len() - 1..])?;
    }
    Err(io::ErrorKind::InvalidData.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_survives_the_way() {
        let bitmap = Bitmap {
            width: 2,
            height: 1,
            rgba: vec![1, 2, 3, 4, 5, 6, 7, 8],
        };
        let sent = encode(&Answer::Ok(Reply::Bitmap(bitmap.clone()))).unwrap();
        // The pixels are stored as they are, not number by number.
        assert!(sent.len() < 24);
        let Answer::Ok(Reply::Bitmap(got)) = read(&mut &sent[..]).unwrap() else {
            panic!("another answer");
        };
        assert_eq!(got, bitmap);
    }

    #[test]
    fn numbers_that_are_none_survive() {
        let facts = PageFacts {
            width: f32::NAN,
            height: f32::INFINITY,
            annots: usize::MAX,
        };
        let sent = encode(&facts).unwrap();
        let got: PageFacts = read(&mut &sent[..]).unwrap();
        assert!(got.width.is_nan() && got.height.is_infinite());
        assert_eq!(got.annots, usize::MAX);
    }

    #[test]
    fn a_side_of_a_sheet_and_its_layout_survive() {
        use crate::print::layout::{Layout, Order, SheetSetup};
        let side = Side {
            pages: vec![Some(7), None, Some(0)],
            back: true,
        };
        let sent = encode(&Call::PrintSide(3, side.clone())).unwrap();
        let Call::PrintSide(3, got) = read(&mut &sent[..]).unwrap() else {
            panic!("another call");
        };
        assert_eq!(got, side);
        let setup = SheetSetup {
            layout: Layout::Grid {
                count: 6,
                order: Order::Down,
                border: true,
            },
            reference: (595.0, 842.0),
        };
        let sent = encode(&setup).unwrap();
        assert_eq!(read::<SheetSetup>(&mut &sent[..]).unwrap(), setup);
    }

    #[test]
    fn a_broken_message_is_an_error() {
        let sent = encode(&Call::Labels(7)).unwrap();
        assert!(read::<Call>(&mut &sent[..sent.len() - 1]).is_err());
        // An absurd length does not take the memory.
        assert!(read::<Call>(&mut &[255u8, 255, 255, 255, 1][..]).is_err());
        assert!(read::<Call>(&mut &[1u8, 0, 0, 0, 250][..]).is_err());
    }

    #[test]
    fn a_tree_that_is_too_deep_is_refused() {
        let tree = |depth: usize| {
            (0..depth).fold(OutlineItem::default(), |child, _| OutlineItem {
                children: vec![child],
                ..OutlineItem::default()
            })
        };
        let most = encode(&tree(crate::pdf::MAX_OUTLINE_DEPTH)).unwrap();
        assert!(read::<OutlineItem>(&mut &most[..]).is_ok());
        let more = encode(&tree(crate::pdf::MAX_OUTLINE_DEPTH + 10)).unwrap();
        assert!(read::<OutlineItem>(&mut &more[..]).is_err());
        // The refusal leaves nothing behind.
        assert!(read::<OutlineItem>(&mut &most[..]).is_ok());
    }

    #[test]
    fn old_files_have_a_stamp_too() {
        for time in [
            UNIX_EPOCH + Duration::from_nanos(1_700_000_000_123_456_700),
            UNIX_EPOCH - Duration::from_secs(9_000_000_000),
        ] {
            let stamp = Some((5, time));
            assert_eq!(stamp_from_wire(stamp_to_wire(stamp)), stamp);
        }
        assert_eq!(stamp_from_wire(stamp_to_wire(None)), None);
    }

    #[test]
    fn output_before_the_first_message_is_skipped() {
        let mut stream = b"\nrunning 1 test\n\x02MM".to_vec();
        stream.extend_from_slice(&MAGIC);
        stream.push(9);
        let mut from = &stream[..];
        skip_to_magic(&mut from).unwrap();
        assert_eq!(from, [9]);
        assert!(skip_to_magic(&mut &b"no such thing in here"[..]).is_err());
    }
}
