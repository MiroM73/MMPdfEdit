//! Reading a content stream strictly (#108). `lopdf` drops an unreadable rest of a stream without a
//! word (and its strict variant does not say where an operator was); here everything that is not
//! plain PDF syntax is an error, and the page becomes a picture.
//!
//! The operators that stay are written **with the bytes they were read from**, so nothing is
//! rounded or encoded in another way. Comments are the exception: they never reach the output.

use std::ops::Range;

/// What cannot be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bad;

/// The largest number: readers keep them as 32 bit.
const MAX_NUMBER: f64 = 2_000_000_000.0;
/// PDFium cuts longer strings, and longer names, numbers and operators.
const MAX_STRING: usize = 32_767;
const MAX_WORD: usize = 250;
const MAX_DEPTH: usize = 32;
/// More operands than any operator has (`scn` takes up to 33 with a pattern name).
const MAX_OPERANDS: usize = 64;
/// The most values the operands of one operator may make, items of lists and dictionaries counted
/// (as `edit_parse::MAX_OPERATION_VALUES`).
const MAX_VALUES: usize = crate::pdf::edit_parse::MAX_OPERATION_VALUES;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(f64),
    Text(Vec<u8>),
    Name(Vec<u8>),
    List(Vec<Value>),
    Dict(Vec<(Vec<u8>, Value)>),
}

impl Value {
    pub fn number(&self) -> Option<f64> {
        match self {
            Value::Number(v) => Some(*v),
            _ => None,
        }
    }

    pub fn name(&self) -> Option<&[u8]> {
        match self {
            Value::Name(n) => Some(n),
            _ => None,
        }
    }

    pub fn has_text(&self) -> bool {
        match self {
            Value::Text(_) => true,
            Value::List(items) => items.iter().any(Value::has_text),
            Value::Dict(items) => items.iter().any(|(_, v)| v.has_text()),
            _ => false,
        }
    }

    pub fn write(&self, out: &mut Vec<u8>) {
        match self {
            Value::Null => out.extend_from_slice(b"null"),
            Value::Bool(v) => out.extend_from_slice(if *v { b"true" } else { b"false" }),
            // The shortest text that reads back as the same number; never with an exponent.
            Value::Number(v) => out.extend_from_slice(v.to_string().as_bytes()),
            Value::Text(bytes) => write_hex(bytes, out),
            Value::Name(name) => write_name(name, out),
            Value::List(items) => {
                out.push(b'[');
                for item in items {
                    item.write(out);
                    out.push(b' ');
                }
                out.push(b']');
            }
            Value::Dict(items) => {
                out.extend_from_slice(b"<<");
                for (key, value) in items {
                    write_name(key, out);
                    out.push(b' ');
                    value.write(out);
                    out.push(b' ');
                }
                out.extend_from_slice(b">>");
            }
        }
    }
}

/// A number we worked out, with seven decimals at most.
pub fn number(v: f64) -> String {
    let text = format!("{v:.7}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    match text {
        "" | "-" | "-0" => "0".into(),
        _ => text.into(),
    }
}

pub fn write_hex(bytes: &[u8], out: &mut Vec<u8>) {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    out.push(b'<');
    for b in bytes {
        out.push(DIGITS[usize::from(b >> 4)]);
        out.push(DIGITS[usize::from(b & 15)]);
    }
    out.push(b'>');
}

pub fn write_name(name: &[u8], out: &mut Vec<u8>) {
    out.push(b'/');
    for &b in name {
        if b.is_ascii_graphic() && is_regular(b) && b != b'#' {
            out.push(b);
        } else {
            out.extend_from_slice(format!("#{b:02X}").as_bytes());
        }
    }
}

/// An operator with its operands.
#[derive(Debug)]
pub struct Op {
    pub name: Vec<u8>,
    pub operands: Vec<Value>,
    /// The bytes from the first operand to the end of the operator.
    raw: Range<usize>,
    /// There is a comment among them.
    commented: bool,
}

impl Op {
    /// The operands when there are exactly `N`, all of them numbers.
    pub fn numbers<const N: usize>(&self) -> Option<[f64; N]> {
        if self.operands.len() != N {
            return None;
        }
        let mut out = [0.0; N];
        for (slot, value) in out.iter_mut().zip(&self.operands) {
            *slot = value.number()?;
        }
        Some(out)
    }

