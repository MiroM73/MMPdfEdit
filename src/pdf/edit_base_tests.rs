//! The file of a session that stays on disk (#64), and the parsed file without its stream data.

use std::path::PathBuf;
use std::sync::Arc;

use lopdf::{Object, ObjectId, Stream, dictionary};

use super::base::{self, Base};
use super::tests::{document, encrypted, font, note, saved, session, whole};
use super::*;
use crate::save::{self, Content};

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("mmpdfedit-base-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The session of a file that is read from disk whatever its size; `None` where the system or the
/// drive does not allow it.
fn on_disk(path: &Path, password: Option<&str>) -> Option<EditSession> {
    let mut s = *load_file_from(path, password, 0).unwrap().session;
    s.add_font(font());
    if matches!(*s.base(), Base::Memory(_)) {
        eprintln!("skipped: the file is kept in memory here");
        return None;
    }
    Some(s)
}

#[test]
fn a_part_of_a_base_is_read_and_copied() {
    let folder = Folder::new("parts");
    let path = folder.0.join("a.bin");
    let bytes: Vec<u8> = (0..2_500_000u32).map(|i| (i * 7 % 251) as u8).collect();
    std::fs::write(&path, &bytes).unwrap();
    let (read, file) = base::read(&path, 0).unwrap();
    assert_eq!(read, bytes);
    for base in [Base::from(bytes.clone()), Base::new(read, file)] {
        assert_eq!(base.len(), bytes.len(), "{base:?}");
        assert_eq!(base.last(), bytes.last().copied());
        let mut part = [0; 100];
        base.read_exact_at(1_048_500, &mut part).unwrap();
        assert_eq!(part, bytes[1_048_500..1_048_600]);
        assert!(base.read_exact_at(bytes.len() - 99, &mut part).is_err());
        assert_eq!(base.read_all(5).unwrap(), bytes);
        let mut end = Vec::new();
        base.copy_to(1_234_567, &mut end).unwrap();
        assert_eq!(end, bytes[1_234_567..]);
        end.clear();
        base.copy_to(bytes.len() + 1, &mut end).unwrap();
        assert!(end.is_empty());
    }
    // A small file does not stay on disk.
    assert!(base::read(&path, base::MIN_ON_DISK).unwrap().1.is_none());
}

/// Save replaces the file while the session still reads the old one: every further save is the
/// old base and the new update.
#[test]
fn a_file_is_saved_again_and_again_over_the_base_on_disk() {
    let folder = Folder::new("save");
    let path = folder.0.join("doc.pdf");
    for (bytes, password) in [
        (saved(document(3, 0)), None),
        (
            encrypted(true, "heslo", lopdf::Permissions::all()),
            Some("heslo"),
        ),
    ] {
        std::fs::write(&path, &bytes).unwrap();
        let Some(mut s) = on_disk(&path, password) else {
            return;
        };
        let mut stamp = file_stamp(&path);
        for text in ["one", "two", "three"] {
            s.apply(None, Some(note(0, text))).unwrap();
            let snapshot = Snapshot {
                base: s.base(),
                tail: Arc::new(s.tail().unwrap().bytes),
                ..Snapshot::default()
            };
            stamp = save::write(&path, &Content::Edited(snapshot), Some(stamp)).unwrap();
            assert_eq!(s.base().read_all(0).unwrap(), bytes);
        }
        let written = std::fs::read(&path).unwrap();
        assert!(written.starts_with(&bytes));
        assert_eq!(session(&written, password).annotations().len(), 3);
        assert_eq!(std::fs::read_dir(&folder.0).unwrap().count(), 1);
    }
}

/// While a session reads the file nobody writes into it, but it can be renamed, replaced and
/// deleted, and the session does not notice.
#[test]
fn the_bytes_of_a_base_on_disk_cannot_change() {
    let folder = Folder::new("held");
    let path = folder.0.join("doc.pdf");
    let bytes = saved(document(1, 0));
    std::fs::write(&path, &bytes).unwrap();
    let Some(s) = on_disk(&path, None) else {
        return;
    };
    assert!(std::fs::write(&path, "other").is_err());
    let other = folder.0.join("other.pdf");
    std::fs::rename(&path, &other).unwrap();
    std::fs::write(&path, "other").unwrap();
    std::fs::rename(&path, &other).unwrap();
    assert_eq!(s.base().read_all(0).unwrap(), bytes);
    std::fs::remove_file(&other).unwrap();
    assert_eq!(s.base().read_all(0).unwrap(), bytes);
    drop(s);
    std::fs::write(&path, "free again").unwrap();
}

/// Somebody is writing the file: it is read (or not) as before, but not held.
#[cfg(windows)]
#[test]
fn a_file_open_for_writing_is_kept_in_memory() {
    let folder = Folder::new("written");
    let path = folder.0.join("doc.pdf");
    let bytes = saved(document(1, 0));
    std::fs::write(&path, &bytes).unwrap();
    let writer = std::fs::OpenOptions::new().append(true).open(&path);
    let (read, file) = base::read(&path, 0).unwrap();
    assert_eq!(read, bytes);
    assert!(file.is_none());
    drop(writer);
}

/// The update is the same whether the base is in memory or on disk.
#[test]
fn the_update_does_not_depend_on_where_the_base_is() {
    let folder = Folder::new("same");
    let path = folder.0.join("doc.pdf");
    // With and without a line break at the end, after a table and after a cross-reference stream.
    for (end, table_file) in [
        (&b""[..], true),
        (b"\n", true),
        (b"", false),
        (b"\n", false),
    ] {
        let write = if table_file {
            saved
        } else {
            super::tests::xref_stream
        };
        let mut bytes = write(document(2, 0));
        while bytes.last() == Some(&b'\n') {
            bytes.pop();
        }
        bytes.extend_from_slice(end);
        std::fs::write(&path, &bytes).unwrap();
        let Some(mut disk) = on_disk(&path, None) else {
            return;
        };
        let mut memory = session(&bytes, None);
        for s in [&mut disk, &mut memory] {
            s.apply_pages(&PageOp::Delete { pages: vec![0] }).unwrap();
        }
        let tail = disk.tail().unwrap().bytes;
        assert_eq!(tail, memory.tail().unwrap().bytes);
        // The table is where the update says.
        let all = whole(&mut disk);
        let at = all.windows(9).rposition(|w| w == b"startxref").unwrap() + 10;
        let digits: String = all[at..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .map(|&b| b as char)
            .collect();
        let table = &all[digits.parse::<usize>().unwrap()..];
        let head = String::from_utf8_lossy(&table[..table.len().min(60)]);
        // The update has a section of the same kind as the file.
        if table_file {
            assert!(head.starts_with("xref\n"), "{head:?}");
        } else {
            let object = head.split_once(" 0 obj\n").expect(&head).0;
            assert!(object.parse::<u32>().is_ok(), "{head:?}");
        }
        assert_eq!(session(&all, None).page_count(), 1);
    }
}

fn stream_length(s: &EditSession, id: ObjectId) -> usize {
    s.doc.objects[&id].as_stream().unwrap().content.len()
}

#[test]
fn only_the_streams_the_session_reads_keep_their_data() {
    let mut doc = document(1, 0);
    let content = doc.add_object(Stream::new(dictionary! {}, b"0 0 9 9 re f".to_vec()));
    let image = doc.add_object(Stream::new(
        dictionary! { "Type" => "XObject", "Subtype" => "Image" },
        vec![7; 5000],
    ));
    let packet = doc.add_object(Stream::new(
        dictionary! { "Type" => "Metadata", "Subtype" => "XML" },
        b"<x:xmpmeta/>".to_vec(),
    ));
    // The catalog names the packet through an object that is only a reference.
    let link = doc.add_object(Object::Reference(packet));
    doc.catalog_mut().unwrap().set("Metadata", link);
    let page = doc.get_pages()[&1];
    doc.get_dictionary_mut(page)
        .unwrap()
        .set("Contents", content);

    let s = session(&saved(doc.clone()), None);
    assert_eq!(stream_length(&s, content), 0);
    assert_eq!(stream_length(&s, image), 0);
    assert_eq!(stream_length(&s, packet), 12);

    // With marks of ours in the file the content of the pages is read to take them out.
    doc.add_object(dictionary! { "Type" => "OCG", "MMPdfEditMark" => "Bates" });
    let s = session(&saved(doc), None);
    assert_eq!(stream_length(&s, content), 12);
    assert_eq!(stream_length(&s, image), 0);

    // A stream that lost its data is recognised, also as a copy under another number.
    let mut update = Document::new();
    assert!(!slim::has_dropped(&update));
    update.add_object(s.doc.objects[&image].clone());
    assert!(slim::has_dropped(&update));
}
