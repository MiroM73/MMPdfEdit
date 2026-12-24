//! Reading the few calls of Acrobat's form scripts (#78) that the program carries out itself,
//! without a script engine: `AFNumber_Format` / `AFNumber_Keystroke`, `AFDate_FormatEx` /
//! `AFDate_KeystrokeEx` and `AFSimple_Calculate` in the `/AA` actions of a field. A script is
//! recognised only when it is exactly one such call with literal arguments; everything else is
//! [`Script::Unknown`] and never guessed. What the values then look like is in `form_format.rs`.
//!
//! Pure: `lopdf` objects in, plain data out.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lopdf::{Dictionary, Document, Object, ObjectId, StringFormat};

use crate::pdf::edit_parse::{self as parse, get};
use crate::pdf::form;
use crate::pdf::form_format::date_format_is_known;
use crate::pdf::form_sources::Sources;

/// The longest script that is read.
const MAX_SCRIPT: usize = 64 * 1024;
/// How many entries of the calculation order are read.
const MAX_ORDER: usize = 100_000;

/// The script of one action of a field.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Script<T> {
    /// No action.
    #[default]
    None,
    Known(T),
    /// Something the program does not run.
    Unknown,
}

impl<T> Script<T> {
    pub fn known(&self) -> Option<&T> {
        match self {
            Self::Known(known) => Some(known),
            _ => None,
        }
    }

    pub fn is_unknown(&self) -> bool {
        matches!(self, Self::Unknown)
    }
}

