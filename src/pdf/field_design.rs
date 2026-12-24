//! How a form field is made (#122): what its properties window shows besides the name, the kind and
//! the value – tooltip, font, colours, border – as it is read from a widget and written into one.
//!
//! Filling a field never touches this. Writing changes only the keys whose property changed, so what
//! another program wrote (a dashed border, a font of its own) stays when the field is only moved.

use lopdf::{Dictionary, Document, Object, dictionary};

use crate::pdf::annot::{Access, Field, FieldKind};
use crate::pdf::edit_parse::{self as parse, get, number};
use crate::pdf::field_lock::Blocked;
use crate::pdf::form;
use crate::pdf::form_script::FieldScripts;

/// The font family other programs draw the value with: the name of the font in `/DA`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum FormFont {
    #[default]
    Helvetica,
    Times,
    Courier,
    /// A font of the file, by its name in the resources; it is kept.
    Other(String),
}

impl FormFont {
    /// The fonts a new field can have: the name in `/DR` and the standard font it stands for.
    pub const STANDARD: [(&'static str, &'static str); 3] = [
        ("Helv", "Helvetica"),
        ("TiRo", "Times-Roman"),
        ("Cour", "Courier"),
    ];

    pub fn resource(&self) -> &str {
        match self {
            Self::Helvetica => Self::STANDARD[0].0,
            Self::Times => Self::STANDARD[1].0,
            Self::Courier => Self::STANDARD[2].0,
            Self::Other(name) => name,
        }
    }

    fn named(name: &str) -> Self {
        match name {
            "Helv" => Self::Helvetica,
            "TiRo" => Self::Times,
            "Cour" => Self::Courier,
            other => Self::Other(other.to_owned()),
        }
    }
}

/// What a push button does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ButtonAction {
    #[default]
    None,
    /// Opens a web page.
    Uri(String),
    /// Resets the form.
    Reset,
    /// Something else the file says (a script, sending the form); it is kept.
    Kept,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FieldDesign {
    /// `/TU`, empty without one.
    pub tooltip: String,
    pub read_only: bool,
    /// `/Q`: 0 left, 1 centred, 2 right.
    pub align: u8,
    pub font: FormFont,
    /// `/BaseFont` of the font behind [`FormFont::Other`] in the form's resources (#211): which
    /// installed font draws the value. From the file, so any text; `None` without one.
    pub base_font: Option<String>,
    /// 0 = fits the field.
    pub size: f32,
    pub color: [u8; 3],
    pub background: Option<[u8; 3]>,
    pub border: Option<[u8; 3]>,
    pub border_width: f32,
    /// `/MK /CA`: the text on a push button; the mark of a check box or radio button as a letter
    /// of ZapfDingbats (`4` tick, `l` dot, `8` cross, `n` square, `u` diamond; empty: the usual one).
    pub caption: String,
    pub action: ButtonAction,
    /// The value in the file is of a kind the program cannot show (a stream): it is not filled.
    pub foreign_value: bool,
    /// A signature of the file locks the field (#188): it is not filled. Set by the scan of a
    /// document, never written.
    pub locked: Option<Blocked>,
    /// The scripts of the field's `/AA` that are about its value (#78); `None` without any. Read
    /// with the file, never written: `/AA` stays as it is, and a widget made here has none.
    pub scripts: Option<std::sync::Arc<FieldScripts>>,
}

impl Default for FieldDesign {
    fn default() -> Self {
        Self {
            tooltip: String::new(),
            read_only: false,
            align: 0,
            font: FormFont::Helvetica,
            base_font: None,
            size: 0.0,
            color: [0, 0, 0],
            background: None,
            border: None,
            border_width: 1.0,
            caption: String::new(),
            action: ButtonAction::None,
            foreign_value: false,
            locked: None,
            scripts: None,
        }
    }
}

impl FieldDesign {
    /// Whether a widget with the design `other` needs another picture.
    fn same_picture(&self, other: &Self) -> bool {
        self.align == other.align
            && self.font == other.font
            && self.base_font == other.base_font
            && self.size == other.size
            && self.color == other.color
            && self.background == other.background
            && self.border == other.border
            && self.border_width == other.border_width
            && self.caption == other.caption
    }
}

