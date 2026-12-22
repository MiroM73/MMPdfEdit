//! The installed fonts the typewriter can use (#12). Only fonts that can be embedded are listed:
//! TrueType outlines, not variable, with licence flags that allow it ([`Font::new`] decides).
//! [`scan`] reads every font file, so it runs on a background thread.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use ttf_parser::{Face, Language, name_id};

use crate::pdf::appearance::{Font, FontError};

/// How deep the font folders are searched (Linux sorts them into subfolders).
const MAX_DEPTH: usize = 4;
/// A font collection holds a handful of faces; a damaged one may claim billions.
const MAX_FACES: u32 = 64;
/// The fonts tried, in this order, when the remembered one is not there.
const PREFERRED: [&str; 4] = ["Calibri", "ArialMT", "DejaVuSans", "LiberationSans"];

/// One face of an installed font file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FontEntry {
    /// The PostScript name: what the settings and the annotations keep.
    pub name: String,
    /// What the list shows, e.g. "Calibri Bold".
    pub label: String,
    pub path: PathBuf,
    /// The face inside a font collection (`.ttc`).
    pub index: u32,
}

/// The folders with installed fonts: of the system and of the user.
pub fn font_dirs() -> Vec<PathBuf> {
    let env = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let mut dirs = Vec::new();
    if cfg!(windows) {
        dirs.extend(env("WINDIR").map(|d| d.join("Fonts")));
        dirs.extend(env("LOCALAPPDATA").map(|d| d.join("Microsoft").join("Windows").join("Fonts")));
    } else {
        dirs.push("/usr/share/fonts".into());
        dirs.push("/usr/local/share/fonts".into());
        if let Some(home) = env("HOME") {
            dirs.push(home.join(".local/share/fonts"));
            dirs.push(home.join(".fonts"));
        }
    }
    dirs
}

/// All usable fonts of `dirs`, sorted by their labels; one entry per PostScript name.
pub fn scan(dirs: &[PathBuf]) -> Vec<FontEntry> {
    let mut found = BTreeMap::new();
    for dir in dirs {
        scan_dir(dir, 0, &mut found);
    }
    let mut list: Vec<FontEntry> = found.into_values().collect();
    list.sort_by_cached_key(|f| (f.label.to_lowercase(), f.name.clone()));
    list
}

fn scan_dir(dir: &Path, depth: usize, found: &mut BTreeMap<String, FontEntry>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth < MAX_DEPTH {
                scan_dir(&path, depth + 1, found);
            }
            continue;
        }
        let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if !["ttf", "ttc", "otf"]
            .iter()
            .any(|e| extension.eq_ignore_ascii_case(e))
        {
            continue;
        }
        let Ok(data) = std::fs::read(&path) else {
            continue;
        };
        for face in faces(Arc::new(data), &path) {
            // The first folder wins (the system before the user).
            found.entry(face.name.clone()).or_insert(face);
        }
    }
}

/// The usable faces of a font file.
fn faces(data: Arc<Vec<u8>>, path: &Path) -> Vec<FontEntry> {
    let count = ttf_parser::fonts_in_collection(&data).unwrap_or(1);
    (0..count.min(MAX_FACES))
        .filter_map(|index| {
            let font = Font::new(data.clone(), index).ok()?;
            let face = Face::parse(&data, index).ok()?;
            let label = label(&face).unwrap_or_else(|| font.name().to_owned());
            Some(FontEntry {
                name: font.name().to_owned(),
                label,
                path: path.to_path_buf(),
                index,
            })
        })
        .collect()
}

/// A name of the font, in English when there is a choice.
fn name_of(face: &Face, id: u16) -> Option<String> {
    let mut any = None;
    for name in face.names() {
        if name.name_id != id {
            continue;
        }
        let Some(text) = name.to_string() else {
            continue;
        };
        if name.language() == Language::English_UnitedStates {
            return Some(text);
        }
        any.get_or_insert(text);
    }
    any
}

fn label(face: &Face) -> Option<String> {
    let family =
        name_of(face, name_id::TYPOGRAPHIC_FAMILY).or_else(|| name_of(face, name_id::FAMILY))?;
    let style = name_of(face, name_id::TYPOGRAPHIC_SUBFAMILY)
        .or_else(|| name_of(face, name_id::SUBFAMILY))
        .filter(|s| !s.eq_ignore_ascii_case("Regular"));
    Some(match style {
        Some(style) => format!("{family} {style}"),
        None => family,
    })
}

/// The entry of `wanted`, else the first of the usual fonts that is installed, else any.
pub fn choose<'a>(list: &'a [FontEntry], wanted: &str) -> Option<&'a FontEntry> {
    let named = |name: &str| list.iter().find(|f| f.name == name);
    named(wanted)
        .or_else(|| PREFERRED.iter().find_map(|name| named(name)))
        .or_else(|| list.first())
}

/// Reads the font [`choose`] picks from `list`; the installed fonts are listed first when `list` is empty
/// (nothing asked for them yet). Slow: not for the UI thread.
pub fn load_wanted(list: &[FontEntry], wanted: &str) -> Option<Font> {
    let scanned;
    let list = if list.is_empty() {
        scanned = scan(&font_dirs());
        &scanned
    } else {
        list
    };
    choose(list, wanted).and_then(|entry| load(entry).ok())
}

