//! Which cells of a table are numbers (#258, the export to XLSX and CSV). Pure. Everything that
//! could be meant in two ways stays text: a wrong number in a sum is worse than a number that
//! has to be typed again.

/// A number, kept as its digits: nothing goes through a float.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Number {
    pub negative: bool,
    /// The digits before the decimal separator, without grouping.
    pub int: String,
    /// The digits after it, trailing zeros kept; empty for a whole number.
    pub frac: String,
    /// The digits before the decimal separator were grouped.
    pub grouped: bool,
}

impl Number {
    /// `-1234.50` with `decimal` = `.`.
    pub fn written(&self, decimal: char) -> String {
        let mut out = String::new();
        if self.negative {
            out.push('-');
        }
        out.push_str(&self.int);
        if !self.frac.is_empty() {
            out.push(decimal);
            out.push_str(&self.frac);
        }
        out
    }

    /// How many characters it takes when shown with its grouping.
    pub fn shown_len(&self) -> usize {
        let groups = if self.grouped {
            self.int.len().saturating_sub(1) / 3
        } else {
            0
        };
        let decimals = if self.frac.is_empty() {
            0
        } else {
            self.frac.len() + 1
        };
        usize::from(self.negative) + self.int.len() + groups + decimals
    }
}

/// What the text of one cell says by itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Parsed {
    Text,
    /// A number; `decimal` is the decimal separator it shows (`.` or `,`) when it shows one,
    /// directly or by its grouping.
    Number {
        number: Number,
        decimal: Option<char>,
    },
    /// `1,234` or `1.234`: the separator `sep` is a decimal or a grouping one.
    Ambiguous {
        sep: char,
        as_group: Number,
        as_decimal: Number,
    },
    /// `421 905 123`: groups of three with spaces and no decimal part. A number only when the
    /// column shows that it holds amounts (it may be a phone or account number).
    Spaced(Number),
}

/// The most significant digits a spreadsheet keeps.
const MAX_DIGITS: usize = 15;

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\u{a0}' | '\u{202f}' | '\u{2009}')
}

/// The kind of a separator: all spaces are one, both apostrophes are one.
fn kind(c: char) -> Option<char> {
    match c {
        '.' | ',' => Some(c),
        '\'' | '\u{2019}' => Some('\''),
        c if is_space(c) => Some(' '),
        _ => None,
    }
}

fn other(sep: char) -> char {
    if sep == '.' { ',' } else { '.' }
}

/// The digits without the zeros in front are more than a spreadsheet keeps, or there are more
/// decimals than a number format shows.
fn too_long(int: &str, frac: &str) -> bool {
    let all = int.bytes().chain(frac.bytes());
    all.skip_while(|b| *b == b'0').count() > MAX_DIGITS || frac.len() > MAX_DIGITS
}

fn number(negative: bool, groups: &[&str], frac: &str) -> Option<Number> {
    let int = groups.concat();
    // A leading zero is a code (`007`), not a number; zero itself and `0,5` are numbers.
    if (int.len() > 1 && int.starts_with('0')) || too_long(&int, frac) {
        return None;
    }
    Some(Number {
        negative,
        int,
        frac: frac.to_owned(),
        grouped: groups.len() > 1,
    })
}

/// Groups of three after a first group of one to three digits.
fn grouping_ok(groups: &[&str]) -> bool {
    groups.len() == 1
        || (matches!(groups[0].len(), 1..=3)
            && !groups[0].starts_with('0')
            && groups[1..].iter().all(|g| g.len() == 3))
}

