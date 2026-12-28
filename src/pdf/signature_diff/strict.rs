//! A small reader of its own for the objects of a file (#173), independent of lopdf: it takes only
//! what every program reads alike and answers [`NOT_PLAIN`] to anything else. lopdf mends what is
//! odd, PDFium in another way, so an oddity can show one thing and have another one compared.
//!
//! No recursion, and every byte is looked at a few times at most. PDFium's limits (chromium/8193):
//! 64 levels, words of 256 bytes, objects to number 25,165,824; 0x80 and 0xFF are white space there.

use std::collections::HashSet;
use std::ops::Range;

pub type Plain<T = ()> = Result<T, &'static str>;

pub(super) const NOT_PLAIN: &str = "an object is written in a way programs read differently";
/// PDFium throws the cross-reference table away when an object has a larger number.
pub(super) const MAX_NUMBER: u32 = 24 * 1024 * 1024;
const MAX_DEPTH: usize = 50;
const MAX_WORD: usize = 255;

pub(super) type Entries = Vec<(Vec<u8>, Value)>;

pub(super) enum Value {
    Integer(i64),
    Reference(u32, u16),
    Name(Vec<u8>),
    Array(Vec<Value>),
    Dictionary(Entries),
    /// A string, and whether a CR is written as it is in there.
    Text {
        raw_cr: bool,
    },
    /// A real number, `true`, `false`, `null`.
    Simple,
}

impl Value {
    pub(super) fn get(&self, key: &[u8]) -> Option<&Value> {
        let Self::Dictionary(entries) = self else {
            return None;
        };
        entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub(super) fn holds_reference(&self) -> bool {
        match self {
            Self::Reference(..) => true,
            Self::Array(items) => items.iter().any(Self::holds_reference),
            Self::Dictionary(entries) => entries.iter().any(|(_, value)| value.holds_reference()),
            _ => false,
        }
    }

    pub(super) fn whole(&self) -> Option<usize> {
        match self {
            Self::Integer(n) => usize::try_from(*n).ok(),
            _ => None,
        }
    }

    pub(super) fn is_name(&self, name: &[u8]) -> bool {
        matches!(self, Self::Name(n) if n == name)
    }

    /// Whether `/Type` is this name.
    pub(super) fn is_type(&self, name: &[u8]) -> bool {
        self.get(b"Type").is_some_and(|t| t.is_name(name))
    }
}

/// How the end of a stream is found.
pub(super) enum Length<'a> {
    /// `/Length` says it; the value of an indirect one.
    Of(&'a dyn Fn(u32, u16) -> Option<usize>),
    /// The object was replaced later, and its indirect `/Length` maybe as well: the first
    /// `endstream`, `endobj` ends it.
    Search,
}

pub(super) struct Body {
    pub value: Value,
    /// The data, when it is a stream.
    pub data: Option<Range<usize>>,
}

#[derive(Clone, Copy)]
pub(super) struct Header {
    pub number: u32,
    pub generation: u16,
    pub offset: usize,
}

enum Token<'a> {
    Open,
    Close,
    OpenArray,
    CloseArray,
    Name(Vec<u8>),
    Text,
    Word(&'a [u8]),
}

enum Frame {
    Array(Vec<Value>),
    Dictionary {
        entries: Entries,
        keys: HashSet<Vec<u8>>,
        key: Option<Vec<u8>>,
    },
}

/// Where a CR may be written as it is in a string. lopdf reads it as LF, PDFium as CR, so what is
/// compared with something else must not have one: a changed text would seem to be the same.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RawCr {
    Nowhere,
    /// In the `/ID` of a trailer.
    InId,
    Anywhere,
}

impl RawCr {
    pub(super) fn anywhere_if(harmless: bool) -> Self {
        if harmless {
            Self::Anywhere
        } else {
            Self::Nowhere
        }
    }
}

pub(super) struct Lexer<'a> {
    pub bytes: &'a [u8],
    pub at: usize,
    pub raw_cr: RawCr,
    /// The last string had one.
    met_cr: bool,
}

pub(super) fn is_space(b: u8) -> bool {
    matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}

pub(super) fn is_delimiter(b: u8) -> bool {
    b"()<>[]{}/%".contains(&b)
}