impl Field {
    /// What filling may do with the field.
    pub fn access(&self) -> Access {
        if self.design.read_only
            || self.design.foreign_value
            || self.design.locked.is_some()
            || matches!(self.kind, FieldKind::Button)
        {
            Access::View
        } else {
            Access::Full
        }
    }

    /// Whether the program may give this read-only field a value: it is read-only only because of
    /// its flag, and its calculation is one the program runs (#78). [`Field::access`] stays `View`,
    /// so nobody types into it.
    pub fn takes_calculated_value(&self) -> bool {
        self.design.read_only && self.is_calculated()
    }

    /// Whether the value of this field is one the program calculates (read-only or not).
    pub fn is_calculated(&self) -> bool {
        matches!(self.kind, FieldKind::Text { .. })
            && !self.design.foreign_value
            && self.design.locked.is_none()
            && self.design.scripts.as_ref().is_some_and(|s| {
                !s.any_unknown()
                    && !s.unread_sources
                    && s.order.is_some()
                    && s.calculate.known().is_some()
            })
    }

    /// Whether the picture of the widget in the file can stay when `was` becomes `self`.
    pub(crate) fn same_picture(&self, was: &Field) -> bool {
        let size = |f: &Field| (f.rect.x1 - f.rect.x0, f.rect.y1 - f.rect.y0);
        let ((w, h), (ow, oh)) = (size(self), size(was));
        (w - ow).abs() < 0.01
            && (h - oh).abs() < 0.01
            && self.kind == was.kind
            && self.value == was.value
            && self.selected == was.selected
            && self.design.same_picture(&was.design)
    }
}

/// The name of the font in a `/DA` string (the operand of `Tf`).
fn font_name(da: &str) -> Option<&str> {
    let tokens: Vec<&str> = da.split_ascii_whitespace().collect();
    let at = tokens.iter().rposition(|t| *t == "Tf")?;
    tokens.get(at.checked_sub(2)?)?.strip_prefix('/')
}

/// Whether the resources of the form (`/AcroForm /DR /Font`) have the font a `/DA` calls `name`.
pub(crate) fn form_has_font(doc: &Document, name: &str) -> bool {
    form_font_resource(doc, name).is_some()
}

/// The dictionary of the font a `/DA` calls `name`, from the resources of the form.
fn form_font_resource<'a>(doc: &'a Document, name: &str) -> Option<&'a Dictionary> {
    // A name in a content stream may write bytes as `#xx`.
    let mut parts = name.split('#');
    let mut plain = parts.next().unwrap_or_default().as_bytes().to_vec();
    for part in parts {
        match part.get(..2).and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(byte) => {
                plain.push(byte);
                plain.extend_from_slice(&part.as_bytes()[2..]);
            }
            None => {
                plain.push(b'#');
                plain.extend_from_slice(part.as_bytes());
            }
        }
    }
    form::acro_form(doc)
        .and_then(|acro| get(doc, acro, b"DR")?.as_dict().ok())
        .and_then(|dr| get(doc, dr, b"Font")?.as_dict().ok())
        .and_then(|fonts| get(doc, fonts, &plain)?.as_dict().ok())
}

/// The longest `/BaseFont` that is kept (names of PDF are at most 127 bytes).
const MAX_BASE_FONT: usize = 127;

/// `/BaseFont` of the font a `/DA` calls `name`.
fn base_font(doc: &Document, name: &str) -> Option<String> {
    let font = form_font_resource(doc, name)?;
    let base = get(doc, font, b"BaseFont")?.as_name().ok()?;
    (!base.is_empty() && base.len() <= MAX_BASE_FONT)
        .then(|| String::from_utf8_lossy(base).into_owned())
}

fn default_appearance(
    doc: &Document,
    chain: &[&Dictionary],
    acro: Option<&Dictionary>,
) -> Option<String> {
    form::inherited(doc, chain, b"DA")
        .or_else(|| acro.and_then(|a| get(doc, a, b"DA")))
        .and_then(|o| lopdf::decode_text_string(o).ok())
}

