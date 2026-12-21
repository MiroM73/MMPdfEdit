//! Form data as FDF (#123), the Forms Data Format of Adobe: a small PDF-syntax file with
//! `/FDF << /Fields [ << /T (name) /V (value) >> … ] >>`. Names nested by the dots of the fully
//! qualified name (`/T` partial names with `/Kids`). Written with hex strings (UTF-16BE with a byte
//! order mark), which needs no escaping and carries every character. Read by a small strict parser
//! of the object syntax: literal strings with escapes and octal codes, hex strings, names with `#xx`,
//! numbers, arrays, dictionaries, references; no streams. Limits on the size, the nesting, the
//! number of objects and fields; nothing panics and no recursion is unbounded.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use lopdf::{Object, StringFormat};

use super::formdata::{
    Entry, FormData, FormDataError, MAX_BYTES, MAX_DEPTH, MAX_FIELDS, Node, Read,
};

/// How deeply arrays and dictionaries may nest in the file.
const MAX_NESTING: usize = 128;
/// More objects than this (counting every value) are not read.
const MAX_OBJECTS: usize = 2_000_000;

pub fn write(data: &FormData) -> Vec<u8> {
    let mut out = String::from("%FDF-1.2\n1 0 obj\n<< /FDF << /Fields [\n");
    for node in &Node::tree(data).kids {
        field(&mut out, node);
        out.push('\n');
    }
    out.push_str("] >> >>\nendobj\ntrailer\n<< /Root 1 0 R >>\n%%EOF\n");
    out.into_bytes()
}

/// A text string as a hex string of UTF-16BE with a byte order mark.
fn hex(text: &str) -> String {
    let mut out = String::from("<FEFF");
    for unit in text.encode_utf16() {
        let _ = write!(out, "{unit:04X}");
    }
    out.push('>');
    out
}

/// A name with every byte outside the plain printable ones as `#xx`.
fn name(text: &str) -> String {
    let mut out = String::from("/");
    for byte in text.bytes() {
        if byte.is_ascii_graphic() && !b"()<>[]{}/%#".contains(&byte) {
            out.push(byte as char);
        } else {
            let _ = write!(out, "#{byte:02X}");
        }
    }
    out
}

fn field(out: &mut String, node: &Node) {
    let _ = write!(out, "<< /T {}", hex(&node.name));
    if let Some(values) = &node.values {
        out.push_str(" /V ");
        match values.as_slice() {
            [one] if node.button => out.push_str(&name(one)),
            [one] => out.push_str(&hex(one)),
            many => {
                out.push('[');
                for value in many {
                    out.push_str(&hex(value));
                }
                out.push(']');
            }
        }
    }
    if !node.kids.is_empty() {
        out.push_str(" /Kids [");
        for kid in &node.kids {
            field(out, kid);
        }
        out.push(']');
    }
    out.push_str(" >>");
}

/// An object of the file.
#[derive(Debug)]
enum Obj {
    Null,
    Bool,
    Number,
    Name(Vec<u8>),
    Str(Vec<u8>),
    Array(Vec<Obj>),
    Dict(Vec<(Vec<u8>, Obj)>),
    Ref(u32),
}

impl Obj {
    fn get(&self, key: &[u8]) -> Option<&Obj> {
        match self {
            Obj::Dict(items) => items.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
}

struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
    objects: usize,
}

type Parsed<T> = Result<T, FormDataError>;

fn is_space(b: u8) -> bool {
    matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}

fn is_delimiter(b: u8) -> bool {
    b"()<>[]{}/%".contains(&b)
}

impl<'a> Parser<'a> {
    fn bad<T>(&self) -> Parsed<T> {
        Err(FormDataError::NotFormData)
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    /// Skips white space and comments.
    fn skip(&mut self) {
        while let Some(b) = self.peek() {
            if is_space(b) {
                self.at += 1;
            } else if b == b'%' {
                while self.peek().is_some_and(|b| b != b'\n' && b != b'\r') {
                    self.at += 1;
                }
            } else {
                break;
            }
        }
    }

    /// The bytes up to the next white space or delimiter.
    fn token(&mut self) -> &'a [u8] {
        let start = self.at;
        while self
            .peek()
            .is_some_and(|b| !is_space(b) && !is_delimiter(b))
        {
            self.at += 1;
        }
        let bytes: &'a [u8] = self.bytes;
        &bytes[start..self.at]
    }

