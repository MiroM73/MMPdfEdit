//! Form data as CSV (#123): a header row of the field names and one row of values, UTF-8 with a
//! byte order mark, commas, CRLF, quoted as RFC 4180 says. Several values of a list box are one
//! cell, joined by a newline. The reader takes a comma, a semicolon or a tab (the one the header
//! row has most of outside quotes) and uses the first row of values; the others are counted.
//! Values are never changed to keep a spreadsheet from taking them as formulas: data must come back
//! as it went out (the documentation says so).

use super::formdata::{Entry, FormData, FormDataError, MAX_FIELDS, Read};

const BOM: &str = "\u{feff}";

pub fn write(data: &FormData) -> Vec<u8> {
    let entries = &data.entries[..data.entries.len().min(MAX_FIELDS)];
    let mut out = String::from(BOM);
    if entries.is_empty() {
        return out.into_bytes();
    }
    for (i, entry) in entries.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        cell(&mut out, &entry.name, false);
    }
    out.push_str("\r\n");
    // A row with one empty cell would be an empty line.
    let lone = entries.len() == 1;
    for (i, entry) in entries.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        cell(&mut out, &entry.values.join("\n"), lone);
    }
    out.push_str("\r\n");
    out.into_bytes()
}

fn cell(out: &mut String, text: &str, always: bool) {
    if always || text.contains([',', ';', '\t', '"', '\r', '\n']) {
        out.push('"');
        out.push_str(&text.replace('"', "\"\""));
        out.push('"');
    } else {
        out.push_str(text);
    }
}

/// The delimiter of a file: the most frequent of `,` `;` tab in the first row outside quotes (a
/// tie goes to the comma, an empty row to the comma).
fn delimiter(text: &str) -> char {
    let (mut commas, mut semicolons, mut tabs) = (0usize, 0usize, 0usize);
    let mut quoted = false;
    for c in text.chars() {
        match c {
            '"' => quoted = !quoted,
            '\r' | '\n' if !quoted => break,
            ',' if !quoted => commas += 1,
            ';' if !quoted => semicolons += 1,
            '\t' if !quoted => tabs += 1,
            _ => {}
        }
    }
    if commas >= semicolons && commas >= tabs {
        ','
    } else if semicolons >= tabs {
        ';'
    } else {
        '\t'
    }
}

/// The records of a file, one after the other.
struct Records<'a> {
    chars: std::iter::Peekable<std::str::Chars<'a>>,
    delimiter: char,
}

impl Records<'_> {
    /// The next record; `Ok(None)` at the end. Empty lines are no record.
    fn next_record(&mut self) -> Result<Option<Vec<String>>, FormDataError> {
        // Empty lines before a record.
        while matches!(self.chars.peek(), Some('\r' | '\n')) {
            self.chars.next();
        }
        if self.chars.peek().is_none() {
            return Ok(None);
        }
        let mut row = Vec::new();
        let mut field = String::new();
        loop {
            match self.chars.next() {
                None => {
                    row.push(field);
                    break;
                }
                Some('"') if field.is_empty() => loop {
                    match self.chars.next() {
                        None => return Err(FormDataError::NotFormData),
                        Some('"') if self.chars.peek() == Some(&'"') => {
                            self.chars.next();
                            field.push('"');
                        }
                        Some('"') => break,
                        Some(c) => field.push(c),
                    }
                },
                Some(c) if c == self.delimiter => {
                    row.push(std::mem::take(&mut field));
                    if row.len() > MAX_FIELDS {
                        return Err(FormDataError::TooLarge);
                    }
                }
                Some('\r') => {
                    if self.chars.peek() == Some(&'\n') {
                        self.chars.next();
                    }
                    row.push(field);
                    break;
                }
                Some('\n') => {
                    row.push(field);
                    break;
                }
                Some(c) => field.push(c),
            }
        }
        Ok(Some(row))
    }
}

/// The header row of a file and the reader of its rows of values.
struct Opened<'a> {
    header: Vec<String>,
    records: Records<'a>,
}

fn open(bytes: &[u8]) -> Result<Opened<'_>, FormDataError> {
    let text = std::str::from_utf8(bytes).map_err(|_| FormDataError::NotFormData)?;
    let text = text.strip_prefix(BOM).unwrap_or(text);
    let mut records = Records {
        chars: text.chars().peekable(),
        delimiter: delimiter(text),
    };
    let header = records.next_record()?.ok_or(FormDataError::NotFormData)?;
    Ok(Opened { header, records })
}

/// The values of one row as the entries of a form, named by the header; a short row is padded with
/// empty cells, cells beyond the header are not used.
pub fn row_data(header: &[String], row: &[String]) -> FormData {
    let entries = header
        .iter()
        .enumerate()
        .map(|(i, name)| Entry {
            name: name.clone(),
            values: vec![row.get(i).cloned().unwrap_or_default()],
            button: false,
        })
        .collect();
    FormData { entries }
}

/// A whole file: the header row and every row of values (`NoValues` when there is none).
#[derive(Debug, PartialEq, Eq)]
pub struct Table {
    pub header: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

pub fn read_table(bytes: &[u8]) -> Result<Table, FormDataError> {
    let Opened {
        header,
        mut records,
    } = open(bytes)?;
    let mut rows = Vec::new();
    while let Some(row) = records.next_record()? {
        rows.push(row);
    }
    if rows.is_empty() {
        return Err(FormDataError::NoValues);
    }
    Ok(Table { header, rows })
}

/// The first row of values; the others are only counted, none is kept.
pub fn read(bytes: &[u8]) -> Result<Read, FormDataError> {
    let Opened {
        header,
        mut records,
    } = open(bytes)?;
    let row = records.next_record()?.ok_or(FormDataError::NoValues)?;
    let mut extra_rows = 0;
    while records.next_record()?.is_some() {
        extra_rows += 1;
    }
    Ok(Read {
        data: row_data(&header, &row),
        extra_rows,
    })
}