fn action(doc: &Document, dict: &Dictionary) -> ButtonAction {
    let Some(action) = get(doc, dict, b"A").and_then(|o| o.as_dict().ok()) else {
        return if dict.has(b"AA") {
            ButtonAction::Kept
        } else {
            ButtonAction::None
        };
    };
    let kind = get(doc, action, b"S").and_then(|o| o.as_name().ok());
    match kind {
        _ if action.has(b"Next") || dict.has(b"AA") => ButtonAction::Kept,
        Some(b"URI") => match get(doc, action, b"URI") {
            Some(Object::String(uri, _)) => {
                ButtonAction::Uri(String::from_utf8_lossy(uri).into_owned())
            }
            _ => ButtonAction::Kept,
        },
        Some(b"ResetForm") if !action.has(b"Fields") => ButtonAction::Reset,
        _ => ButtonAction::Kept,
    }
}

/// Reads the design of the widget `dict`; `chain` is the widget and the nodes above it.
pub fn read(doc: &Document, dict: &Dictionary, chain: &[&Dictionary], flags: i64) -> FieldDesign {
    let acro = form::acro_form(doc);
    let look = form::look(doc, dict, acro);
    let da = default_appearance(doc, chain, acro).unwrap_or_default();
    let mk = get(doc, dict, b"MK").and_then(|o| o.as_dict().ok());
    let width = get(doc, dict, b"BS")
        .and_then(|o| o.as_dict().ok())
        .and_then(|bs| get(doc, bs, b"W"))
        .and_then(|o| number(doc, o));
    let font = font_name(&da).map(FormFont::named).unwrap_or_default();
    let base_font = match &font {
        FormFont::Other(name) => base_font(doc, name),
        _ => None,
    };
    FieldDesign {
        tooltip: form::inherited(doc, chain, b"TU")
            .and_then(|o| lopdf::decode_text_string(o).ok())
            .unwrap_or_default(),
        read_only: flags & form::READ_ONLY != 0,
        align: look.align,
        font,
        base_font,
        size: look.size,
        color: look.color,
        background: look.background,
        border: look.border,
        border_width: width.unwrap_or(1.0),
        caption: mk
            .and_then(|mk| parse::text(doc, mk, b"CA"))
            .unwrap_or_default(),
        action: action(doc, dict),
        foreign_value: false,
        locked: None,
        scripts: crate::pdf::form_script::read(
            doc,
            dict,
            form::parent_node(dict).and_then(|_| chain.get(1).copied()),
        ),
    }
}

fn colour_array(rgb: [u8; 3]) -> Object {
    let parts = rgb.map(|v| Object::from((f32::from(v) / 255.0 * 1000.0).round() / 1000.0));
    Object::Array(parts.to_vec())
}

/// A direct copy of a dictionary value, to be changed.
fn part(doc: &Document, dict: &Dictionary, key: &[u8]) -> Dictionary {
    get(doc, dict, key)
        .and_then(|o| o.as_dict().ok())
        .cloned()
        .unwrap_or_default()
}

/// The sign of a check box or radio button in ZapfDingbats (`/MK /CA`), the way other programs name
/// the style of the mark.
pub(crate) const TICK: &str = "4";
pub(crate) const DOT: &str = "l";

