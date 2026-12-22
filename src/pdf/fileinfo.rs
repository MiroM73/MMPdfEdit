//! File-level helpers of the tab menu (#87): the properties of a document, a PDF date as text,
//! the validation of a new file name and the move of a file (also to another drive).
//! Pure std code, tested without the PDF engine.

use std::io;
use std::path::Path;

/// What the Document Properties window shows that comes from the document itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DocProperties {
    pub title: String,
    pub author: String,
    pub subject: String,
    pub keywords: String,
    /// The program that made the original ("Application" in PDF-XChange).
    pub creator: String,
    pub producer: String,
    /// Dates as written by [`pdf_date_text`].
    pub created: String,
    pub modified: String,
    /// "1.4"; empty when the file does not say.
    pub version: String,
    /// Size of the file on disk (`None` when it cannot be read).
    pub file_size: Option<u64>,
}

fn two_digits(s: &str) -> bool {
    s.len() == 2 && s.bytes().all(|b| b.is_ascii_digit())
}

/// A PDF date (`D:20170204101849+01'00'`, any trailing part may be missing) as
/// `2017-02-04 10:18:49 +01:00`; `Z` is left out. `None` for text that is not a date (the window
/// then shows it as it is).
pub fn pdf_date_text(raw: &str) -> Option<String> {
    let s = raw.trim();
    let s = s.strip_prefix("D:").unwrap_or(s);
    let digits = |from: usize, len: usize| -> Option<&str> {
        let part = s.get(from..from + len)?;
        part.bytes().all(|b| b.is_ascii_digit()).then_some(part)
    };
    let year = digits(0, 4)?;
    let part = |from: usize, default: &'static str| digits(from, 2).unwrap_or(default);
    let (month, day) = (part(4, "01"), part(6, "01"));
    let (hour, minute, second) = (part(8, "00"), part(10, "00"), part(12, "00"));
    let within =
        |v: &str, min: u32, max: u32| v.parse::<u32>().is_ok_and(|n| (min..=max).contains(&n));
    if !(within(month, 1, 12)
        && within(day, 1, 31)
        && within(hour, 0, 23)
        && within(minute, 0, 59)
        && within(second, 0, 60))
    {
        return None;
    }
    let mut text = format!("{year}-{month}-{day} {hour}:{minute}:{second}");
    // `+01'00'`, `-05'30`, `Z`.
    let zone = s.get(14..).unwrap_or("");
    if let Some(sign) = zone.chars().next().filter(|c| matches!(c, '+' | '-')) {
        let nums: Vec<&str> = zone[1..].split('\'').filter(|p| !p.is_empty()).collect();
        if let Some(hh) = nums.first().filter(|h| two_digits(h)) {
            let mm = nums
                .get(1)
                .filter(|m| two_digits(m))
                .copied()
                .unwrap_or("00");
            text.push_str(&format!(" {sign}{hh}:{mm}"));
        }
    }
    Some(text)
}

/// A number with its thousands separated by spaces: `29372516` as `29 372 516`.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// The size of a file as the Properties window shows it: `28.01 MB (29 372 516 bytes)`.
pub fn size_text(bytes: u64) -> String {
    let units = ["bytes", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < units.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} bytes", grouped(bytes))
    } else {
        format!("{value:.2} {} ({} bytes)", units[unit], grouped(bytes))
    }
}

/// A page size given in points as millimetres: `215.9 x 279.4 mm`.
pub fn page_size_text(width: f32, height: f32) -> String {
    let mm = |pt: f32| pt * 25.4 / 72.0;
    format!("{:.1} x {:.1} mm", mm(width), mm(height))
}

/// Why a file name is not usable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameError {
    Empty,
    /// Contains `< > : " / \ | ? *` or a control character.
    BadCharacter,
    /// A Windows device name (CON, NUL, COM1 …), also with an extension.
    Reserved,
    /// Starts with a space or ends with a dot or a space (Windows silently drops them).
    BadEnd,
}