pub(super) fn contains(bytes: &[u8], word: &[u8]) -> bool {
    bytes.windows(word.len()).any(|w| w == word)
}

/// Digits without a sign or needless zeros.
fn plain_digits(word: &[u8]) -> Option<u64> {
    let digits = matches!(word.len(), 1..=10) && word.iter().all(u8::is_ascii_digit);
    if !digits || (word[0] == b'0' && word.len() > 1) {
        return None;
    }
    std::str::from_utf8(word).ok()?.parse().ok()
}

/// `[+-]digits[.digits]` or `[+-].digits`, not longer than a number is.
fn number(word: &[u8]) -> Option<Value> {
    let (negative, digits) = match word.split_first()? {
        (b'-', rest) => (true, rest),
        (b'+', rest) => (false, rest),
        _ => (false, word),
    };
    let point = digits.iter().position(|b| *b == b'.');
    let (whole, part) = digits.split_at(point.unwrap_or(digits.len()));
    let part = part.get(1..).unwrap_or_default();
    let plain = whole.len() <= 10
        && part.len() <= 30
        && whole.len() + part.len() > 0
        && whole.iter().chain(part).all(u8::is_ascii_digit);
    if !plain {
        return None;
    }
    if point.is_some() {
        return Some(Value::Simple);
    }
    let value: i64 = std::str::from_utf8(whole).ok()?.parse().ok()?;
    (value <= i64::from(i32::MAX)).then_some(Value::Integer(if negative { -value } else { value }))
}

impl<'a> Lexer<'a> {
    pub(super) fn new(bytes: &'a [u8], at: usize, raw_cr: RawCr) -> Self {
        Self {
            bytes,
            at,
            raw_cr,
            met_cr: false,
        }
    }