/// Writes the widget keys whose property differs from `was` (`None`: a new widget, all of them).
pub(crate) fn write_widget(
    doc: &Document,
    dict: &mut Dictionary,
    field: &Field,
    was: Option<&Field>,
) {
    let new = &field.design;
    let old = was.map(|f| &f.design);
    let changed = |same: fn(&FieldDesign, &FieldDesign) -> bool| old.is_none_or(|o| !same(o, new));
    let is_button = matches!(field.kind, FieldKind::Button);
    let is_mark = matches!(
        field.kind,
        FieldKind::Check { .. } | FieldKind::Radio { .. }
    );
    if changed(|a, b| a.background == b.background && a.border == b.border)
        || ((is_button || is_mark) && changed(|a, b| a.caption == b.caption))
    {
        let mut mk = part(doc, dict, b"MK");
        for (key, value) in [("BG", new.background), ("BC", new.border)] {
            match value {
                Some(rgb) => mk.set(key, colour_array(rgb)),
                None => {
                    mk.remove(key.as_bytes());
                }
            }
        }
        if is_button {
            mk.set("CA", crate::pdf::edit::utf16_string(&new.caption));
        } else if is_mark && !new.caption.is_empty() {
            mk.set("CA", Object::string_literal(new.caption.as_str()));
        } else if is_mark {
            let sign = if matches!(field.kind, FieldKind::Radio { .. }) {
                DOT
            } else {
                TICK
            };
            mk.set("CA", Object::string_literal(sign));
        }
        dict.set("MK", mk);
    }
    if changed(|a, b| a.border_width == b.border_width) {
        let mut bs = part(doc, dict, b"BS");
        bs.set("W", new.border_width);
        if !bs.has(b"S") {
            bs.set("S", "S");
        }
        dict.set("BS", bs);
    }
    if changed(|a, b| a.font == b.font && a.size == b.size && a.color == b.color) {
        let [r, g, b] = new.color.map(|v| {
            crate::pdf::appearance::number((f32::from(v) / 255.0 * 1000.0).round() / 1000.0)
        });
        // The mark of a check box is a letter of ZapfDingbats for other programs.
        let font = if is_mark { "ZaDb" } else { new.font.resource() };
        let size = crate::pdf::appearance::number(new.size);
        dict.set(
            "DA",
            Object::string_literal(format!("/{font} {size} Tf {r} {g} {b} rg")),
        );
    }
    if changed(|a, b| a.align == b.align) {
        dict.set("Q", i64::from(new.align));
    }
    if is_button && changed(|a, b| a.action == b.action) {
        match &new.action {
            ButtonAction::Kept => {}
            ButtonAction::None => {
                dict.remove(b"A");
                dict.remove(b"AA");
            }
            ButtonAction::Uri(uri) => {
                dict.remove(b"AA");
                // An address is ASCII in a file.
                let uri = Object::string_literal(uri.as_str());
                dict.set("A", dictionary! { "S" => "URI", "URI" => uri });
            }
            ButtonAction::Reset => {
                dict.remove(b"AA");
                dict.set("A", dictionary! { "S" => "ResetForm" });
            }
        }
    }
}

/// The flags of a field this program sets; the others stay as the file has them.
const KNOWN_FLAGS: i64 = form::READ_ONLY
    | form::REQUIRED
    | form::MULTILINE
    | form::PASSWORD
    | form::NO_TOGGLE_TO_OFF
    | form::RADIO
    | form::PUSH_BUTTON
    | form::COMBO
    | form::EDIT
    | form::MULTI_SELECT
    | form::COMB;

fn flags_of(field: &Field) -> i64 {
    let mut flags = 0;
    let mut on = |set: bool, flag: i64| flags |= if set { flag } else { 0 };
    on(field.design.read_only, form::READ_ONLY);
    on(field.required, form::REQUIRED);
    match &field.kind {
        FieldKind::Text {
            multiline,
            password,
            comb,
            ..
        } => {
            on(*multiline, form::MULTILINE);
            on(*password, form::PASSWORD);
            on(*comb, form::COMB);
        }
        FieldKind::Check { .. } => {}
        FieldKind::Radio { clear, .. } => {
            on(true, form::RADIO);
            on(!clear, form::NO_TOGGLE_TO_OFF);
        }
        FieldKind::Combo { editable, .. } => {
            on(true, form::COMBO);
            on(*editable, form::EDIT);
        }
        FieldKind::List { multi, .. } => on(*multi, form::MULTI_SELECT),
        FieldKind::Button => on(true, form::PUSH_BUTTON),
    }
    flags
}