    /// The operand when it is a single name. Of several some programs take the first and others
    /// the last.
    pub fn name_operand(&self) -> Option<&[u8]> {
        match &self.operands[..] {
            [Value::Name(name)] => Some(name),
            _ => None,
        }
    }

    /// The operator as it was read, followed by a line break.
    pub fn write(&self, source: &[u8], out: &mut Vec<u8>) {
        if self.commented {
            for value in &self.operands {
                value.write(out);
                out.push(b' ');
            }
            out.extend_from_slice(&self.name);
        } else {
            out.extend_from_slice(&source[self.raw.clone()]);
        }
        out.push(b'\n');
    }
}

pub fn is_space(b: u8) -> bool {
    matches!(b, 0 | 9 | 10 | 12 | 13 | 32)
}

fn is_delimiter(b: u8) -> bool {
    matches!(
        b,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

pub fn is_regular(b: u8) -> bool {
    !is_space(b) && !is_delimiter(b)
}

enum Token {
    Value(Value),
    Word(Vec<u8>),
    ListEnd,
    DictEnd,
    End,
}

pub struct Lexer<'a> {
    bytes: &'a [u8],
    at: usize,
    comment: bool,
    /// The values read since the last operator began.
    values: usize,
}

impl<'a> Lexer<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Lexer {
            bytes,
            at: 0,
            comment: false,
            values: 0,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn skip_space(&mut self) {
        while let Some(b) = self.peek() {
            if is_space(b) {
                self.at += 1;
            } else if b == b'%' {
                self.comment = true;
                while self.peek().is_some_and(|b| b != b'\n' && b != b'\r') {
                    self.at += 1;
                }
            } else {
                return;
            }
        }
    }

    /// The next operator; `None` at the end. Operands that no operator follows are dropped.
    pub fn next_op(&mut self) -> Result<Option<Op>, Bad> {
        let mut operands = Vec::new();
        self.values = 0;
        self.skip_space();
        self.comment = false;
        let start = self.at;
        loop {
            match self.token(0)? {
                Token::Value(value) => operands.push(value),
                Token::Word(name) => {
                    return Ok(Some(Op {
                        name,
                        operands,
                        raw: start..self.at,
                        commented: self.comment,
                    }));
                }
                Token::End => return Ok(None),
                Token::ListEnd | Token::DictEnd => return Err(Bad),
            }
            if operands.len() > MAX_OPERANDS {
                return Err(Bad);
            }
        }
    }

    fn token(&mut self, depth: usize) -> Result<Token, Bad> {
        if depth > MAX_DEPTH {
            return Err(Bad);
        }
        self.skip_space();
        let Some(b) = self.peek() else {
            return Ok(Token::End);
        };
        let value = match b {
            b'(' => Value::Text(self.literal()?),
            b'/' => Value::Name(self.name()?),
            b'[' => {
                self.at += 1;
                let mut items = Vec::new();
                loop {
                    match self.token(depth + 1)? {
                        Token::Value(v) => items.push(v),
                        Token::ListEnd => break,
                        _ => return Err(Bad),
                    }
                }
                Value::List(items)
            }
            b']' => {
                self.at += 1;
                return Ok(Token::ListEnd);
            }
            b'<' if self.bytes.get(self.at + 1) == Some(&b'<') => {
                self.at += 2;
                let mut items = Vec::new();
                loop {
                    match self.token(depth + 1)? {
                        Token::Value(Value::Name(key)) => match self.token(depth + 1)? {
                            Token::Value(v) => items.push((key, v)),
                            _ => return Err(Bad),
                        },
                        Token::DictEnd => break,
                        _ => return Err(Bad),
                    }
                }
                Value::Dict(items)
            }
            b'<' => Value::Text(self.hex()?),
            b'>' if self.bytes.get(self.at + 1) == Some(&b'>') => {
                self.at += 2;
                return Ok(Token::DictEnd);
            }
            b if is_delimiter(b) => return Err(Bad),
            _ => {
                let token = self.word()?;
                if matches!(token, Token::Value(_)) {
                    self.count()?;
                }
                return Ok(token);
            }
        };
        self.count()?;
        Ok(Token::Value(value))
    }

    fn count(&mut self) -> Result<(), Bad> {
        self.values += 1;
        if self.values > MAX_VALUES {
            return Err(Bad);
        }
        Ok(())
    }

    fn word(&mut self) -> Result<Token, Bad> {
        let start = self.at;
        while self.peek().is_some_and(is_regular) {
            self.at += 1;
        }
        let word = &self.bytes[start..self.at];
        if word.len() > MAX_WORD || word.iter().any(|b| !b.is_ascii_graphic()) {
            return Err(Bad);
        }
        Ok(match word {
            b"true" => Token::Value(Value::Bool(true)),
            b"false" => Token::Value(Value::Bool(false)),
            b"null" => Token::Value(Value::Null),
            [b'0'..=b'9' | b'+' | b'-' | b'.', ..] => Token::Value(Value::Number(parse(word)?)),
            _ => Token::Word(word.to_vec()),
        })
    }

    fn name(&mut self) -> Result<Vec<u8>, Bad> {
        self.at += 1;
        let start = self.at;
        let mut out = Vec::new();
        while let Some(b) = self.peek().filter(|&b| is_regular(b)) {
            // PDFium takes these two for white space.
            if matches!(b, 0x80 | 0xFF) {
                return Err(Bad);
            }
            self.at += 1;
            if b == b'#' {
                let digit = |at: usize| {
                    let d = self.bytes.get(at).copied()?;
                    char::from(d).to_digit(16)
                };
                let (Some(high), Some(low)) = (digit(self.at), digit(self.at + 1)) else {
                    return Err(Bad);
                };
                out.push((high * 16 + low) as u8);
                self.at += 2;
            } else {
                out.push(b);
            }
        }
        if self.at - start > MAX_WORD {
            return Err(Bad);
        }
        Ok(out)
    }

    fn literal(&mut self) -> Result<Vec<u8>, Bad> {
        self.at += 1;
        let mut out = Vec::new();
        let mut depth = 0usize;
        loop {
            let b = self.peek().ok_or(Bad)?;
            self.at += 1;
            match b {
                b'(' => {
                    depth += 1;
                    out.push(b);
                }
                b')' if depth == 0 => break,
                b')' => {
                    depth -= 1;
                    out.push(b);
                }
                // The specification makes one line feed of a raw line break, some readers keep
                // it: as codes of glyphs that is not the same text.
                b'\r' => return Err(Bad),
                b'\\' => {
                    let e = self.peek().ok_or(Bad)?;
                    self.at += 1;
                    match e {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'\n' => {}
                        b'\r' => {
                            if self.peek() == Some(b'\n') {
                                self.at += 1;
                            }
                        }
                        b'0'..=b'7' => {
                            let mut code = u32::from(e - b'0');
                            for _ in 0..2 {
                                let Some(d @ b'0'..=b'7') = self.peek() else {
                                    break;
                                };
                                code = code * 8 + u32::from(d - b'0');
                                self.at += 1;
                            }
                            out.push(code as u8);
                        }
                        other => out.push(other),
                    }
                }
                _ => out.push(b),
            }
            if out.len() > MAX_STRING {
                return Err(Bad);
            }
        }
        Ok(out)
    }

    fn hex(&mut self) -> Result<Vec<u8>, Bad> {
        self.at += 1;
        let mut out = Vec::new();
        let mut high: Option<u8> = None;
        loop {
            let b = self.peek().ok_or(Bad)?;
            self.at += 1;
            if b == b'>' {
                break;
            }
            if is_space(b) {
                continue;
            }
            let digit = char::from(b).to_digit(16).ok_or(Bad)? as u8;
            match high.take() {
                Some(h) => out.push(h * 16 + digit),
                None => high = Some(digit),
            }
            if out.len() > MAX_STRING {
                return Err(Bad);
            }
        }
        if let Some(h) = high {
            out.push(h * 16);
        }
        Ok(out)
    }

    /// After the operator `BI`: the dictionary of an inline picture. Its data start where the
    /// reader stands afterwards.
    pub fn inline_dict(&mut self) -> Result<Vec<(Vec<u8>, Value)>, Bad> {
        let mut items = Vec::new();
        self.comment = false;
        loop {
            match self.token(0)? {
                Token::Value(Value::Name(key)) => match self.token(0)? {
                    Token::Value(v) => items.push((key, v)),
                    _ => return Err(Bad),
                },
                Token::Word(word) if word == b"ID" => break,
                _ => return Err(Bad),
            }
            if items.len() > MAX_OPERANDS {
                return Err(Bad);
            }
        }
        // One white space ends `ID`. The bytes are kept as they are, so no comment may be there.
        if self.comment || !self.peek().is_some_and(is_space) {
            return Err(Bad);
        }
        self.at += 1;
        Ok(items)
    }

    /// The rest of the stream, for finding the end of the data of an inline picture.
    pub fn rest(&self) -> &'a [u8] {
        &self.bytes[self.at..]
    }

    /// Goes over `length` bytes of data and the `EI` that has to follow; the data.
    pub fn inline_data(&mut self, length: usize) -> Result<&'a [u8], Bad> {
        let data = self.rest().get(..length).ok_or(Bad)?;
        self.at += length;
        while self.peek().is_some_and(is_space) {
            self.at += 1;
        }
        let rest = self.rest();
        if !rest.starts_with(b"EI") || rest.get(2).copied().is_some_and(is_regular) {
            return Err(Bad);
        }
        self.at += 2;
        Ok(data)
    }
}