/// The arguments of `AFNumber_Format` and `AFNumber_Keystroke`.
#[derive(Clone, Debug, PartialEq)]
pub struct NumberFormat {
    pub decimals: usize,
    /// 0 `1,234.56`, 1 `1234.56`, 2 `1.234,56`, 3 `1234,56`, 4 `1'234.56`.
    pub separators: u8,
    /// 0 minus, 1 red, 2 parentheses, 3 red parentheses.
    pub negative: u8,
    pub currency: String,
    /// The currency is written before the number.
    pub prepend: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Format {
    Number(NumberFormat),
    /// The pattern of a date, such as `dd.mm.yyyy`.
    Date(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CalcOp {
    Sum,
    Product,
    Average,
    Minimum,
    Maximum,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Calculation {
    pub op: CalcOp,
    /// Full names of fields, or of nodes above fields.
    pub fields: Vec<String>,
}

/// The scripts of one widget: its own `/AA` and that of its field node.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FieldScripts {
    /// `/AA /F`.
    pub format: Script<Format>,
    /// `/AA /K`.
    pub keystroke: Script<Format>,
    /// `/AA /C`.
    pub calculate: Script<Calculation>,
    /// There is a `/AA /V`: the program runs none.
    pub validate_unknown: bool,
    /// The place of the field in the calculation order `/AcroForm /CO`.
    pub order: Option<u32>,
    /// The calculation reads something the program cannot read (`form_sources`): it is not run.
    pub unread_sources: bool,
}

impl FieldScripts {
    /// Whether any of the four actions is one the program does not run.
    pub fn any_unknown(&self) -> bool {
        self.format.is_unknown()
            || self.keystroke.is_unknown()
            || self.calculate.is_unknown()
            || self.validate_unknown
    }
}

/// A literal argument of a call.
#[derive(Clone, Debug, PartialEq)]
enum Arg {
    Str(String),
    Int(i64),
    Bool(bool),
    List(Vec<String>),
}

struct Lexer<'a> {
    rest: &'a str,
}

impl Lexer<'_> {
    fn space(&mut self) {
        self.rest = self
            .rest
            .trim_start_matches([' ', '\t', '\r', '\n', '\x0c']);
    }

    fn eat(&mut self, c: char) -> bool {
        self.space();
        match self.rest.strip_prefix(c) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }

    fn word(&mut self) -> Option<&str> {
        self.space();
        let end = self
            .rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(self.rest.len());
        let (word, rest) = self.rest.split_at(end);
        self.rest = rest;
        (!word.is_empty() && !word.starts_with(|c: char| c.is_ascii_digit())).then_some(word)
    }

    fn string(&mut self) -> Option<String> {
        self.space();
        let quote = self
            .rest
            .chars()
            .next()
            .filter(|c| matches!(c, '"' | '\''))?;
        let mut chars = self.rest[1..].chars();
        // UTF-16 units, so that `\uD83D\uDE00` is one character.
        let mut units: Vec<u16> = Vec::new();
        let push = |units: &mut Vec<u16>, c: char| {
            units.extend_from_slice(c.encode_utf16(&mut [0; 2]));
        };
        loop {
            let c = chars.next()?;
            match c {
                c if c == quote => break,
                '\r' | '\n' => return None,
                '\\' => match chars.next()? {
                    c @ ('\\' | '"' | '\'') => push(&mut units, c),
                    'n' => push(&mut units, '\n'),
                    'r' => push(&mut units, '\r'),
                    't' => push(&mut units, '\t'),
                    kind @ ('u' | 'x') => {
                        let digits = if kind == 'u' { 4 } else { 2 };
                        let mut value = 0;
                        for _ in 0..digits {
                            value = value * 16 + chars.next()?.to_digit(16)?;
                        }
                        units.push(u16::try_from(value).ok()?);
                    }
                    first @ '0'..='7' => {
                        let mut value = first.to_digit(8)?;
                        for _ in 0..2 {
                            let Some(next) = chars.clone().next().and_then(|c| c.to_digit(8))
                            else {
                                break;
                            };
                            if value * 8 + next > 255 {
                                break;
                            }
                            value = value * 8 + next;
                            chars.next();
                        }
                        units.push(u16::try_from(value).ok()?);
                    }
                    _ => return None,
                },
                c => push(&mut units, c),
            }
        }
        self.rest = chars.as_str();
        String::from_utf16(&units).ok()
    }

    /// Strings separated by commas, up to `close`.
    fn strings(&mut self, close: char) -> Option<Vec<String>> {
        let mut list = Vec::new();
        if self.eat(close) {
            return Some(list);
        }
        loop {
            list.push(self.string()?);
            if self.eat(close) {
                return Some(list);
            }
            if !self.eat(',') {
                return None;
            }
        }
    }

    fn argument(&mut self) -> Option<Arg> {
        self.space();
        let first = self.rest.chars().next()?;
        match first {
            '"' | '\'' => self.string().map(Arg::Str),
            '[' => {
                self.eat('[');
                self.strings(']').map(Arg::List)
            }
            '+' | '-' | '0'..='9' => {
                let digits = self.rest[1..]
                    .find(|c: char| !c.is_ascii_digit())
                    .map_or(self.rest.len(), |at| at + 1);
                let (number, rest) = self.rest.split_at(digits);
                // `1.5`, `0x1` and `1e3` are no whole numbers of ours.
                if rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '.' || c == '_') {
                    return None;
                }
                self.rest = rest;
                number.parse().ok().map(Arg::Int)
            }
            _ => match self.word()? {
                "true" => Some(Arg::Bool(true)),
                "false" => Some(Arg::Bool(false)),
                "new" => {
                    if self.word()? != "Array" || !self.eat('(') {
                        return None;
                    }
                    self.strings(')').map(Arg::List)
                }
                _ => None,
            },
        }
    }
}

/// The name and the arguments of a script that is exactly one call, with an optional `;`.
fn call(script: &str) -> Option<(String, Vec<Arg>)> {
    let mut lexer = Lexer { rest: script };
    let name = lexer.word()?.to_owned();
    if !lexer.eat('(') {
        return None;
    }
    let mut arguments = Vec::new();
    if !lexer.eat(')') {
        loop {
            arguments.push(lexer.argument()?);
            if lexer.eat(')') {
                break;
            }
            if !lexer.eat(',') {
                return None;
            }
        }
    }
    lexer.eat(';');
    lexer.space();
    lexer.rest.is_empty().then_some((name, arguments))
}