    pub(super) fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    /// What is left; nothing when the reader was sent beyond the end (a table may name any place).
    fn rest(&self) -> &'a [u8] {
        self.bytes.get(self.at..).unwrap_or_default()
    }

    pub(super) fn skip_space(&mut self) {
        while self.peek().is_some_and(is_space) {
            self.at += 1;
        }
    }

    /// White space, at least one.
    pub(super) fn space(&mut self) -> Plain {
        let from = self.at;
        self.skip_space();
        if self.at > from {
            Ok(())
        } else {
            Err(NOT_PLAIN)
        }
    }

    /// The characters to the next white space or delimiter.
    pub(super) fn word(&mut self) -> Plain<&'a [u8]> {
        let from = self.at;
        while self
            .peek()
            .is_some_and(|b| !is_space(b) && !is_delimiter(b))
            // (Not to the end of a long one, which could be asked for again and again.)
            && self.at - from <= MAX_WORD
        {
            self.at += 1;
        }
        match self.bytes.get(from..self.at) {
            Some(word) if word.len() <= MAX_WORD => Ok(word),
            _ => Err(NOT_PLAIN),
        }
    }

    pub(super) fn expect(&mut self, word: &[u8]) -> Plain {
        if self.word()? == word {
            Ok(())
        } else {
            Err(NOT_PLAIN)
        }
    }

    /// A number without a sign, as object numbers and offsets are.
    pub(super) fn digits(&mut self) -> Plain<u64> {
        plain_digits(self.word()?).ok_or(NOT_PLAIN)
    }

    /// `N G` with the word after it.
    fn numbered(&mut self, word: &[u8]) -> Plain<(u32, u16)> {
        let number = u32::try_from(self.digits()?).map_err(|_| NOT_PLAIN)?;
        self.space()?;
        let generation = u16::try_from(self.digits()?).map_err(|_| NOT_PLAIN)?;
        self.space()?;
        self.expect(word)?;
        if (1..=MAX_NUMBER).contains(&number) {
            Ok((number, generation))
        } else {
            Err("an object has a number beyond the limit")
        }
    }

    pub(super) fn header(&mut self) -> Plain<Header> {
        let offset = self.at;
        let (number, generation) = self.numbered(b"obj")?;
        Ok(Header {
            number,
            generation,
            offset,
        })
    }

    fn name(&mut self) -> Plain<Vec<u8>> {
        let raw = self.word()?;
        let mut name = Vec::with_capacity(raw.len());
        let mut rest = raw;
        while let Some((&b, after)) = rest.split_first() {
            rest = after;
            if b != b'#' {
                if !matches!(b, 0x21..=0x7E | 0x81..=0xFE) {
                    return Err(NOT_PLAIN);
                }
                name.push(b);
                continue;
            }
            let digit = |at: usize| (*rest.get(at)? as char).to_digit(16);
            let (Some(high), Some(low)) = (digit(0), digit(1)) else {
                return Err(NOT_PLAIN);
            };
            name.push((high * 16 + low) as u8);
            rest = &rest[2..];
        }
        if raw.len() < MAX_WORD && !name.is_empty() && !name.contains(&0) {
            Ok(name)
        } else {
            Err(NOT_PLAIN)
        }
    }

    /// After `(`.
    fn text(&mut self) -> Plain {
        let mut depth = 1;
        self.met_cr = false;
        while let Some(b) = self.peek() {
            self.at += 1;
            // (After a backslash too, for the sake of simplicity.)
            if b == b'\r' || (b == b'\\' && self.peek() == Some(b'\r')) {
                self.met_cr = true;
                if self.raw_cr == RawCr::Nowhere {
                    break;
                }
            }
            match b {
                b'\\' => self.at += 1,
                b'(' if depth == MAX_DEPTH => break,
                b'(' => depth += 1,
                b')' if depth == 1 => return Ok(()),
                b')' => depth -= 1,
                _ => {}
            }
        }
        Err(NOT_PLAIN)
    }

    /// After `<`.
    fn hex(&mut self) -> Plain {
        self.met_cr = false;
        while let Some(b) = self.peek() {
            self.at += 1;
            match b {
                b'>' => return Ok(()),
                b if b.is_ascii_hexdigit() || is_space(b) => {}
                _ => break,
            }
        }
        Err(NOT_PLAIN)
    }

    fn token(&mut self) -> Plain<Token<'a>> {
        self.skip_space();
        let two = self.bytes.get(self.at..self.at + 2);
        let first = self.peek().ok_or(NOT_PLAIN)?;
        if !is_delimiter(first) {
            return Ok(Token::Word(self.word()?));
        }
        self.at += 1;
        match first {
            b'<' if two == Some(b"<<") => {
                self.at += 1;
                Ok(Token::Open)
            }
            b'>' if two == Some(b">>") => {
                self.at += 1;
                Ok(Token::Close)
            }
            b'<' => self.hex().map(|()| Token::Text),
            b'(' => self.text().map(|()| Token::Text),
            b'[' => Ok(Token::OpenArray),
            b']' => Ok(Token::CloseArray),
            b'/' => self.name().map(Token::Name),
            _ => Err(NOT_PLAIN),
        }
    }

    /// `G R` after a number.
    fn rest_of_reference(&mut self, number: &[u8]) -> Plain<Option<Value>> {
        let from = self.at;
        self.skip_space();
        let generation = self.word().unwrap_or_default();
        if !generation.is_empty() && generation.iter().all(u8::is_ascii_digit) {
            self.skip_space();
            if self.word() == Ok(b"R") {
                let number = plain_digits(number).and_then(|n| u32::try_from(n).ok());
                let generation = plain_digits(generation).and_then(|g| u16::try_from(g).ok());
                return match (number, generation) {
                    (Some(n @ 1..=MAX_NUMBER), Some(g)) => Ok(Some(Value::Reference(n, g))),
                    _ => Err(NOT_PLAIN),
                };
            }
        }
        self.at = from;
        Ok(None)
    }

    /// One complete value.
    pub(super) fn value(&mut self) -> Plain<Value> {
        let mut open: Vec<Frame> = Vec::new();
        loop {
            let value = match self.token()? {
                Token::Open | Token::OpenArray if open.len() >= MAX_DEPTH => return Err(NOT_PLAIN),
                Token::Open => {
                    open.push(Frame::Dictionary {
                        entries: Vec::new(),
                        keys: HashSet::new(),
                        key: None,
                    });
                    continue;
                }
                Token::OpenArray => {
                    open.push(Frame::Array(Vec::new()));
                    continue;
                }
                Token::Close => match open.pop() {
                    Some(Frame::Dictionary {
                        entries, key: None, ..
                    }) => Value::Dictionary(entries),
                    _ => return Err(NOT_PLAIN),
                },
                Token::CloseArray => match open.pop() {
                    Some(Frame::Array(items)) => Value::Array(items),
                    _ => return Err(NOT_PLAIN),
                },
                Token::Name(name) => {
                    if let Some(Frame::Dictionary { keys, key, .. }) = open.last_mut()
                        && key.is_none()
                    {
                        if !keys.insert(name.clone()) {
                            return Err("a dictionary has a key twice");
                        }
                        *key = Some(name);
                        continue;
                    }
                    Value::Name(name)
                }
                Token::Text => {
                    let in_id = matches!(
                        open.first(),
                        Some(Frame::Dictionary { key: Some(key), .. }) if key == b"ID"
                    );
                    if self.met_cr && self.raw_cr == RawCr::InId && !in_id {
                        return Err(NOT_PLAIN);
                    }
                    Value::Text {
                        raw_cr: self.met_cr,
                    }
                }
                Token::Word(b"true" | b"false" | b"null") => Value::Simple,
                Token::Word(word) => {
                    let reference = if word.iter().all(u8::is_ascii_digit) {
                        self.rest_of_reference(word)?
                    } else {
                        None
                    };
                    reference.or_else(|| number(word)).ok_or(NOT_PLAIN)?
                }
            };
            match open.last_mut() {
                None => return Ok(value),
                Some(Frame::Array(items)) => items.push(value),
                Some(Frame::Dictionary { entries, key, .. }) => {
                    entries.push((key.take().ok_or(NOT_PLAIN)?, value));
                }
            }
        }
    }

    /// What follows `N G obj`, with `endobj`.
    pub(super) fn body(&mut self, length: Length) -> Plain<Body> {
        let value = self.value()?;
        // (Programs follow a chain of references to different depths.)
        if matches!(value, Value::Reference(..)) {
            return Err(NOT_PLAIN);
        }
        self.skip_space();
        let mut data = None;
        if self.rest().starts_with(b"stream") {
            data = Some(self.stream(&value, length)?);
            self.space()?;
        }
        self.expect(b"endobj")?;
        Ok(Body { value, data })
    }

    fn line_end(&mut self) -> bool {
        let length = match self.rest() {
            [b'\r', b'\n', ..] => 2,
            [b'\r' | b'\n', ..] => 1,
            _ => 0,
        };
        self.at += length;
        length > 0
    }

    /// The data of a stream, up to `endstream`.
    pub(super) fn stream(&mut self, dictionary: &Value, length: Length) -> Plain<Range<usize>> {
        const ODD: &str = "a stream does not end where it says";
        let said = dictionary.get(b"Length").ok_or(ODD)?;
        self.expect(b"stream")?;
        while matches!(self.peek(), Some(b' ' | b'\t')) {
            self.at += 1;
        }
        if !self.line_end() {
            return Err(NOT_PLAIN);
        }
        let from = self.at;
        let end = match (said, length) {
            (Value::Reference(..), Length::Search) => self.search_end(from).ok_or(ODD)?,
            (Value::Reference(n, g), Length::Of(length)) => {
                from.saturating_add(length(*n, *g).ok_or(ODD)?)
            }
            (said, _) => from.saturating_add(said.whole().ok_or(ODD)?),
        };
        if end >= self.bytes.len() {
            return Err(ODD);
        }
        self.at = end;
        self.line_end();
        match self.expect(b"endstream") {
            Ok(()) => Ok(from..end),
            Err(_) => Err(ODD),
        }
    }

    /// The place of the first `endstream` that `endobj` follows.
    fn search_end(&self, from: usize) -> Option<usize> {
        let word = b"endstream";
        let mut starts = (from..self.bytes.len()).filter(|at| self.bytes[*at..].starts_with(word));
        starts.find(|at| {
            let mut after = Lexer::new(self.bytes, at + word.len(), self.raw_cr);
            after.space().is_ok() && after.expect(b"endobj").is_ok()
        })
    }
}
