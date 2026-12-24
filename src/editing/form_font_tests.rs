use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::FontDefinitions;

use super::*;
use crate::fonts::{self, FontEntry};
use crate::pdf::annot::FieldKind;
use crate::pdf::text::TextRect;

fn design(base: Option<&str>) -> FieldDesign {
    FieldDesign {
        font: FormFont::Other("MyFont".into()),
        base_font: base.map(str::to_owned),
        ..FieldDesign::default()
    }
}

#[test]
fn a_base_font_is_looked_for_as_an_installed_font() {
    let cases = [
        ("Helvetica", "Arial"),
        ("Helvetica-Bold", "Arial Bold"),
        ("Helvetica-Oblique", "Arial Italic"),
        ("Helvetica-BoldOblique", "Arial Bold Italic"),
        ("Times-Roman", "Times New Roman"),
        ("Times-Bold", "Times New Roman Bold"),
        ("Times-BoldItalic", "Times New Roman Bold Italic"),
        ("TimesNewRomanPS-ItalicMT", "Times New Roman Italic"),
        ("Courier", "Courier New"),
        ("Courier-BoldOblique", "Courier New Bold Italic"),
        ("CourierNewPSMT", "Courier New"),
        ("ArialMT", "Arial"),
        ("Arial,Bold", "Arial Bold"),
        ("Times New Roman,BoldItalic", "Times New Roman Bold Italic"),
        ("BookAntiqua,Italic", "Book Antiqua Italic"),
        ("ABCDEF+Calibri,Bold", "Calibri Bold"),
        // Other names are looked for as they are: another style word is another font.
        ("ABCDEF+Verdana-Bold", "Verdana-Bold"),
        ("Arial-Black", "Arial-Black"),
        ("ArialNarrow", "ArialNarrow"),
    ];
    for (base, wanted) in cases {
        assert_eq!(installed_name(base).as_deref(), Some(wanted), "{base}");
    }
    for none in [
        "",
        "ABCDEF+",
        ",Bold",
        "Symbol",
        "SymbolMT",
        "ZapfDingbats",
        "Wingdings-Regular",
        "a\0b",
        "\n",
    ] {
        assert_eq!(installed_name(none), None, "{none:?}");
    }
    // A name of any bytes and length does no harm.
    let long = "\u{fffd},".repeat(1000);
    let _ = installed_name(&long);
}

/// The installed fonts of a made-up machine.
fn list() -> Vec<FontEntry> {
    [
        ("ArialMT", "Arial"),
        ("TimesNewRomanPS-BoldMT", "Times New Roman Bold"),
        ("Verdana-Italic", "Verdana Italic"),
    ]
    .into_iter()
    .map(|(name, label)| FontEntry {
        name: name.into(),
        label: label.into(),
        path: PathBuf::new(),
        index: 0,
    })
    .collect()
}

#[test]
fn standard_installed_and_embedded_fonts() {
    let list = list();
    let found = |base: Option<&str>| {
        let name = form_font_name(&design(base), "Usual");
        match fonts::find(&list, &name) {
            Some(font) => font.name.clone(),
            None => "Usual".to_owned(),
        }
    };
    // A standard font.
    assert_eq!(found(Some("Times-Bold")), "TimesNewRomanPS-BoldMT");
    assert_eq!(found(Some("Helvetica")), "ArialMT");
    // An installed font, also when the file embeds a subset of it.
    assert_eq!(found(Some("Verdana-Italic")), "Verdana-Italic");
    assert_eq!(found(Some("QWERTY+Verdana,Italic")), "Verdana-Italic");
    // An embedded subset of a font that is not installed, a symbol font, no name.
    assert_eq!(found(Some("QWERTY+CompanyFont")), "Usual");
    assert_eq!(found(Some("ZapfDingbats")), "Usual");
    assert_eq!(found(None), "Usual");
    // `Helv` keeps the typewriter font; a base font left behind by another font says nothing.
    let helv = FieldDesign {
        base_font: Some("Times-Bold".into()),
        ..FieldDesign::default()
    };
    assert_eq!(form_font_name(&helv, "Usual"), "Usual");
    for (font, wanted) in [
        (FormFont::Times, "Times New Roman"),
        (FormFont::Courier, "Courier New"),
    ] {
        let design = FieldDesign {
            font,
            ..FieldDesign::default()
        };
        assert_eq!(form_font_name(&design, "Usual"), wanted);
    }
}

fn bundled(name: &str) -> Font {
    let fonts = FontDefinitions::default();
    let bytes = fonts.font_data[name].font.as_ref().as_ref().to_vec();
    Font::new(Arc::new(bytes), 0).unwrap()
}

#[test]
fn a_font_without_a_letter_of_the_value_gives_way_to_the_usual_one() {
    let (usual, poor) = (bundled("Ubuntu-Light"), bundled("Hack"));
    // A letter one of them has and the other has not.
    let only = |has: &Font, not: &Font| {
        ('\u{a0}'..='\u{2bff}')
            .find(|c| {
                let c = c.to_string();
                has.missing(&c).is_empty() && !not.missing(&c).is_empty()
            })
            .unwrap()
    };
    let usual_only = only(&usual, &poor);
    let poor_only = only(&poor, &usual);
    let change = |value: String| Change {
        key: Some(1),
        after: Some(Annot::Field(Field {
            page: 0,
            rect: TextRect {
                x0: 0.0,
                y0: 0.0,
                x1: 100.0,
                y1: 20.0,
            },
            name: "a".into(),
            group: 1,
            kind: FieldKind::Text {
                multiline: false,
                password: false,
                comb: false,
                max_len: None,
            },
            value,
            selected: Vec::new(),
            checked: false,
            font: "Own".into(),
            default: Vec::new(),
            required: false,
            export: None,
            design: Arc::default(),
            tab: None,
        })),
    };
    let used = |value: String| {
        let mut changes = vec![change(value)];
        cover_missing_letters(&mut changes, "Usual", |name| {
            Some(if name == "Own" {
                poor.clone()
            } else {
                usual.clone()
            })
        });
        let font = changes[0].after.as_ref().and_then(Annot::font);
        font.unwrap().to_owned()
    };
    assert_eq!(used("plain".into()), "Own");
    assert_eq!(used(format!("a{usual_only}")), "Usual");
    // A letter the usual font has not either is no reason to give way.
    assert_eq!(used(format!("a{poor_only}")), "Own");
}
