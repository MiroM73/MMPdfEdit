//! The saved signatures: PNG files of black ink on nothing in one folder, named as the user called
//! them. A file that is damaged, huge or not such a picture is passed over.

use std::io::Read;
use std::path::{Path, PathBuf};

use super::{Ink, MAX_SIDE};
use crate::pdf::picture::decode;

/// A file larger than this is not read.
const MAX_FILE: u64 = 4 * 1024 * 1024;
/// A picture with more pixels than this is not decoded.
const MAX_PIXELS: u64 = 4_000_000;
/// No more signatures than this are listed.
const MAX_COUNT: usize = 100;
/// The longest name, in characters.
const MAX_NAME: usize = 60;

#[derive(Clone, Debug)]
pub struct Saved {
    pub name: String,
    pub path: PathBuf,
    pub ink: std::sync::Arc<Ink>,
}

/// The name given by the user as a file name without its ending: no folders, no characters
/// Windows treats specially, no device name.
pub fn file_name(raw: &str, fallback: &str) -> String {
    let plain: String = raw
        .chars()
        .map(|c| {
            let odd = c.is_control()
                || "\\/:<>\"|?*".contains(c)
                || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
            if odd { ' ' } else { c }
        })
        .collect();
    let edge = |c: char| c == '.' || c.is_whitespace();
    let short: String = plain.trim_matches(edge).chars().take(MAX_NAME).collect();
    let name = short.trim_matches(edge);
    if name.is_empty() {
        return fallback.to_owned();
    }
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let upper = stem.to_uppercase();
    let numbered = ["COM", "LPT"].iter().any(|device| {
        upper
            .strip_prefix(device)
            .is_some_and(|rest| rest.chars().count() == 1 && rest.chars().all(char::is_numeric))
    });
    if numbered || ["CON", "PRN", "AUX", "NUL"].contains(&upper.as_str()) {
        format!("_{name}")
    } else {
        name.to_owned()
    }
}

/// Writes a signature under `name`; a name that is taken gets a number.
pub fn save(folder: &Path, name: &str, fallback: &str, ink: &Ink) -> std::io::Result<PathBuf> {
    let name = file_name(name, fallback);
    std::fs::create_dir_all(folder)?;
    let path = (1..=10_000)
        .map(|n| match n {
            1 => folder.join(format!("{name}.png")),
            n => folder.join(format!("{name} {n}.png")),
        })
        .find(|path| path.symlink_metadata().is_err())
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::AlreadyExists))?;
    crate::settings_file::write_atomic_bytes(&path, &encode(ink)?)?;
    Ok(path)
}

/// Grey (black) with alpha, so that the file shows the signature in any viewer.
fn encode(ink: &Ink) -> std::io::Result<Vec<u8>> {
    let pixels: Vec<u8> = ink.alpha.iter().flat_map(|&a| [0, a]).collect();
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, ink.width, ink.height);
    encoder.set_color(png::ColorType::GrayscaleAlpha);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&pixels)?;
    writer.finish()?;
    Ok(out)
}

/// The ink of a file; `None` when it cannot be a signature of ours.
pub fn load(path: &Path) -> Option<Ink> {
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path).ok()?;
    file.take(MAX_FILE + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_FILE || !bytes.starts_with(b"\x89PNG") {
        return None;
    }
    let picture = decode(bytes, MAX_PIXELS, MAX_SIDE).ok()?;
    // Without transparency it would be placed as a box.
    if !matches!(picture.channels, 2 | 4) {
        return None;
    }
    let alpha: Vec<u8> = picture
        .pixels
        .chunks_exact(picture.channels)
        .map(|p| p[picture.channels - 1])
        .collect();
    // Ours always has an empty margin; one with none would be placed as a box too.
    (alpha.contains(&0) && alpha.iter().any(|&a| a > 0)).then_some(Ink {
        width: picture.width,
        height: picture.height,
        alpha,
    })
}

/// The signatures of the folder, by name.
pub fn list(folder: &Path) -> Vec<Saved> {
    let mut files: Vec<(String, PathBuf)> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| {
            path.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("png"))
        })
        .filter_map(|path| Some((path.file_stem()?.to_string_lossy().into_owned(), path)))
        .collect();
    files.sort_by_key(|(name, _)| name.to_lowercase());
    files
        .into_iter()
        .filter_map(|(name, path)| {
            let ink = std::sync::Arc::new(load(&path)?);
            Some(Saved { name, path, ink })
        })
        .take(MAX_COUNT)
        .collect()
}

