//! Which font the program draws the value of a form field with (#122, #211), the same for filling,
//! copying, calculating and changing the properties of a field. Only installed fonts are used: a
//! font embedded in the file often holds only the letters it had to show.

use crate::pdf::annot::{Annot, Field};
use crate::pdf::appearance::Font;
use crate::pdf::edit::Change;
use crate::pdf::field_design::{FieldDesign, FormFont};
use crate::pdf::form_ap;
use crate::pdf::textstyle::{font_family, name_is_bold, name_is_italic, without_subset};

/// The font a field's value is drawn with: `Times New Roman` and `Courier New` for those families,
/// for a font of the file the installed one its `/BaseFont` means ([`installed_name`]), else the
/// typewriter font. The name may not be installed: the program that sends the change falls back to
/// the typewriter font then. The one place that decides it.
pub fn form_font_name(design: &FieldDesign, typewriter: &str) -> String {
    match design.font {
        FormFont::Times => "Times New Roman".to_owned(),
        FormFont::Courier => "Courier New".to_owned(),
        FormFont::Helvetica => typewriter.to_owned(),
        FormFont::Other(_) => design
            .base_font
            .as_deref()
            .and_then(installed_name)
            .unwrap_or_else(|| typewriter.to_owned()),
    }
}

/// What an installed font is looked for by (PostScript name or label) for the `/BaseFont` of a
/// file; `None` for a symbol font or a name that is none. The standard fonts Helvetica, Times and
/// Courier (and Arial, Times New Roman, Courier New) become the Windows fonts with their style.
fn installed_name(base: &str) -> Option<String> {
    let name = without_subset(base.trim()).trim();
    let lower = name.to_ascii_lowercase();
    let symbols = ["dingbats", "wingdings", "webdings"];
    if name.is_empty()
        || name.chars().any(char::is_control)
        || matches!(lower.as_str(), "symbol" | "symbolmt")
        || symbols.iter().any(|s| lower.contains(s))
    {
        return None;
    }
    let (family, style) = name.split_once(['-', ',']).unwrap_or((name, ""));
    let windows = match family.replace(' ', "").to_ascii_lowercase().as_str() {
        "helvetica" | "arial" | "arialmt" => Some("Arial"),
        "times" | "timesnewroman" | "timesnewromanps" | "timesnewromanpsmt" => {
            Some("Times New Roman")
        }
        "courier" | "couriernew" | "couriernewps" | "couriernewpsmt" => Some("Courier New"),
        _ => None,
    };
    // Another style word (`Arial-Black`) is another font, not a style of these.
    let style = style.to_ascii_lowercase();
    let style = style.strip_suffix("mt").unwrap_or(&style);
    let usual = [
        "",
        "roman",
        "regular",
        "bold",
        "italic",
        "oblique",
        "bolditalic",
        "boldoblique",
    ];
    let family = match windows {
        Some(windows) if usual.contains(&style) => windows.to_owned(),
        // `Calibri,Bold` is how a font that is not embedded names its style.
        _ if name.contains(',') => font_family(name)?,
        _ => return Some(name.to_owned()),
    };
    let style = match (name_is_bold(name), name_is_italic(name)) {
        (true, true) => " Bold Italic",
        (true, false) => " Bold",
        (false, true) => " Italic",
        (false, false) => "",
    };
    Some(family + style)
}

/// Gives the fields of `changes` that draw text their own font (see [`form_font_name`]). The
/// `typewriter` name is empty until a font is chosen in the settings.
pub(super) fn own_fonts(changes: &mut [Change], typewriter: &str) {
    for field in fields(changes) {
        if field.draws_text() {
            field.font = form_font_name(&field.design, typewriter);
        }
    }
}

/// A field whose font has no glyph for a letter that `usual` (the typewriter font) has is drawn
/// with `usual`: the font of the field must not leave holes. `font` gives a font that is read.
pub fn cover_missing_letters(
    changes: &mut [Change],
    usual: &str,
    mut font: impl FnMut(&str) -> Option<Font>,
) {
    for field in fields(changes) {
        if field.font == usual || !field.draws_text() {
            continue;
        }
        let (Some(own), Some(other)) = (font(&field.font), font(usual)) else {
            continue;
        };
        let text = form_ap::drawn_text(field);
        if !own.missing(&text).is_subset(&other.missing(&text)) {
            usual.clone_into(&mut field.font);
        }
    }
}

fn fields(changes: &mut [Change]) -> impl Iterator<Item = &mut Field> {
    changes.iter_mut().filter_map(|c| match &mut c.after {
        Some(Annot::Field(field)) => Some(field),
        _ => None,
    })
}

#[cfg(test)]
#[path = "form_font_tests.rs"]
mod tests;