/// Writes the keys of the field node whose property differs from `was` (`None`: a new field).
/// `node` is the widget itself when both are one dictionary. `/V` is written by who fills. Gives the
/// keys that were written: one of the same name in a widget below the node would hide it.
pub(crate) fn write_node(
    doc: &Document,
    node: &mut Dictionary,
    field: &Field,
    was: Option<&Field>,
) -> Vec<&'static str> {
    let mut written = Vec::new();
    let text = crate::pdf::edit::utf16_string;
    if was.is_none() {
        let kind: &str = match field.kind {
            FieldKind::Text { .. } => "Tx",
            FieldKind::Combo { .. } | FieldKind::List { .. } => "Ch",
            _ => "Btn",
        };
        node.set("FT", kind);
    }
    if was.is_none_or(|w| w.name != field.name) {
        // Only the last part is this node's.
        let above = form::name_above(doc, node);
        let part = field.name.strip_prefix(&above).unwrap_or(&field.name);
        node.set("T", text(part));
    }
    if was.is_none_or(|w| w.design.tooltip != field.design.tooltip) {
        written.push("TU");
        if field.design.tooltip.is_empty() {
            node.remove(b"TU");
        } else {
            node.set("TU", text(&field.design.tooltip));
        }
    }
    let flags = flags_of(field);
    if was.is_none_or(|w| flags_of(w) != flags) {
        written.push("Ff");
        let old = {
            let chain = form::chain(doc, node);
            form::inherited(doc, &chain, b"Ff")
                .and_then(|o| number(doc, o))
                .map_or(0, |v| v as i64)
        };
        node.set("Ff", (old & !KNOWN_FLAGS) | flags);
    }
    if let FieldKind::Text { max_len, .. } = &field.kind {
        let old = was.and_then(|w| match &w.kind {
            FieldKind::Text { max_len, .. } => *max_len,
            _ => None,
        });
        if old != *max_len {
            written.push("MaxLen");
            // 0 is no limit for the reader and hides an inherited one.
            node.set("MaxLen", max_len.map_or(0, |n| n as i64));
        }
    }
    let choices = |f: &Field| match &f.kind {
        FieldKind::Combo { choices, .. } | FieldKind::List { choices, .. } => Some(choices.clone()),
        _ => None,
    };
    if let Some(now) = choices(field)
        && was.and_then(choices).as_ref() != Some(&now)
    {
        written.push("Opt");
        let options: Vec<Object> = now
            .iter()
            .map(|c| {
                if c.export == c.label {
                    text(&c.label)
                } else {
                    Object::Array(vec![text(&c.export), text(&c.label)])
                }
            })
            .collect();
        node.set("Opt", options);
        // The first choice that is shown may not exist any more.
        node.remove(b"TI");
    }
    if was.map_or(!field.default.is_empty(), |w| w.default != field.default) {
        written.push("DV");
        let is_mark = matches!(
            field.kind,
            FieldKind::Check { .. } | FieldKind::Radio { .. }
        );
        match &field.default[..] {
            [] => {
                node.remove(b"DV");
            }
            [one] if is_mark => node.set("DV", Object::Name(one.as_bytes().to_vec())),
            [one] => node.set("DV", text(one)),
            many => node.set("DV", many.iter().map(|v| text(v)).collect::<Vec<_>>()),
        }
    }
    written
}

/// Whether a push button shows a picture, which a new appearance would lose.
pub(crate) fn has_icon(doc: &Document, dict: &Dictionary) -> bool {
    get(doc, dict, b"MK")
        .and_then(|o| o.as_dict().ok())
        .is_some_and(|mk| [&b"I"[..], b"RI", b"IX"].iter().any(|key| mk.has(key)))
}

/// The four numbers of a rectangle as a file has them.
pub(crate) fn rect_object(r: crate::pdf::annot::UserRect) -> Object {
    Object::Array([r.x0, r.y0, r.x1, r.y1].map(Object::from).to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_font_of_a_default_appearance_is_the_operand_of_tf() {
        assert_eq!(font_name("/Helv 12 Tf 0 g"), Some("Helv"));
        assert_eq!(font_name("0 g /TiRo 0 Tf"), Some("TiRo"));
        assert_eq!(font_name("0 g"), None);
        assert_eq!(font_name("Tf"), None);
        assert_eq!(FormFont::named("Cour"), FormFont::Courier);
        assert_eq!(FormFont::named("F7").resource(), "F7");
    }

    #[test]
    fn colours_survive_writing_and_reading() {
        let doc = Document::new();
        for rgb in [[0, 0, 0], [255, 128, 1], [17, 200, 254]] {
            let object = colour_array(rgb);
            let values = parse::numbers(&doc, &object).unwrap();
            assert_eq!(parse::colour(&values), Some(rgb));
        }
    }
}