/// Checks the name of a file (not a path) for every system the program runs on.
pub fn check_file_name(name: &str) -> Result<(), NameError> {
    if name.trim().is_empty() {
        return Err(NameError::Empty);
    }
    if name
        .chars()
        .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
    {
        return Err(NameError::BadCharacter);
    }
    if name.ends_with('.') || name.ends_with(' ') || name.starts_with(' ') {
        return Err(NameError::BadEnd);
    }
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    let numbered = |prefix: &str| {
        stem.strip_prefix(prefix)
            .is_some_and(|n| n.len() == 1 && matches!(n.as_bytes()[0], b'1'..=b'9'))
    };
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT")
    {
        return Err(NameError::Reserved);
    }
    Ok(())
}

/// Moves the file `from` to `to`; the target must not exist. A rename is tried first, across
/// drives the file is copied and the old one removed.
pub fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    if to.exists() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "the target file exists",
        ));
    }
    let Err(rename_error) = std::fs::rename(from, to) else {
        return Ok(());
    };
    // Another drive (Windows ERROR_NOT_SAME_DEVICE, Unix EXDEV) or any other reason a rename
    // cannot do: copy, and remove the old file only after the copy is complete.
    if let Err(e) = std::fs::copy(from, to) {
        let _ = std::fs::remove_file(to);
        return Err(if from.exists() { rename_error } else { e });
    }
    if let Err(e) = std::fs::remove_file(from) {
        // Both files would stay: undo the copy.
        let _ = std::fs::remove_file(to);
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_shown_as_text() {
        assert_eq!(
            pdf_date_text("D:20170204101849+01'00'").as_deref(),
            Some("2017-02-04 10:18:49 +01:00")
        );
        assert_eq!(
            pdf_date_text("D:20170204101849Z").as_deref(),
            Some("2017-02-04 10:18:49")
        );
        assert_eq!(
            pdf_date_text("D:2017").as_deref(),
            Some("2017-01-01 00:00:00")
        );
        assert_eq!(
            pdf_date_text("D:20170204101800-05'30").as_deref(),
            Some("2017-02-04 10:18:00 -05:30")
        );
        assert_eq!(pdf_date_text("yesterday"), None);
        assert_eq!(pdf_date_text("D:20171340000000"), None);
        assert_eq!(pdf_date_text(""), None);
    }

    #[test]
    fn sizes_are_shown_in_two_ways() {
        assert_eq!(size_text(0), "0 bytes");
        assert_eq!(size_text(1000), "1 000 bytes");
        assert_eq!(size_text(29_372_516), "28.01 MB (29 372 516 bytes)");
        assert_eq!(page_size_text(595.0, 842.0), "209.9 x 297.0 mm");
    }

    #[test]
    fn file_names_are_checked() {
        assert_eq!(check_file_name("Report 2026.pdf"), Ok(()));
        assert_eq!(check_file_name("  "), Err(NameError::Empty));
        assert_eq!(check_file_name("a/b.pdf"), Err(NameError::BadCharacter));
        assert_eq!(check_file_name("a:b.pdf"), Err(NameError::BadCharacter));
        assert_eq!(check_file_name("what?.pdf"), Err(NameError::BadCharacter));
        assert_eq!(check_file_name("con.pdf"), Err(NameError::Reserved));
        assert_eq!(check_file_name("COM1"), Err(NameError::Reserved));
        assert_eq!(check_file_name("com10.pdf"), Ok(()));
        assert_eq!(check_file_name("a.pdf."), Err(NameError::BadEnd));
        assert_eq!(check_file_name("a.pdf "), Err(NameError::BadEnd));
    }

    #[test]
    fn a_file_moves_and_never_replaces_another() {
        let dir = std::env::temp_dir().join(format!("mmpdfedit-move-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let (a, b, c) = (
            dir.join("a.pdf"),
            dir.join("b b.pdf"),
            dir.join("sub/c.pdf"),
        );
        std::fs::write(&a, b"one").unwrap();
        move_file(&a, &b).unwrap();
        assert!(!a.exists());
        assert_eq!(std::fs::read(&b).unwrap(), b"one");
        std::fs::write(&a, b"two").unwrap();
        let err = move_file(&a, &b).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&b).unwrap(), b"one");
        move_file(&b, &c).unwrap();
        assert_eq!(std::fs::read(&c).unwrap(), b"one");
        assert!(move_file(&dir.join("missing.pdf"), &dir.join("x.pdf")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