fn number_format(arguments: &[Arg]) -> Option<NumberFormat> {
    let [
        Arg::Int(decimals),
        Arg::Int(separators),
        Arg::Int(negative),
        Arg::Int(_),
        Arg::Str(currency),
        prepend,
    ] = arguments
    else {
        return None;
    };
    let prepend = match prepend {
        Arg::Bool(value) => *value,
        Arg::Int(0) => false,
        Arg::Int(1) => true,
        _ => return None,
    };
    let within = |value: i64, max: i64| (0..=max).contains(&value).then_some(value);
    Some(NumberFormat {
        decimals: within(*decimals, 10)? as usize,
        separators: within(*separators, 4)? as u8,
        negative: within(*negative, 3)? as u8,
        currency: currency.clone(),
        prepend,
    })
}

/// The format of an `/F` script (`keystroke` false) or a `/K` script.
fn parse_format(script: &str, keystroke: bool) -> Option<Format> {
    let (name, arguments) = call(script)?;
    let (number, date) = if keystroke {
        ("AFNumber_Keystroke", "AFDate_KeystrokeEx")
    } else {
        ("AFNumber_Format", "AFDate_FormatEx")
    };
    if name == number {
        return number_format(&arguments).map(Format::Number);
    }
    match arguments.as_slice() {
        [Arg::Str(pattern)] if name == date && date_format_is_known(pattern) => {
            Some(Format::Date(pattern.clone()))
        }
        _ => None,
    }
}

fn parse_calculation(script: &str) -> Option<Calculation> {
    let (name, arguments) = call(script)?;
    if name != "AFSimple_Calculate" {
        return None;
    }
    let [Arg::Str(op), fields] = arguments.as_slice() else {
        return None;
    };
    let op = match op.as_str() {
        "SUM" => CalcOp::Sum,
        "PRD" => CalcOp::Product,
        "AVG" => CalcOp::Average,
        "MIN" => CalcOp::Minimum,
        "MAX" => CalcOp::Maximum,
        _ => return None,
    };
    let fields: Vec<String> = match fields {
        Arg::List(list) => list.clone(),
        Arg::Str(list) => list.split(',').map(|name| name.trim().to_owned()).collect(),
        _ => return None,
    };
    let named = !fields.is_empty() && fields.iter().all(|name| !name.is_empty());
    named.then_some(Calculation { op, fields })
}

/// The text of the `/JS` of a JavaScript action that is alone (no `/Next`).
fn script_of(doc: &Document, action: &Object) -> Option<String> {
    let action = parse::resolve(doc, action)?.as_dict().ok()?;
    if action.get(b"S").ok()?.as_name().ok()? != b"JavaScript" || action.has(b"Next") {
        return None;
    }
    let bytes = match get(doc, action, b"JS")? {
        Object::String(bytes, _) => bytes.clone(),
        Object::Stream(stream) if stream.dict.has(b"Filter") => {
            stream.decompressed_content_with_limit(MAX_SCRIPT).ok()?
        }
        Object::Stream(stream) => stream.content.clone(),
        _ => return None,
    };
    if bytes.len() > MAX_SCRIPT {
        return None;
    }
    lopdf::decode_text_string(&Object::String(bytes, StringFormat::Literal)).ok()
}

/// The `/AA` of a widget or a field node.
fn actions<'a>(doc: &'a Document, dict: &'a Dictionary) -> Option<&'a Dictionary> {
    get(doc, dict, b"AA")?.as_dict().ok()
}