    fn integer(&mut self) -> Option<u32> {
        let start = self.at;
        let token = self.token();
        let number = std::str::from_utf8(token)
            .ok()
            .filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|t| t.parse().ok());
        if number.is_none() {
            self.at = start;
        }
        number
    }

    fn object(&mut self, depth: usize) -> Parsed<Obj> {
        self.objects += 1;
        if depth > MAX_NESTING || self.objects > MAX_OBJECTS {
            return Err(FormDataError::TooLarge);
        }
        self.skip();
        match self.peek() {
            None => self.bad(),
            Some(b'/') => {
                self.at += 1;
                Ok(Obj::Name(self.name()))
            }
            Some(b'(') => {
                self.at += 1;
                self.literal().map(Obj::Str)
            }
            Some(b'<') if self.bytes.get(self.at + 1) == Some(&b'<') => {
                self.at += 2;
                self.dictionary(depth)
            }
            Some(b'<') => {
                self.at += 1;
                self.hex().map(Obj::Str)
            }
            Some(b'[') => {
                self.at += 1;
                let mut items = Vec::new();
                loop {
                    self.skip();
                    match self.peek() {
                        Some(b']') => {
                            self.at += 1;
                            break;
                        }
                        None => return self.bad(),
                        _ => items.push(self.object(depth + 1)?),
                    }
                }
                Ok(Obj::Array(items))
            }
            Some(b) if b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.') => self.number(),
            Some(_) => match self.token() {
                b"true" | b"false" => Ok(Obj::Bool),
                b"null" => Ok(Obj::Null),
                _ => self.bad(),
            },
        }
    }

    /// A number, or the reference `N G R` that starts with one.
    fn number(&mut self) -> Parsed<Obj> {
        let token = self.token();
        let text = std::str::from_utf8(token).map_err(|_| FormDataError::NotFormData)?;
        if text.parse::<f64>().is_err() {
            return self.bad();
        }
        if text.bytes().all(|b| b.is_ascii_digit())
            && let Ok(number) = text.parse::<u32>()
        {
            let after = self.at;
            self.skip();
            if self.integer().is_some() {
                self.skip();
                if self.token() == b"R" {
                    return Ok(Obj::Ref(number));
                }
            }
            self.at = after;
        }
        Ok(Obj::Number)
    }

    fn name(&mut self) -> Vec<u8> {
        let raw = self.token().to_vec();
        let mut out = Vec::with_capacity(raw.len());
        let mut i = 0;
        while i < raw.len() {
            let escaped = (raw[i] == b'#')
                .then(|| raw.get(i + 1..i + 3))
                .flatten()
                .and_then(|h| std::str::from_utf8(h).ok())
                .and_then(|h| u8::from_str_radix(h, 16).ok());
            match escaped {
                Some(byte) => {
                    out.push(byte);
                    i += 3;
                }
                None => {
                    out.push(raw[i]);
                    i += 1;
                }
            }
        }
        out
    }

    /// The rest of a literal string; the `(` is read.
    fn literal(&mut self) -> Parsed<Vec<u8>> {
        let mut out = Vec::new();
        let mut open = 1usize;
        loop {
            let Some(b) = self.peek() else {
                return self.bad();
            };
            self.at += 1;
            match b {
                b'(' => {
                    open += 1;
                    out.push(b);
                }
                b')' => {
                    open -= 1;
                    if open == 0 {
                        return Ok(out);
                    }
                    out.push(b);
                }
                b'\r' => {
                    if self.peek() == Some(b'\n') {
                        self.at += 1;
                    }
                    out.push(b'\n');
                }
                b'\\' => {
                    let Some(e) = self.peek() else {
                        return self.bad();
                    };
                    self.at += 1;
                    match e {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'\r' => {
                            if self.peek() == Some(b'\n') {
                                self.at += 1;
                            }
                        }
                        b'\n' => {}
                        b'0'..=b'7' => {
                            let mut code = u32::from(e - b'0');
                            for _ in 0..2 {
                                match self.peek() {
                                    Some(d @ b'0'..=b'7') => {
                                        code = code * 8 + u32::from(d - b'0');
                                        self.at += 1;
                                    }
                                    _ => break,
                                }
                            }
                            out.push((code & 0xff) as u8);
                        }
                        other => out.push(other),
                    }
                }
                other => out.push(other),
            }
        }
    }

