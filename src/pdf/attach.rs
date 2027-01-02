//! Files attached to a page (#100): `/FileAttachment` annotations. Their data, the appearance of
//! the icons, the embedded file in the document, taking it out again, and the rules for its name,
//! which comes from the document and is not to be trusted.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;

use lopdf::{Dictionary, Document, Object, ObjectId, dictionary};

use super::appearance::{colour, compressed};
use super::edit_parse as parse;
use super::stream_filters;
use super::text::TextRect;

/// The side (points) of the icon on the page.
pub const ICON_SIZE: f32 = 20.0;
/// Larger files are not attached.
pub const MAX_FILE: u64 = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Icon {
    #[default]
    PushPin,
    Paperclip,
    Graph,
    Tag,
}

impl Icon {
    pub const ALL: [Icon; 4] = [Self::PushPin, Self::Paperclip, Self::Graph, Self::Tag];

    /// The value of `/Name`.
    pub fn name(self) -> &'static str {
        match self {
            Self::PushPin => "PushPin",
            Self::Paperclip => "Paperclip",
            Self::Graph => "Graph",
            Self::Tag => "Tag",
        }
    }

    pub fn from_name(name: &[u8]) -> Self {
        Self::ALL
            .into_iter()
            .find(|i| i.name().as_bytes() == name)
            .unwrap_or_default()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum AttachedFile {
    /// Attached in this session.
    New { name: String, data: Arc<Vec<u8>> },
    /// One the document has; `stream` is the embedded file (a stream is always an object).
    Kept {
        name: String,
        size: Option<u64>,
        stream: (u32, u16),
    },
}

impl AttachedFile {
    pub fn name(&self) -> &str {
        match self {
            Self::New { name, .. } | Self::Kept { name, .. } => name,
        }
    }

    pub fn size(&self) -> Option<u64> {
        match self {
            Self::New { data, .. } => Some(data.len() as u64),
            Self::Kept { size, .. } => *size,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Attachment {
    pub page: usize,
    pub rect: TextRect,
    pub icon: Icon,
    pub color: [u8; 3],
    pub comment: String,
    pub file: AttachedFile,
}

/// `COM1`, `LPT9` ...: the device name and one digit (Windows takes the raised ones too).
fn numbered_device(stem: &str, device: &str) -> bool {
    stem.split_at_checked(device.len())
        .is_some_and(|(name, number)| {
            let mut rest = number.chars();
            name.eq_ignore_ascii_case(device)
                && rest
                    .next()
                    .is_some_and(|c| c.is_ascii_digit() || "¹²³".contains(c))
                && rest.next().is_none()
        })
}

/// The name as a plain file name that is safe to write: no folders, no characters Windows treats
/// specially (a colon would name a hidden stream), no device name, no dots or spaces at the end.
pub fn safe_name(raw: &str) -> String {
    let last = raw.rsplit(['/', '\\']).next().unwrap_or_default();
    let cleaned: String = last
        .chars()
        .filter(|&c| {
            !c.is_control()
                && !":<>\"|?*".contains(c)
                // Characters that reorder what is shown can disguise the extension.
                && !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .collect();
    let cleaned = cleaned.trim_end_matches(['.', ' ']).trim_start();
    if cleaned.is_empty() {
        return "attachment".into();
    }
    let stem = cleaned.split('.').next().unwrap_or_default().trim_end();
    let device = ["CON", "PRN", "AUX", "NUL"]
        .iter()
        .any(|d| stem.eq_ignore_ascii_case(d))
        || ["COM", "LPT"].iter().any(|d| numbered_device(stem, d));
    let name: String = cleaned.chars().take(180).collect();
    if device { format!("_{name}") } else { name }
}

/// Files that run code when opened: they are never opened from here, only saved.
pub fn is_executable(name: &str) -> bool {
    const RUNS: &[&str] = &[
        "exe",
        "com",
        "scr",
        "pif",
        "bat",
        "cmd",
        "ps1",
        "psm1",
        "vbs",
        "vbe",
        "js",
        "jse",
        "wsf",
        "wsh",
        "hta",
        "msi",
        "msp",
        "mst",
        "cpl",
        "msc",
        "jar",
        "lnk",
        "url",
        "reg",
        "scf",
        "inf",
        "application",
        "appref-ms",
        "dll",
        "appx",
        "msix",
        "appinstaller",
        "settingcontent-ms",
        "chm",
        "sh",
        "gadget",
        "msh",
        "iso",
        "img",
        "vhd",
        "docm",
        "xlsm",
        "pptm",
    ];
    let name = safe_name(name);
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| RUNS.iter().any(|r| ext.eq_ignore_ascii_case(r)))
}

/// The embedded files written so far: the same data is in the document once.
pub type Files = HashMap<*const Vec<u8>, ObjectId>;

/// Adds the file specification of a file (with the file in it) to `doc`.
pub fn add_file(
    doc: &mut Document,
    name: &str,
    data: &Arc<Vec<u8>>,
    files: &mut Files,
) -> ObjectId {
    *files.entry(Arc::as_ptr(data)).or_insert_with(|| {
        let mut stream = compressed(
            dictionary! {
                "Type" => "EmbeddedFile",
                "Params" => dictionary! { "Size" => data.len() as i64 },
            },
            data.to_vec(),
        );
        stream.allows_compression = false;
        let stream = doc.add_object(stream);
        add_spec(doc, name, stream)
    })
}

/// Adds a file specification that names an embedded file the document has.
pub fn add_spec(doc: &mut Document, name: &str, stream: ObjectId) -> ObjectId {
    let plain: String = name
        .chars()
        .map(|c| if c.is_ascii() { c } else { '_' })
        .collect();
    doc.add_object(dictionary! {
        "Type" => "Filespec",
        "F" => Object::string_literal(plain),
        "UF" => super::edit::utf16_string(name),
        "EF" => dictionary! { "F" => stream, "UF" => stream },
    })
}

/// The name of the file a specification stands for.
fn spec_name(doc: &Document, spec: &Dictionary) -> Option<String> {
    parse::text(doc, spec, b"UF").or_else(|| parse::text(doc, spec, b"F"))
}

fn embedded(doc: &Document, spec: &Dictionary) -> Option<ObjectId> {
    let ef = parse::get(doc, spec, b"EF")?.as_dict().ok()?;
    let stream = ef.get(b"F").or_else(|_| ef.get(b"UF")).ok()?;
    let id = stream.as_reference().ok()?;
    doc.get_object(id).ok()?.as_stream().ok()?;
    Some(id)
}

/// The data of a `/FileAttachment`; `None` when it carries no file.
pub fn read(doc: &Document, dict: &Dictionary) -> Option<AttachedFile> {
    let spec = parse::get(doc, dict, b"FS")?.as_dict().ok()?;
    let id = embedded(doc, spec)?;
    let stream = doc.get_object(id).ok()?.as_stream().ok()?;
    let size = parse::get(doc, &stream.dict, b"Params")
        .and_then(|p| p.as_dict().ok())
        .and_then(|p| parse::get(doc, p, b"Size"))
        .and_then(|s| s.as_i64().ok())
        .and_then(|s| u64::try_from(s).ok());
    Some(AttachedFile::Kept {
        name: spec_name(doc, spec).unwrap_or_default(),
        size,
        stream: id,
    })
}

/// The bytes of an embedded file; `None` also for one of an encrypted file that was not
/// decrypted as the file means it.
pub fn extract(doc: &Document, stream: ObjectId) -> Option<Vec<u8>> {
    if !stream_filters::attachment_read_right(doc, stream) {
        return None;
    }
    let stream = doc.get_object(stream).ok()?.as_stream().ok()?;
    if stream.dict.has(b"Filter") {
        stream
            .decompressed_content_with_limit(MAX_FILE as usize)
            .ok()
    } else {
        Some(stream.content.clone())
    }
}

/// The appearance of an icon: a small coloured sheet with its sign.
pub fn appearance(doc: &mut Document, icon: Icon, color: [u8; 3]) -> ObjectId {
    let mut content = String::from("q 1 J 1 j\n");
    let _ = writeln!(content, "{} rg 1 1 18 18 re f", colour(color));
    content.push_str("0 0 0 RG 1 w 1 1 18 18 re S\n1.4 w\n");
    content.push_str(match icon {
        Icon::PushPin => {
            "7 16 m 13 16 l S 8 16 m 8 11 l 6 9 l 14 9 l 12 11 l 12 16 l S 10 9 m 10 3 l S\n"
        }
        Icon::Paperclip => "8 14 m 8 6 l 8 3 13 3 13 6 c 13 15 l 13 18 6 18 6 15 c 6 7 l S\n",
        Icon::Graph => "4 4 m 4 16 l S 4 4 m 16 4 l S 5 7 m 8 11 l 11 9 l 15 15 l S\n",
        Icon::Tag => "4 16 m 10 16 l 17 9 l 11 3 l 4 10 l h S 7 13 m 7.1 13 l S\n",
    });
    content.push_str("Q\n");
    doc.add_object(compressed(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 20.into(), 20.into()],
            "Resources" => Dictionary::new(),
        },
        content.into_bytes(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_from_a_document_is_made_safe() {
        for (raw, safe) in [
            ("report.pdf", "report.pdf"),
            ("..\\..\\Startup\\x.bat", "x.bat"),
            ("/etc/passwd", "passwd"),
            ("C:evil.txt", "Cevil.txt"),
            ("a.txt:hidden", "a.txthidden"),
            ("name. . ", "name"),
            ("..", "attachment"),
            ("", "attachment"),
            ("con", "_con"),
            ("LPT1.txt", "_LPT1.txt"),
            ("comfort.txt", "comfort.txt"),
            ("in\u{202e}fdp.exe", "infdp.exe"),
            ("a<b>|c?*\"d\u{7}", "abcd"),
            ("Zmluva č. 1.docx", "Zmluva č. 1.docx"),
            ("abč.pdf", "abč.pdf"),
            ("😀.pdf", "😀.pdf"),
            ("com¹.txt", "_com¹.txt"),
            ("com", "com"),
            ("com12", "com12"),
            ("coma", "coma"),
        ] {
            assert_eq!(safe_name(raw), safe, "{raw:?}");
        }
    }

    #[test]
    fn what_runs_is_known_by_its_last_extension() {
        for name in [
            "a.exe",
            "A.EXE",
            "a.txt.bat",
            "x.ps1",
            "s.lnk",
            "y.exe. ",
            "d.dll",
            "m.docm",
        ] {
            assert!(is_executable(name), "{name}");
        }
        for name in ["a.txt", "a.pdf", "a.exe.txt", "exe", "noext"] {
            assert!(!is_executable(name), "{name}");
        }
    }

    #[test]
    fn an_attached_file_comes_out_unchanged_and_is_stored_once() {
        let data: Arc<Vec<u8>> = Arc::new((0..100_000).map(|i| (i * 7 % 256) as u8).collect());
        let mut doc = Document::new();
        let mut files = Files::new();
        let spec = add_file(&mut doc, "č.bin", &data, &mut files);
        assert_eq!(add_file(&mut doc, "č.bin", &data, &mut files), spec);
        let dict = dictionary! { "FS" => spec };
        let Some(AttachedFile::Kept { stream, .. }) = read(&doc, &dict) else {
            panic!("not read back");
        };
        assert_eq!(extract(&doc, stream).as_deref(), Some(&data[..]));
        assert_eq!(
            read(&doc, &dict),
            Some(AttachedFile::Kept {
                name: "č.bin".into(),
                size: Some(100_000),
                stream,
            })
        );
        // Another program's file: only `/F`, not compressed.
        let stream = doc.add_object(lopdf::Stream::new(Dictionary::new(), b"plain".to_vec()));
        let foreign = doc.add_object(dictionary! {
            "F" => Object::string_literal("a.txt"),
            "EF" => dictionary! { "F" => stream },
        });
        let dict = dictionary! { "FS" => foreign };
        assert!(matches!(read(&doc, &dict), Some(AttachedFile::Kept { .. })));
        assert_eq!(extract(&doc, stream).as_deref(), Some(&b"plain"[..]));
        assert_eq!(extract(&doc, foreign), None);
        assert_eq!(Icon::from_name(b"Graph"), Icon::Graph);
        assert_eq!(Icon::from_name(b"Other"), Icon::PushPin);
    }
}