/// The script of the action `key` of the widget and of its field node: when both have one they have
/// to say the same.
fn joined<T: PartialEq>(
    doc: &Document,
    places: &[&Dictionary],
    key: &[u8],
    read: impl Fn(&str) -> Option<T>,
) -> Script<T> {
    let mut found = places
        .iter()
        .filter_map(|dict| actions(doc, dict)?.get(key).ok())
        .map(
            |action| match script_of(doc, action).and_then(|s| read(&s)) {
                Some(known) => Script::Known(known),
                None => Script::Unknown,
            },
        );
    let Some(first) = found.next() else {
        return Script::None;
    };
    if found.all(|other| other == first) {
        first
    } else {
        Script::Unknown
    }
}

/// The scripts of the widget `widget`, whose field node is `node` (`None`: the widget is the field).
/// Nodes further up are not asked. `None` when there is no script of these four.
pub fn read(
    doc: &Document,
    widget: &Dictionary,
    node: Option<&Dictionary>,
) -> Option<Arc<FieldScripts>> {
    let places: Vec<&Dictionary> = std::iter::once(widget).chain(node).collect();
    if places.iter().all(|d| !d.has(b"AA")) {
        return None;
    }
    let scripts = FieldScripts {
        format: joined(doc, &places, b"F", |s| parse_format(s, false)),
        keystroke: joined(doc, &places, b"K", |s| parse_format(s, true)),
        calculate: joined(doc, &places, b"C", parse_calculation),
        validate_unknown: places
            .iter()
            .any(|d| actions(doc, d).is_some_and(|a| a.has(b"V"))),
        order: None,
        unread_sources: false,
    };
    (scripts != FieldScripts::default()).then(|| Arc::new(scripts))
}

/// The calculation order `/AcroForm /CO`: the field node and its first position.
pub fn order_map(doc: &Document) -> HashMap<ObjectId, u32> {
    let mut map = HashMap::new();
    let entries = form::acro_form(doc)
        .and_then(|acro| get(doc, acro, b"CO"))
        .and_then(|o| o.as_array().ok());
    for (at, entry) in entries.into_iter().flatten().take(MAX_ORDER).enumerate() {
        if let Ok(id) = entry.as_reference() {
            map.entry(id).or_insert(at as u32);
        }
    }
    map
}

fn is_javascript(doc: &Document, value: &Object) -> bool {
    parse::resolve(doc, value)
        .and_then(|o| o.as_dict().ok())
        .and_then(|d| d.get(b"S").ok()?.as_name().ok())
        .is_some_and(|name| name == b"JavaScript")
}

fn name_is(dict: &Dictionary, key: &[u8], name: &[u8]) -> bool {
    dict.get(key)
        .and_then(Object::as_name)
        .is_ok_and(|n| n == name)
}

/// What the scripts of the fields that the program runs explain.
#[derive(Default)]
struct Explained {
    /// Widgets and field nodes whose `/AA` is run as a whole.
    nodes: HashSet<ObjectId>,
    /// Action objects of those.
    actions: HashSet<ObjectId>,
    /// Field nodes that the program calculates.
    calculated: HashSet<ObjectId>,
}