    /// The rest of a hex string; the `<` is read.
    fn hex(&mut self) -> Parsed<Vec<u8>> {
        let mut out = Vec::new();
        let mut half: Option<u8> = None;
        loop {
            let Some(b) = self.peek() else {
                return self.bad();
            };
            self.at += 1;
            let digit = match b {
                b'>' => {
                    if let Some(high) = half {
                        out.push(high << 4);
                    }
                    return Ok(out);
                }
                _ if is_space(b) => continue,
                b'0'..=b'9' => b - b'0',
                b'a'..=b'f' => b - b'a' + 10,
                b'A'..=b'F' => b - b'A' + 10,
                _ => return self.bad(),
            };
            match half.take() {
                Some(high) => out.push(high << 4 | digit),
                None => half = Some(digit),
            }
        }
    }

    /// After the word `stream`: skips the data up to `endstream`.
    fn skip_stream(&mut self) -> Parsed<()> {
        let rest = &self.bytes[self.at..];
        match rest.windows(9).position(|w| w == b"endstream") {
            Some(at) => {
                self.at += at + 9;
                Ok(())
            }
            None => self.bad(),
        }
    }

    /// After the word `xref`: skips the rows of the table (numbers, `f` and `n`) and leaves the
    /// parser before what follows them (`trailer`).
    fn skip_table(&mut self) -> Parsed<()> {
        loop {
            self.skip();
            let before = self.at;
            let token = self.token();
            let row = !token.is_empty()
                && (token == b"f" || token == b"n" || token.iter().all(u8::is_ascii_digit));
            if !row {
                self.at = before;
                return Ok(());
            }
        }
    }

    /// The rest of a dictionary; the `<<` is read.
    fn dictionary(&mut self, depth: usize) -> Parsed<Obj> {
        let mut items = Vec::new();
        loop {
            self.skip();
            match self.peek() {
                Some(b'>') if self.bytes.get(self.at + 1) == Some(&b'>') => {
                    self.at += 2;
                    return Ok(Obj::Dict(items));
                }
                Some(b'/') => {
                    self.at += 1;
                    let key = self.name();
                    items.push((key, self.object(depth + 1)?));
                }
                _ => return self.bad(),
            }
        }
    }
}

/// The text of a string object: UTF-16 or UTF-8 with a byte order mark, else PDFDocEncoding.
fn text_of(bytes: &[u8]) -> String {
    lopdf::decode_text_string(&Object::String(bytes.to_vec(), StringFormat::Literal))
        .unwrap_or_else(|_| bytes.iter().map(|&b| char::from(b)).collect())
}

/// What the file holds: the objects by number and the trailer.
struct File {
    objects: HashMap<u32, Obj>,
    trailer: Option<Obj>,
    /// How many bytes of values may still be read: many fields may refer to one large value.
    budget: Cell<u64>,
}

fn parse(bytes: &[u8]) -> Parsed<File> {
    let mut parser = Parser {
        bytes,
        at: 0,
        objects: 0,
    };
    let mut file = File {
        objects: HashMap::new(),
        trailer: None,
        budget: Cell::new(4 * MAX_BYTES),
    };
    loop {
        parser.skip();
        if parser.peek().is_none() {
            break;
        }
        if parser.peek().is_some_and(|b| b.is_ascii_digit()) {
            let number = parser.integer().ok_or(FormDataError::NotFormData)?;
            parser.skip();
            parser.integer().ok_or(FormDataError::NotFormData)?;
            parser.skip();
            if parser.token() != b"obj" {
                return parser.bad();
            }
            let object = parser.object(0)?;
            parser.skip();
            let mut word = parser.token();
            if word == b"stream" {
                // An annotation of the file may carry a stream: its data is of no use here.
                parser.skip_stream()?;
                parser.skip();
                word = parser.token();
            }
            if word != b"endobj" {
                return parser.bad();
            }
            file.objects.insert(number, object);
        } else {
            match parser.token() {
                b"trailer" => file.trailer = Some(parser.object(0)?),
                // The optional cross-reference table (programs like PDFBox and iText write one):
                // its rows are numbers and `f` / `n`; the trailer follows.
                b"xref" => parser.skip_table()?,
                // `startxref` and the offset after it.
                b"startxref" => {
                    parser.skip();
                    parser.integer().ok_or(FormDataError::NotFormData)?;
                }
                _ => return parser.bad(),
            }
        }
    }
    Ok(file)
}