/// The whole trimmed text of a cell.
pub fn parse(text: &str) -> Parsed {
    let text = text.trim();
    // A leading `+` is a phone number, so only a minus is a sign.
    let (negative, body) = match text.strip_prefix(['-', '\u{2212}']) {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    // Digits and single separators between them.
    let mut groups: Vec<&str> = Vec::new();
    let mut seps: Vec<char> = Vec::new();
    let mut from = 0;
    for (i, c) in body.char_indices() {
        if c.is_ascii_digit() {
            continue;
        }
        let Some(sep) = kind(c) else {
            return Parsed::Text;
        };
        if i == from {
            return Parsed::Text;
        }
        groups.push(&body[from..i]);
        seps.push(sep);
        from = i + c.len_utf8();
    }
    if from >= body.len() {
        return Parsed::Text;
    }
    groups.push(&body[from..]);

    let certain = |n: Option<Number>, decimal: Option<char>| match n {
        Some(number) => Parsed::Number { number, decimal },
        None => Parsed::Text,
    };
    let Some(&last) = seps.last() else {
        return certain(number(negative, &groups, ""), None);
    };
    let before = &seps[..seps.len() - 1];
    let same = before.iter().all(|s| *s == last);
    let point = matches!(last, '.' | ',');
    if !same {
        // Two different separators: the last one is the decimal one, the others group.
        let group = before[0];
        let (int, frac) = groups.split_at(groups.len() - 1);
        if !point || before.iter().any(|s| *s != group || *s == last) || !grouping_ok(int) {
            return Parsed::Text;
        }
        return certain(number(negative, int, frac[0]), Some(last));
    }
    if !point {
        // Spaces or apostrophes only: grouping.
        if !grouping_ok(&groups) {
            return Parsed::Text;
        }
        return match number(negative, &groups, "") {
            Some(n) if last == ' ' => Parsed::Spaced(n),
            n => certain(n, None),
        };
    }
    if seps.len() > 1 {
        // `1.234.567`
        if !grouping_ok(&groups) {
            return Parsed::Text;
        }
        return certain(number(negative, &groups, ""), Some(other(last)));
    }
    let as_decimal = number(negative, &groups[..1], groups[1]);
    if grouping_ok(&groups) {
        // `1,234`: both readings are possible.
        return match (number(negative, &groups, ""), as_decimal) {
            (Some(as_group), Some(as_decimal)) => Parsed::Ambiguous {
                sep: last,
                as_group,
                as_decimal,
            },
            _ => Parsed::Text,
        };
    }
    certain(as_decimal, Some(last))
}

/// What the cells of one column show about how its numbers are written.
#[derive(Default, Debug)]
pub struct Column {
    point: bool,
    comma: bool,
    decimals: bool,
    ambiguous: Vec<char>,
    /// The number of digits of the first cell with spaced groups, and whether another differs.
    spaced: Option<usize>,
    lengths_differ: bool,
    /// A whole number below 1000, which has nothing to group: `950` beside `1 250`.
    small: bool,
}

impl Column {
    pub fn add(&mut self, parsed: &Parsed) {
        match parsed {
            Parsed::Text => {}
            Parsed::Number { number, decimal } => {
                self.point |= *decimal == Some('.');
                self.comma |= *decimal == Some(',');
                self.decimals |= !number.frac.is_empty();
                self.small |= number.frac.is_empty() && number.int.len() <= 3;
            }
            Parsed::Ambiguous { sep, .. } => self.ambiguous.push(*sep),
            Parsed::Spaced(n) => {
                let digits = n.int.len();
                self.lengths_differ |= *self.spaced.get_or_insert(digits) != digits;
            }
        }
    }

    /// The decimal separator of the column, when its cells agree on one.
    fn decimal(&self) -> Option<char> {
        match (self.point, self.comma) {
            (true, false) => Some('.'),
            (false, true) => Some(','),
            _ => None,
        }
    }

    /// The number a cell of this column is; `None`: it stays text.
    pub fn resolve(&self, parsed: Parsed) -> Option<Number> {
        match parsed {
            Parsed::Text => None,
            Parsed::Number { number, .. } => Some(number),
            Parsed::Ambiguous {
                sep,
                as_group,
                as_decimal,
            } => self
                .decimal()
                .map(|d| if d == sep { as_decimal } else { as_group }),
            Parsed::Spaced(n) => {
                // Beside a small number only up to six digits: longer ones may be phone numbers.
                let amounts = self.decimals
                    || self.lengths_differ
                    || (self.small && n.int.len() <= 6)
                    || self.decimal().is_some_and(|d| self.ambiguous.contains(&d));
                amounts.then_some(n)
            }
        }
    }
}

#[cfg(test)]
#[path = "tables_number_tests.rs"]
mod tests;