/// Reads the font of an entry.
pub fn load(entry: &FontEntry) -> Result<Font, FontError> {
    let data = std::fs::read(&entry.path).map_err(|_| FontError::Unreadable)?;
    Font::new(Arc::new(data), entry.index)
}

/// Where a font asked of the [`FontCache`] is.
#[derive(Clone)]
pub enum Loaded {
    /// Its file is being read.
    Pending,
    Ready(Font),
    /// It cannot be read.
    Failed,
}

/// The fonts the program has read, by the name they were asked for. Each file is read on a thread
/// of its own (a font collection can have tens of MB).
pub struct FontCache {
    fonts: HashMap<String, Loaded>,
    send: Sender<(String, Option<Font>)>,
    arrived: Receiver<(String, Option<Font>)>,
}

impl Default for FontCache {
    fn default() -> Self {
        let (send, arrived) = channel();
        Self {
            fonts: HashMap::new(),
            send,
            arrived,
        }
    }
}

impl FontCache {
    /// The font of `name`, which the list has as `entry`. The first call starts reading it and
    /// `wake` is called from that thread once [`receive`](Self::receive) has something to take.
    pub fn get(
        &mut self,
        name: &str,
        entry: Option<&FontEntry>,
        wake: impl FnOnce() + Send + 'static,
    ) -> Loaded {
        if let Some(font) = self.fonts.get(name) {
            return font.clone();
        }
        // Not remembered: the list may not be there yet.
        let Some(entry) = entry.cloned() else {
            return Loaded::Failed;
        };
        let (send, wanted) = (self.send.clone(), name.to_owned());
        let spawned = std::thread::Builder::new()
            .name("font-load".into())
            .spawn(move || {
                // A panic must not leave the font pending: changes wait for it.
                let font = std::panic::catch_unwind(|| load(&entry).ok());
                if font.is_err() {
                    crate::diag::error("fonts", "a panic was caught while reading a font file");
                }
                let _ = send.send((wanted, font.ok().flatten()));
                wake();
            });
        let state = match spawned {
            Ok(_) => Loaded::Pending,
            Err(_) => Loaded::Failed,
        };
        self.fonts.insert(name.to_owned(), state.clone());
        state
    }

    /// Takes the fonts read since the last call.
    pub fn receive(&mut self) {
        for (name, font) in self.arrived.try_iter() {
            let state = font.map_or(Loaded::Failed, Loaded::Ready);
            self.fonts.insert(name, state);
        }
    }
}

/// The installed font an annotation means: by PostScript name (ours), else by its label (other
/// programs name the family, e.g. "Courier New").
pub fn find<'a>(list: &'a [FontEntry], wanted: &str) -> Option<&'a FontEntry> {
    list.iter()
        .find(|f| f.name == wanted)
        .or_else(|| list.iter().find(|f| f.label.eq_ignore_ascii_case(wanted)))
}

