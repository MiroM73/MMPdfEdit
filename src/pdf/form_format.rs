//! What a form value looks like under the number and date formats of Acrobat (#78), and what may be
//! typed where a keystroke script says so. The stored value (`/V`) is never formatted: only the
//! picture of the field shows the formatted text.
//!
//! Pure: strings in, strings out.

use std::borrow::Cow;

use crate::pdf::annot::{Field, FieldKind};
use crate::pdf::form_script::{Format, NumberFormat, Script};

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

/// The number a value says: a sign, digits and one `.` or `,` as the decimal mark.
pub fn number_of(value: &str) -> Option<f64> {
    let value = value.trim();
    let digits = value.strip_prefix(['+', '-']).unwrap_or(value);
    let plain = digits
        .chars()
        .all(|c| c.is_ascii_digit() || c == '.' || c == ',');
    let marks = digits.matches(['.', ',']).count();
    if !plain || marks > 1 || !digits.contains(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let number: f64 = value.replace(',', ".").parse().ok()?;
    number.is_finite().then_some(number)
}

/// The digits of the size of `value` rounded to `decimals` places, halves away from zero, as the
/// shortest decimal text of the number says them (2.675 is 2.68): the whole part and the fraction.
pub(crate) fn rounded(value: f64, decimals: usize) -> (String, String) {
    // `Display` of a float never uses an exponent.
    let text = value.abs().to_string();
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    let mut digits: Vec<u8> = whole.bytes().chain(fraction.bytes()).collect();
    let keep = whole.len() + decimals;
    let up = digits.get(keep).is_some_and(|&d| d >= b'5');
    digits.resize(keep, b'0');
    if up {
        let mut at = keep;
        loop {
            if at == 0 {
                digits.insert(0, b'1');
                break;
            }
            at -= 1;
            if digits[at] == b'9' {
                digits[at] = b'0';
            } else {
                digits[at] += 1;
                break;
            }
        }
    }
    let split = digits.len() - decimals;
    let text = |d: &[u8]| String::from_utf8_lossy(d).into_owned();
    (text(&digits[..split]), text(&digits[split..]))
}

/// The number as the format writes it, and whether it is to be red. As Acrobat (PDFium's
/// `cjs_publicmethods.cpp`): the currency is put to the number first, the minus or the parentheses
/// go around both.
pub fn format_number(value: f64, format: &NumberFormat) -> (String, bool) {
    let (whole, fraction) = rounded(value, format.decimals);
    let zero = whole.bytes().chain(fraction.bytes()).all(|d| d == b'0');
    let negative = value < 0.0 && !zero;
    let (group, mark) = match format.separators {
        0 => (Some(','), '.'),
        1 => (None, '.'),
        2 => (Some('.'), ','),
        3 => (None, ','),
        _ => (Some('\''), '.'),
    };
    let mut number = String::new();
    for (i, digit) in whole.chars().enumerate() {
        if let Some(group) = group
            && i > 0
            && (whole.len() - i) % 3 == 0
        {
            number.push(group);
        }
        number.push(digit);
    }
    if !fraction.is_empty() {
        number.push(mark);
        number.push_str(&fraction);
    }
    let mut text = if format.prepend {
        format!("{}{number}", format.currency)
    } else {
        format!("{number}{}", format.currency)
    };
    if negative {
        match format.negative {
            0 => text.insert(0, '-'),
            2 | 3 => text = format!("({text})"),
            _ => {}
        }
    }
    (text, negative && matches!(format.negative, 1 | 3))
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Piece {
    /// A letter and how many of it.
    Token(char, usize),
    Literal(char),
}

/// The pieces of a date pattern; `None` for a letter that is no token.
fn pieces(pattern: &str) -> Option<Vec<Piece>> {
    let mut out = Vec::new();
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        if !c.is_alphabetic() {
            if c.is_ascii_digit() || c == '\\' {
                return None;
            }
            out.push(Piece::Literal(c));
            continue;
        }
        let mut count = 1;
        while chars.next_if_eq(&c).is_some() {
            count += 1;
        }
        let known = match c {
            'd' | 'm' => count <= 4,
            'y' => count == 2 || count == 4,
            'h' | 'H' | 'M' | 's' | 't' => count <= 2,
            _ => false,
        };
        if !known {
            return None;
        }
        out.push(Piece::Token(c, count));
    }
    Some(out)
}

/// Whether a date pattern is one the program can read and write.
pub fn date_format_is_known(pattern: &str) -> bool {
    pieces(pattern).is_some_and(|p| p.iter().any(|p| matches!(p, Piece::Token(..))))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Date {
    year: u32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
}

fn days_in(year: u32, month: u32) -> u32 {
    match month {
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        _ => 31,
    }
}

/// Whether the token is read as digits.
fn numeric(piece: &Piece) -> bool {
    matches!(piece, Piece::Token(c, n) if match c {
        'd' | 'm' => *n <= 2,
        't' => false,
        _ => true,
    })
}

/// The month or weekday a word names: the whole name or its first three letters or more.
fn named(word: &str, names: &[&str]) -> Option<u32> {
    let word = word.to_ascii_lowercase();
    if word.len() < 3 {
        return None;
    }
    let at = names
        .iter()
        .position(|n| n.to_ascii_lowercase().starts_with(&word))?;
    Some(at as u32 + 1)
}

/// Reads a date that is written by the order of the tokens of `pattern`, with any separators. A
/// part that the pattern lacks is the first of its kind; a two-digit year below 50 is 20xx.
pub fn parse_date(text: &str, pattern: &str) -> Option<Date> {
    let pattern = pieces(pattern)?;
    let mut date = Date {
        year: 2000,
        month: 1,
        day: 1,
        hour: 0,
        minute: 0,
        second: 0,
    };
    let mut afternoon = None;
    let mut half_day = false;
    let mut rest = text.trim();
    for (at, piece) in pattern.iter().enumerate() {
        let &Piece::Token(token, count) = piece else {
            continue;
        };
        rest = rest.trim_start_matches(|c: char| !c.is_alphanumeric());
        // A month written as a number is one where the pattern has its name, as in Acrobat.
        let numbered = token == 'm' && rest.starts_with(|c: char| c.is_ascii_digit());
        if numeric(piece) || numbered {
            let run = rest
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(rest.len());
            // Tokens that follow without a separator share one run of digits.
            let joined = pattern.get(at + 1).is_some_and(numeric);
            let width = if joined { count.max(2).min(run) } else { run };
            if width == 0 || width > 4 {
                return None;
            }
            let (digits, after) = rest.split_at(width);
            rest = after;
            let value: u32 = digits.parse().ok()?;
            if token == 'y' {
                date.year = match width {
                    2 if value < 50 => 2000 + value,
                    2 => 1900 + value,
                    4 => value,
                    _ => return None,
                };
                continue;
            }
            if width > 2 {
                return None;
            }
            match token {
                'd' => date.day = value,
                'm' => date.month = value,
                'h' => {
                    date.hour = value;
                    half_day = true;
                }
                'H' => date.hour = value,
                'M' => date.minute = value,
                _ => date.second = value,
            }
        } else {
            let end = rest
                .find(|c: char| !c.is_ascii_alphabetic())
                .unwrap_or(rest.len());
            let (word, after) = rest.split_at(end);
            rest = after;
            match token {
                'm' => date.month = named(word, &MONTHS)?,
                'd' => {
                    named(word, &DAYS)?;
                }
                _ => {
                    afternoon = match word.to_ascii_lowercase().as_str() {
                        "a" | "am" => Some(false),
                        "p" | "pm" => Some(true),
                        _ => return None,
                    }
                }
            }
        }
    }
    if rest.contains(char::is_alphanumeric) {
        return None;
    }
    if half_day {
        if !(1..=12).contains(&date.hour) {
            return None;
        }
        date.hour %= 12;
        if afternoon == Some(true) {
            date.hour += 12;
        }
    }
    let valid = (1..=12).contains(&date.month)
        && (1..=days_in(date.year, date.month)).contains(&date.day)
        && date.hour < 24
        && date.minute < 60
        && date.second < 60;
    valid.then_some(date)
}

/// 0 is Sunday (Sakamoto's method).
fn weekday(date: Date) -> usize {
    const SHIFT: [u32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let year = if date.month < 3 {
        date.year.max(1) - 1
    } else {
        date.year
    };
    let sum = year + year / 4 - year / 100 + year / 400;
    ((sum + SHIFT[date.month as usize - 1] + date.day) % 7) as usize
}

/// The date written by `pattern`; `None` for a pattern the program does not know.
pub fn format_date(date: Date, pattern: &str) -> Option<String> {
    let mut out = String::new();
    let month = MONTHS[date.month as usize - 1];
    let day = DAYS[weekday(date)];
    let twelve = match date.hour % 12 {
        0 => 12,
        h => h,
    };
    for piece in pieces(pattern)? {
        let (token, count) = match piece {
            Piece::Literal(c) => {
                out.push(c);
                continue;
            }
            Piece::Token(token, count) => (token, count),
        };
        let number = |value: u32| format!("{value:0count$}");
        out.push_str(&match (token, count) {
            ('d', 3) => day[..3].to_owned(),
            ('d', 4) => day.to_owned(),
            ('d', _) => number(date.day),
            ('m', 3) => month[..3].to_owned(),
            ('m', 4) => month.to_owned(),
            ('m', _) => number(date.month),
            ('y', 2) => format!("{:02}", date.year % 100),
            ('y', _) => format!("{:04}", date.year),
            ('h', _) => number(twelve),
            ('H', _) => number(date.hour),
            ('M', _) => number(date.minute),
            ('s', _) => number(date.second),
            _ => {
                let half = if date.hour < 12 { "am" } else { "pm" };
                half[..count].to_owned()
            }
        });
    }
    Some(out)
}

/// Whether `text` may be typed into a field with the keystroke format `format`. Empty is always
/// allowed.
pub fn accepts(text: &str, format: &Format) -> bool {
    if text.is_empty() {
        return true;
    }
    match format {
        Format::Date(pattern) => parse_date(text, pattern).is_some(),
        Format::Number(number) => {
            let digits = text.strip_prefix(['+', '-']).unwrap_or(text);
            let comma = matches!(number.separators, 2 | 3);
            number_of(text).is_some() && text.trim() == text && (comma || !digits.contains(','))
        }
    }
}

/// The value of a field as the format shows it and whether it is red; `None` for a value that
/// cannot be read by the format (it is drawn as it is).
fn formatted(value: &str, format: &Format) -> Option<(String, bool)> {
    match format {
        Format::Number(number) => Some(format_number(number_of(value)?, number)),
        Format::Date(pattern) => {
            let date = parse_date(value, pattern)?;
            Some((format_date(date, pattern)?, false))
        }
    }
}

/// What the picture of a field says, and whether it is red: the label of the chosen choice, the
/// value under its format, or the value.
pub fn shown(field: &Field) -> (Cow<'_, str>, bool) {
    let raw = (Cow::Borrowed(field.value.as_str()), false);
    let comb = match &field.kind {
        FieldKind::Combo { choices, editable } => {
            if let Some(choice) = choices.iter().find(|c| c.export == field.value) {
                return (Cow::Borrowed(choice.label.as_str()), false);
            }
            if !editable {
                return raw;
            }
            None
        }
        FieldKind::List { choices, .. } => {
            let label = choices.iter().find(|c| c.export == field.value);
            return label.map_or(raw, |c| (Cow::Borrowed(c.label.as_str()), false));
        }
        FieldKind::Text {
            password: false,
            comb,
            max_len,
            ..
        } => max_len.filter(|_| *comb),
        _ => return raw,
    };
    let Some(Script::Known(format)) = field.design.scripts.as_ref().map(|s| &s.format) else {
        return raw;
    };
    match formatted(&field.value, format) {
        Some((text, red)) if comb.is_none_or(|cells| text.chars().count() <= cells) => {
            (Cow::Owned(text), red)
        }
        _ => raw,
    }
}

#[cfg(test)]
#[path = "form_format_tests.rs"]
mod tests;