pub fn delete(path: &Path) -> std::io::Result<()> {
    std::fs::remove_file(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own in the temporary folder, removed at the end.
    struct Folder(PathBuf);

    impl Folder {
        fn new(test: &str) -> Self {
            let name = format!("mmpdfedit-handwriting-{test}-{}", std::process::id());
            let path = std::env::temp_dir().join(name);
            let _ = std::fs::remove_dir_all(&path);
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn ink() -> Ink {
        Ink {
            width: 3,
            height: 2,
            alpha: vec![0, 128, 255, 0, 7, 0],
        }
    }

    #[test]
    fn a_name_becomes_a_safe_file_name() {
        let name = |raw| file_name(raw, "signature");
        assert_eq!(name("  J. Novák "), "J. Novák");
        assert_eq!(name("a/b\\c:d"), "a b c d");
        assert_eq!(name("../.."), "signature");
        assert_eq!(name("J.D."), "J.D");
        assert_eq!(name(""), "signature");
        assert_eq!(name("con"), "_con");
        assert_eq!(name("LPT1.x"), "_LPT1.x");
        assert_eq!(name(&"č".repeat(200)).chars().count(), MAX_NAME);
    }

    #[test]
    fn a_saved_signature_is_read_again_and_can_be_deleted() {
        let folder = Folder::new("store");
        assert!(list(&folder.0).is_empty());
        let first = save(&folder.0, "Full", "signature", &ink()).unwrap();
        let second = save(&folder.0, "Full", "signature", &ink()).unwrap();
        save(&folder.0, "initials", "signature", &ink()).unwrap();
        assert_eq!(second.file_name().unwrap(), "Full 2.png");
        // Read again, as after a restart.
        let listed = list(&folder.0);
        let names: Vec<&str> = listed.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Full", "Full 2", "initials"]);
        assert_eq!(*listed[0].ink, ink());
        delete(&first).unwrap();
        assert_eq!(list(&folder.0).len(), 2);
        // No temporary file is left behind.
        assert_eq!(std::fs::read_dir(&folder.0).unwrap().count(), 2);
    }

    #[test]
    fn damaged_huge_and_opaque_files_are_passed_over() {
        let folder = Folder::new("damaged");
        let good = save(&folder.0, "good", "signature", &ink()).unwrap();
        let bytes = std::fs::read(&good).unwrap();
        std::fs::write(folder.0.join("cut.png"), &bytes[..bytes.len() / 2]).unwrap();
        std::fs::write(folder.0.join("text.png"), b"hello").unwrap();
        std::fs::write(folder.0.join("empty.png"), b"").unwrap();
        std::fs::create_dir(folder.0.join("folder.png")).unwrap();
        let mut long = bytes.clone();
        long.resize(MAX_FILE as usize + 1, 0);
        std::fs::write(folder.0.join("long.png"), long).unwrap();
        // A header that says 100 000 x 100 000 pixels.
        let mut wide = Vec::new();
        let mut encoder = png::Encoder::new(&mut wide, 100_000, 100_000);
        encoder.set_color(png::ColorType::GrayscaleAlpha);
        drop(encoder.write_header().unwrap());
        std::fs::write(folder.0.join("wide.png"), wide).unwrap();
        let mut opaque = Vec::new();
        let mut encoder = png::Encoder::new(&mut opaque, 1, 1);
        encoder.set_color(png::ColorType::Grayscale);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[0]).unwrap();
        drop(writer);
        std::fs::write(folder.0.join("opaque.png"), opaque).unwrap();
        let solid = Ink {
            width: 2,
            height: 1,
            alpha: vec![255, 200],
        };
        save(&folder.0, "solid", "signature", &solid).unwrap();
        let names: Vec<String> = list(&folder.0).into_iter().map(|s| s.name).collect();
        assert_eq!(names, ["good"]);
    }

    #[test]
    fn the_settings_export_holds_nothing_of_the_signatures() {
        let folder = Folder::new("export");
        save(&folder.0, "Zuzana Tajná", "signature", &ink()).unwrap();
        let cfg = crate::config::Config {
            handwriting_blue: true,
            ..Default::default()
        };
        let text = crate::settings_file::export(&cfg, true);
        assert!(!text.contains("Zuzana") && !text.contains("mmpdfedit-handwriting"));
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        let mut keys: Vec<&str> = value["settings"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .filter(|k| k.starts_with("handwriting"))
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, ["handwriting_blue", "handwriting_width"]);
    }
}