/// A number as PDF writes it: a sign, digits and one point. What programs read in different ways
/// (`--1`, `1-2`, `1.2.3`) is refused.
fn parse(word: &[u8]) -> Result<f64, Bad> {
    let digits = match word {
        [b'+' | b'-', rest @ ..] => rest,
        all => all,
    };
    let points = digits.iter().filter(|&&b| b == b'.').count();
    let count = digits.iter().filter(|b| b.is_ascii_digit()).count();
    if points > 1 || count == 0 || points + count != digits.len() {
        return Err(Bad);
    }
    std::str::from_utf8(word)
        .ok()
        .and_then(|text| text.parse::<f64>().ok())
        .filter(|v| v.abs() <= MAX_NUMBER)
        .ok_or(Bad)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ops(text: &[u8]) -> Result<Vec<Op>, Bad> {
        let mut lexer = Lexer::new(text);
        let mut list = Vec::new();
        while let Some(op) = lexer.next_op()? {
            list.push(op);
        }
        Ok(list)
    }

    #[test]
    fn operators_stay_as_they_were_written() {
        let text = b"q 0.10 0 0 -.5 +3. 7 cm\n[(a\\)b(c))-20.50<4 1 4>]TJ /F#31 12 Tf";
        let list = ops(text).unwrap();
        assert_eq!(list.len(), 4);
        assert_eq!(
            list[1].numbers::<6>(),
            Some([0.1, 0.0, 0.0, -0.5, 3.0, 7.0])
        );
        let Value::List(items) = &list[2].operands[0] else {
            panic!()
        };
        assert_eq!(items[0], Value::Text(b"a)b(c)".to_vec()));
        assert_eq!(items[2], Value::Text(b"A@".to_vec()));
        assert_eq!(list[3].operands[0].name(), Some(&b"F1"[..]));
        let mut out = Vec::new();
        list.iter().for_each(|op| op.write(text, &mut out));
        assert_eq!(
            out,
            b"q\n0.10 0 0 -.5 +3. 7 cm\n[(a\\)b(c))-20.50<4 1 4>]TJ\n/F#31 12 Tf\n"
        );
    }

    #[test]
    fn a_comment_never_reaches_the_output() {
        let text = b"% SECRET\n1 0 0 % SECRET\r rg [(a) % SECRET\n 1.25] TJ % SECRET";
        let mut out = Vec::new();
        for op in ops(text).unwrap() {
            op.write(text, &mut out);
        }
        assert_eq!(out, b"1 0 0 rg\n[<61> 1.25 ] TJ\n");
    }

    #[test]
    fn what_is_no_plain_syntax_is_refused() {
        for bad in [
            &b"(open Tj"[..],
            b"[1 2 TJ",
            b"<4x> Tj",
            b"--1 0 Td",
            b"1.2.3 w",
            b"12abc",
            b") Tj",
            b"<< /A >> BDC",
            b"\x80 q",
            b"{ } q",
            b"99999999999 w",
        ] {
            assert!(ops(bad).is_err(), "{:?}", String::from_utf8_lossy(bad));
        }
        assert!(ops(&b"[".repeat(5000)).is_err());
    }

    #[test]
    fn numbers_we_work_out_have_no_exponent() {
        assert_eq!(number(-0.00000001), "0");
        assert_eq!(number(1234.5), "1234.5");
        assert_eq!(number(-100.0), "-100");
    }
}