impl File {
    /// The object `o` stands for, following references (a few only).
    fn resolve<'a>(&'a self, mut object: &'a Obj) -> &'a Obj {
        for _ in 0..8 {
            match object {
                Obj::Ref(n) => match self.objects.get(n) {
                    Some(next) => object = next,
                    None => return &Obj::Null,
                },
                other => return other,
            }
        }
        &Obj::Null
    }

    /// The `/FDF` dictionary: the one the trailer's root has, else any object that has one.
    fn fdf(&self) -> Option<&Obj> {
        let root = self
            .trailer
            .as_ref()
            .and_then(|t| t.get(b"Root"))
            .map(|r| self.resolve(r));
        let from_root = root.and_then(|r| r.get(b"FDF"));
        let found = from_root.or_else(|| {
            let mut numbers: Vec<_> = self.objects.keys().copied().collect();
            numbers.sort_unstable();
            numbers
                .into_iter()
                .find_map(|n| self.objects.get(&n)?.get(b"FDF"))
        });
        found.map(|f| self.resolve(f))
    }

    /// The values of a `/V`: a string, a name or an array of them.
    fn values(&self, value: &Obj) -> Option<(Vec<String>, bool)> {
        let one = |o: &Obj| match self.resolve(o) {
            Obj::Str(s) => Some((text_of(s), false)),
            Obj::Name(n) => Some((String::from_utf8_lossy(n).into_owned(), true)),
            _ => None,
        };
        match self.resolve(value) {
            Obj::Array(items) => Some((
                items.iter().filter_map(|i| one(i).map(|v| v.0)).collect(),
                false,
            )),
            other => one(other).map(|(v, button)| (vec![v], button)),
        }
    }

    fn walk(
        &self,
        node: &Obj,
        parent: &str,
        depth: usize,
        seen: &mut HashSet<u32>,
        out: &mut FormData,
    ) -> Parsed<()> {
        if depth > MAX_DEPTH {
            return Ok(());
        }
        if out.entries.len() >= MAX_FIELDS {
            return Err(FormDataError::TooLarge);
        }
        // An object referred to twice is read once: no cycle, no blow-up.
        if let Obj::Ref(n) = node
            && !seen.insert(*n)
        {
            return Ok(());
        }
        let node = self.resolve(node);
        let Some(part) = node
            .get(b"T")
            .map(|t| self.resolve(t))
            .and_then(|t| match t {
                Obj::Str(s) => Some(text_of(s)),
                _ => None,
            })
        else {
            return Ok(());
        };
        let name = if parent.is_empty() {
            part
        } else {
            format!("{parent}.{part}")
        };
        if let Some((values, button)) = node.get(b"V").and_then(|v| self.values(v)) {
            let size: usize = values.iter().map(|v| v.len() + 24).sum();
            let left = self.budget.get().checked_sub(size as u64);
            self.budget.set(left.ok_or(FormDataError::TooLarge)?);
            out.entries.push(Entry {
                name: name.clone(),
                values,
                button,
            });
        }
        if let Obj::Array(kids) = self.resolve(node.get(b"Kids").unwrap_or(&Obj::Null)) {
            for kid in kids {
                self.walk(kid, &name, depth + 1, seen, out)?;
            }
        }
        Ok(())
    }
}

pub fn read(bytes: &[u8]) -> Result<Read, FormDataError> {
    let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
    let start = bytes
        .iter()
        .position(|b| !is_space(*b))
        .unwrap_or(bytes.len());
    if !bytes[start..].starts_with(b"%FDF") {
        return Err(FormDataError::NotFormData);
    }
    let file = parse(bytes)?;
    let fdf = file.fdf().ok_or(FormDataError::NotFormData)?;
    let mut data = FormData::default();
    let mut seen = HashSet::new();
    if let Obj::Array(fields) = file.resolve(fdf.get(b"Fields").unwrap_or(&Obj::Null)) {
        for field in fields {
            file.walk(field, "", 0, &mut seen, &mut data)?;
        }
    }
    Ok(Read {
        data,
        extra_rows: 0,
    })
}
