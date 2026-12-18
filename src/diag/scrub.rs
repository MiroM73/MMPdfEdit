//! Takes paths, the user name and (when asked) file names out of a text before it is logged or put
//! into a report. Error texts of the system and of the libraries often name the file they failed
//! on, with spaces and diacritics in folder names, so the detection is deliberately greedy: a
//! doubtful stretch is hidden rather than shown.

use std::sync::OnceLock;

const PATH: &str = "<path>";
const FILE: &str = "<file>";
const USER: &str = "<user>";

/// What is hidden besides paths: the names of the user (the account name, the name of the home
/// folder).
#[derive(Clone, Debug, Default)]
pub struct Scrubber {
    users: Vec<String>,
}

impl Scrubber {
    pub fn new(users: &[&str]) -> Self {
        Self {
            // Short names would eat ordinary words.
            users: users
                .iter()
                .filter(|u| u.chars().count() >= 3)
                .map(|u| (*u).to_owned())
                .collect(),
        }
    }

    /// The names of the current user, from the environment.
    pub fn system() -> Self {
        let mut users: Vec<String> = ["USERNAME", "USER", "LOGNAME"]
            .iter()
            .filter_map(|v| std::env::var(v).ok())
            .collect();
        if let Some(name) =
            dirs::home_dir().and_then(|h| h.file_name().map(|n| n.to_string_lossy().into_owned()))
        {
            users.push(name);
        }
        let refs: Vec<&str> = users.iter().map(String::as_str).collect();
        Self::new(&refs)
    }
}

/// [`scrub_with`] for the report: the names of the current user, no file names.
pub fn scrub_report(text: &str) -> String {
    static SYSTEM: OnceLock<Scrubber> = OnceLock::new();
    scrub_with(text, SYSTEM.get_or_init(Scrubber::system), false)
}

/// The text with every path as `<path>`, the user names as `<user>` and, unless `file_names` is
/// set, every `*.pdf` name as `<file>`.
pub fn scrub_with(text: &str, scrubber: &Scrubber, file_names: bool) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if let Some(end) = path_end(&chars, i) {
            out.push_str(PATH);
            i = end;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    let out = replace_users(&out, &scrubber.users);
    if file_names {
        out
    } else {
        replace_pdf_names(&strip_doc_names(&out))
    }
}

fn boundary(chars: &[char], i: usize) -> bool {
    i == 0
        || chars
            .get(i - 1)
            .is_some_and(|c| c.is_whitespace() || "\"'`(=[,;{<".contains(*c))
}

fn is_drive_start(chars: &[char], i: usize) -> bool {
    chars.get(i).is_some_and(|c| c.is_ascii_alphabetic())
        && chars.get(i + 1) == Some(&':')
        && matches!(chars.get(i + 2), Some('\\' | '/'))
}

fn is_unc_start(chars: &[char], i: usize) -> bool {
    chars.get(i) == Some(&'\\') && chars.get(i + 1) == Some(&'\\')
}

fn is_unix_start(chars: &[char], i: usize) -> bool {
    if chars[i] == '~' {
        return chars.get(i + 1) == Some(&'/');
    }
    if chars[i] != '/'
        || !chars
            .get(i + 1)
            .is_some_and(|c| c.is_alphanumeric() || "._".contains(*c))
    {
        return false;
    }
    // `/segment/`: a lone `/Type` of PDF syntax or "and/or" is no path.
    let rest = &chars[i + 1..];
    let seg = rest
        .iter()
        .take_while(|c| !c.is_whitespace() && **c != '/')
        .count();
    rest.get(seg) == Some(&'/')
}