/// Removes the embedded black-and-white bitmaps of a font from its table list (face `index` of a
/// collection). For the copy egui draws with only: egui 0.37 takes them for coloured pictures and
/// does not give them the text colour, so such letters of Calibri were white on the white page.
pub fn drop_bitmap_strikes(data: &mut [u8], index: u32) {
    const RECORD: usize = 16;
    let long = |data: &[u8], at: usize| -> Option<usize> {
        let bytes = data.get(at..at.checked_add(4)?)?;
        Some(u32::from_be_bytes(bytes.try_into().ok()?) as usize)
    };
    let face = if data.starts_with(b"ttcf") {
        long(data, 12 + 4 * index as usize)
    } else {
        Some(0)
    };
    let Some(face) = face else {
        return;
    };
    let Some(count) = data.get(face + 4..face + 6) else {
        return;
    };
    let count = u16::from_be_bytes([count[0], count[1]]) as usize;
    let first = face + 12;
    let Some(records) = data.get_mut(first..first + count * RECORD) else {
        return;
    };
    // The list stays sorted: the kept records move up, the tables themselves stay where they are.
    let mut kept = 0;
    for i in 0..count {
        let at = i * RECORD;
        if matches!(&records[at..at + 4], b"EBDT" | b"EBLC" | b"bdat" | b"bloc") {
            continue;
        }
        records.copy_within(at..at + RECORD, kept * RECORD);
        kept += 1;
    }
    records[kept * RECORD..].fill(0);
    data[face + 4..face + 6].copy_from_slice(&(kept as u16).to_be_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::FontDefinitions;

    /// Flatten Form right after the start: nobody has listed the fonts yet (#198).
    #[cfg(windows)]
    #[test]
    fn a_font_is_found_without_a_list() {
        assert!(load_wanted(&[], "").is_some());
    }

    #[test]
    fn a_folder_is_scanned_with_its_subfolders() {
        let root = std::env::temp_dir().join(format!("mmpdfedit-fonts-{}", std::process::id()));
        let sub = root.join("truetype");
        std::fs::create_dir_all(&sub).unwrap();
        let fonts = FontDefinitions::default();
        let bytes = fonts.font_data["Ubuntu-Light"].font.as_ref().as_ref();
        std::fs::write(sub.join("ubuntu.TTF"), bytes).unwrap();
        std::fs::write(sub.join("twice.ttf"), bytes).unwrap();
        std::fs::write(root.join("broken.ttf"), b"not a font").unwrap();
        std::fs::write(root.join("readme.txt"), b"text").unwrap();
        let list = scan(&[root.clone(), root.join("missing")]);
        let one = list.clone();
        let loaded = list.first().map(load);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(one.len(), 1, "{one:?}");
        assert_eq!(one[0].name, "Ubuntu-Light");
        assert!(one[0].label.starts_with("Ubuntu"), "{}", one[0].label);
        assert!(loaded.unwrap().is_ok());
    }

    #[test]
    fn a_font_is_read_on_a_thread_once() {
        let path = std::env::temp_dir().join(format!("mmpdfedit-cache-{}.ttf", std::process::id()));
        let fonts = FontDefinitions::default();
        let bytes = fonts.font_data["Ubuntu-Light"].font.as_ref().as_ref();
        std::fs::write(&path, bytes).unwrap();
        let entry = |path: &Path| FontEntry {
            name: "Ubuntu-Light".into(),
            label: "Ubuntu".into(),
            path: path.to_path_buf(),
            index: 0,
        };
        let (here, there) = (entry(&path), entry(Path::new("no such file")));
        let mut cache = FontCache::default();
        // Without an entry nothing is remembered.
        assert!(matches!(cache.get("good", None, || ()), Loaded::Failed));
        let (woken, wake) = channel();
        let (twice, second) = channel();
        for (name, entry) in [("good", &here), ("bad", &there)] {
            let woken = woken.clone();
            let first = cache.get(name, Some(entry), move || woken.send(()).unwrap());
            assert!(matches!(first, Loaded::Pending));
            let twice = twice.clone();
            let again = cache.get(name, Some(entry), move || twice.send(()).unwrap());
            assert!(matches!(again, Loaded::Pending));
        }
        for _ in 0..2 {
            wake.recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
        }
        // The second ask started no thread: its `wake` was dropped unused.
        drop(twice);
        assert!(second.recv().is_err());
        cache.receive();
        std::fs::remove_file(&path).unwrap();
        assert!(matches!(cache.get("good", None, || ()), Loaded::Ready(_)));
        assert!(matches!(cache.get("bad", None, || ()), Loaded::Failed));
    }

    #[test]
    fn the_remembered_font_wins_then_the_usual_ones() {
        let entry = |name: &str| FontEntry {
            name: name.into(),
            label: name.into(),
            path: PathBuf::new(),
            index: 0,
        };
        let list = [entry("Aaa"), entry("ArialMT"), entry("Calibri")];
        assert_eq!(choose(&list, "Aaa").unwrap().name, "Aaa");
        assert_eq!(choose(&list, "gone").unwrap().name, "Calibri");
        assert_eq!(choose(&list[..2], "").unwrap().name, "ArialMT");
        assert_eq!(choose(&list[..1], "").unwrap().name, "Aaa");
        assert!(choose(&[], "Aaa").is_none());
    }

    #[test]
    fn bitmap_strikes_leave_the_table_list() {
        // A collection with one face of three tables, one of them a bitmap strike.
        let mut data = b"ttcf\0\x01\0\0\0\0\0\x01\0\0\0\x10".to_vec();
        data.extend_from_slice(b"\0\x01\0\0\0\x03\0\0\0\0\0\0");
        for tag in [b"EBLC", b"cmap", b"glyf"] {
            data.extend_from_slice(tag);
            data.extend_from_slice(&[tag[0]; 12]);
        }
        data.extend_from_slice(b"tables");
        let length = data.len();
        drop_bitmap_strikes(&mut data, 0);
        assert_eq!(data.len(), length);
        assert_eq!(&data[20..22], &[0, 2]);
        assert_eq!(&data[28..32], b"cmap");
        assert_eq!(&data[44..48], b"glyf");
        assert_eq!(&data[60..76], &[0; 16]);
        assert!(data.ends_with(b"tables"));
        // Not a font: left alone.
        let mut junk = b"junk".to_vec();
        drop_bitmap_strikes(&mut junk, 3);
        assert_eq!(junk, b"junk");
    }

    #[test]
    fn a_font_is_found_by_name_or_label() {
        let entry = |name: &str, label: &str| FontEntry {
            name: name.into(),
            label: label.into(),
            path: PathBuf::new(),
            index: 0,
        };
        let list = [
            entry("CourierNewPSMT", "Courier New"),
            entry("Calibri", "Calibri"),
        ];
        let name = |wanted| find(&list, wanted).map(|f| f.name.as_str());
        assert_eq!(name("CourierNewPSMT"), Some("CourierNewPSMT"));
        assert_eq!(name("courier new"), Some("CourierNewPSMT"));
        assert_eq!(name("Helvetica"), None);
    }
}