/// Looks at the widgets the program knows: `false` when one has a script it does not run.
fn explain(doc: &Document, order: &HashMap<ObjectId, u32>, out: &mut Explained) -> bool {
    // Read only when a field is calculated.
    let mut sources = None;
    for (&id, object) in &doc.objects {
        let Ok(dict) = object.as_dict() else {
            continue;
        };
        if !name_is(dict, b"Subtype", b"Widget") {
            continue;
        }
        let node_id = form::parent_node(dict);
        let node = node_id.and_then(|id| doc.get_dictionary(id).ok());
        if !dict.has(b"AA") && node.is_none_or(|n| !n.has(b"AA")) {
            continue;
        }
        let shown = get(doc, dict, b"F")
            .and_then(|o| o.as_i64().ok())
            .is_none_or(|f| f & (parse::HIDDEN | parse::NO_VIEW) == 0);
        let chain = form::chain(doc, dict);
        let kind = form::inherited(doc, &chain, b"FT").and_then(|o| o.as_name().ok());
        let ff = form::inherited(doc, &chain, b"Ff")
            .and_then(|o| parse::number(doc, o))
            .map_or(0, |v| v as i64);
        let text = kind == Some(b"Tx");
        let editable = kind == Some(b"Ch") && ff & form::COMBO != 0 && ff & form::EDIT != 0;
        // A field without a widget the program shows runs nothing.
        if !shown || !(text || editable) {
            return false;
        }
        for place in std::iter::once((Some(id), dict)).chain(node.map(|n| (node_id, n))) {
            let Some(actions) = actions(doc, place.1) else {
                if place.1.has(b"AA") {
                    return false;
                }
                continue;
            };
            for (key, action) in actions.iter() {
                if !matches!(key.as_slice(), b"F" | b"K" | b"C") {
                    return false;
                }
                if let Ok(action) = action.as_reference() {
                    out.actions.insert(action);
                }
            }
            out.nodes.extend(place.0);
        }
        let Some(scripts) = read(doc, dict, node) else {
            continue;
        };
        if scripts.any_unknown() {
            return false;
        }
        if let Some(calculation) = scripts.calculate.known() {
            let field = node_id.unwrap_or(id);
            let sources = sources.get_or_insert_with(|| Sources::read(doc));
            if !text || !order.contains_key(&field) || !sources.complete(calculation) {
                return false;
            }
            out.calculated.insert(field);
        }
    }
    true
}

/// Whether a document with a form has scripts that the program does not run (#76, #78): document
/// JavaScript, actions of the catalog or the pages, a JavaScript action of a link or button, any
/// action of a field other than a recognised format, keystroke or calculation, or a calculation
/// order with a field that is not calculated. Linear in the size of the document.
pub fn has_unrun_scripts(doc: &Document) -> bool {
    // Scripts of a document without a form (a link that runs one) are not this note's business.
    let (Ok(catalog), Some(acro)) = (doc.catalog(), form::acro_form(doc)) else {
        return false;
    };
    let names_js = get(doc, catalog, b"Names")
        .and_then(|o| o.as_dict().ok())
        .is_some_and(|names| names.has(b"JavaScript"));
    if names_js || catalog.has(b"AA") {
        return true;
    }
    let order = order_map(doc);
    let mut explained = Explained::default();
    if !explain(doc, &order, &mut explained) {
        return true;
    }
    let listed = get(doc, acro, b"CO").and_then(|o| o.as_array().ok());
    let all_calculated = listed.into_iter().flatten().all(|entry| {
        entry
            .as_reference()
            .is_ok_and(|id| explained.calculated.contains(&id))
    });
    if !all_calculated {
        return true;
    }
    doc.objects.iter().any(|(id, object)| {
        let dict = match object {
            Object::Dictionary(dict) => dict,
            Object::Stream(stream) => &stream.dict,
            _ => return false,
        };
        if name_is(dict, b"S", b"JavaScript") && !explained.actions.contains(id) {
            return true;
        }
        let run = [b"A".as_slice(), b"OpenAction", b"Next", b"PA"]
            .iter()
            .filter_map(|key| dict.get(key).ok())
            .any(|value| match parse::resolve(doc, value) {
                Some(Object::Array(list)) => list.iter().any(|a| is_javascript(doc, a)),
                _ => is_javascript(doc, value),
            });
        if run {
            return true;
        }
        if !dict.has(b"AA") || explained.nodes.contains(id) {
            return false;
        }
        name_is(dict, b"Subtype", b"Widget")
            || actions(doc, dict).is_some_and(|a| a.iter().any(|(_, v)| is_javascript(doc, v)))
    })
}

#[cfg(test)]
#[path = "form_script_tests.rs"]
mod tests;