/// The end of the path that starts at `i`, or `None` when none does.
fn path_end(chars: &[char], i: usize) -> Option<usize> {
    let drive = is_drive_start(chars, i) && (i == 0 || !chars[i - 1].is_alphanumeric());
    let unc = is_unc_start(chars, i) && boundary(chars, i);
    let unix = boundary(chars, i) && is_unix_start(chars, i);
    if !(drive || unc || unix) {
        return None;
    }
    // `\\?\C:\...`: the `?` is part of the prefix, not a terminator.
    let mut start = i;
    if unc && chars.get(i + 2) == Some(&'?') && chars.get(i + 3) == Some(&'\\') {
        start = i + 4;
    }
    let quote = i
        .checked_sub(1)
        .map(|p| chars[p])
        .filter(|c| matches!(c, '"' | '\'' | '`'));
    let mut depth = 0u32;
    let mut end = start;
    while let Some(&c) = chars.get(end) {
        match quote {
            Some(q) => {
                if c == q || c == '\r' || c == '\n' {
                    break;
                }
            }
            None => {
                if "\r\n\t<>|*?\"'`".contains(c) {
                    break;
                }
                match c {
                    '(' => depth += 1,
                    ')' if depth == 0 => break,
                    ')' => depth -= 1,
                    _ => {}
                }
                // The next path of the same text starts a path of its own.
                if end > i + 3
                    && chars[end - 1] == ' '
                    && (is_drive_start(chars, end) || is_unc_start(chars, end))
                {
                    break;
                }
            }
        }
        end += 1;
    }
    if quote.is_none() {
        end = cut_last_segment(chars, i, end);
    }
    // A sentence mark after the path is not part of it.
    while end > i + 1 && matches!(chars[end - 1], '.' | ',' | ';' | ':' | ' ') {
        end -= 1;
    }
    Some(end.max(i + 1))
}

/// Ends an unquoted path inside the stretch `[start, end)`: the last segment may be a file name
/// with spaces that is followed by more text (`...\my file.pdf: Access is denied`).
fn cut_last_segment(chars: &[char], start: usize, end: usize) -> usize {
    let seg_from = (start..end)
        .rev()
        .find(|&k| matches!(chars[k], '\\' | '/'))
        .map_or(start, |k| k + 1);
    let seg = &chars[seg_from..end];
    let mut cut = seg.len();
    // `: `, ` (` and the end of an extension that is followed by a space or a mark.
    for k in 0..seg.len() {
        let c = seg[k];
        if c == ':' && seg.get(k + 1) == Some(&' ') {
            cut = k;
            break;
        }
        if c == ' ' && seg.get(k + 1) == Some(&'(') {
            cut = k;
            break;
        }
        if c == '.' {
            let ext = seg[k + 1..]
                .iter()
                .take_while(|c| c.is_ascii_alphanumeric())
                .count();
            let after = seg.get(k + 1 + ext);
            if (1..=5).contains(&ext)
                && after.is_none_or(|a| a.is_whitespace() || ":,;)]}".contains(*a))
            {
                cut = k + 1 + ext;
                break;
            }
        }
    }
    seg_from + cut
}

fn starts_with_ci(hay: &[char], needle: &[char]) -> bool {
    hay.len() >= needle.len()
        && hay
            .iter()
            .zip(needle)
            .all(|(a, b)| a == b || a.to_lowercase().eq(b.to_lowercase()))
}

fn replace_users(text: &str, users: &[String]) -> String {
    if users.is_empty() {
        return text.to_owned();
    }
    let needles: Vec<Vec<char>> = users.iter().map(|u| u.chars().collect()).collect();
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    'outer: while i < chars.len() {
        for n in &needles {
            if starts_with_ci(&chars[i..], n) {
                out.push_str(USER);
                i += n.len();
                continue 'outer;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// `name.pdf` (any run of name characters in front of the extension) as `<file>`.
fn replace_pdf_names(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    let ext: Vec<char> = ".pdf".chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let at_ext = starts_with_ci(&chars[i..], &ext)
            && chars
                .get(i + 4)
                .is_none_or(|c| !(c.is_alphanumeric() || *c == '_'));
        if at_ext {
            // Take back the name written so far.
            while out
                .last()
                .is_some_and(|c| !c.is_whitespace() && !"\"'`<>|*?:\\/()[]{},;=".contains(*c))
            {
                out.pop();
            }
            out.extend(FILE.chars());
            i += 4;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out.into_iter().collect()
}

/// `doc 4 (Budget 2027.pdf)` as `doc 4`: the way the log writes a name when names are allowed
/// (the name may have spaces, so the extension rule alone would leave its first words).
fn strip_doc_names(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        out.push(chars[i]);
        i += 1;
        // Just copied `doc `: look for `12 (`.
        if out.ends_with("doc ") {
            let digits = chars[i..].iter().take_while(|c| c.is_ascii_digit()).count();
            if digits > 0
                && chars.get(i + digits) == Some(&' ')
                && chars.get(i + digits + 1) == Some(&'(')
                && let Some(close) = chars[i + digits + 2..].iter().position(|c| *c == ')')
            {
                out.extend(&chars[i..i + digits]);
                i += digits + 2 + close + 1;
            }
        }
    }
    out
}
