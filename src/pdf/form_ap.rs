//! What a form field looks like in the file (#15): the appearance stream of a text or choice
//! field, drawn with the embedded font of `appearance.rs` (the standard `Helv` of a form cannot
//! show `č ť ľ ň`). Check boxes and radio buttons need none: their streams exist for both states
//! and only `/AS` changes (a missing on-state is drawn by [`check_mark`]).
//!
//! Pure: it only builds `lopdf` objects.

use std::fmt::Write as _;

use lopdf::{Document, Object, ObjectId, dictionary};

use crate::pdf::annot::{Field, FieldKind};
use crate::pdf::appearance::{EmbeddedFont, Font, colour, compressed, number};
use crate::pdf::form::Look;

/// Space between the border and the text, in points.
const INSET: f32 = 2.0;
/// The size of text a field draws with when it says "automatic" and has room for more.
const AUTO_MAX: f32 = 12.0;
const AUTO_MIN: f32 = 4.0;
/// The size of text of a multiline or list field that says "automatic".
const AUTO_BLOCK: f32 = 12.0;

/// The text the appearance of `field` draws: it has to be given to the font before it is embedded.
pub fn drawn_text(field: &Field) -> String {
    match &field.kind {
        FieldKind::Text { password: true, .. } => "*".into(),
        FieldKind::Text { .. } | FieldKind::Combo { .. } => field.shown_text().into_owned(),
        FieldKind::List { choices, .. } => choices.iter().map(|c| c.label.as_str()).collect(),
        FieldKind::Button => field.design.caption.clone(),
        FieldKind::Check { .. } | FieldKind::Radio { .. } => String::new(),
    }
}

/// Whether the field gets a stream of ours (the others only switch `/AS`).
pub fn is_drawn(field: &Field) -> bool {
    !matches!(
        field.kind,
        FieldKind::Check { .. } | FieldKind::Radio { .. }
    )
}

/// Ascent and descent (negative) of the font at `size`.
fn metrics(font: &Font, size: f32) -> (f32, f32) {
    let face = font.face();
    let unit = size / f32::from(face.units_per_em());
    (
        f32::from(face.ascender()) * unit,
        f32::from(face.descender()) * unit,
    )
}

fn single_line(text: &str) -> String {
    text.replace(['\r', '\n'], " ")
}

/// The size of text: the one the field asks for, or one that fits when it asks for "automatic".
fn size_for(font: &Font, field: &Field, look: &Look, width: f32, height: f32, text: &str) -> f32 {
    if look.size > 0.0 {
        return look.size;
    }
    let edge = look.border_width + INSET;
    match &field.kind {
        FieldKind::Text {
            multiline: true, ..
        }
        | FieldKind::List { .. } => AUTO_BLOCK,
        _ => {
            let (ascent, descent) = metrics(font, 1.0);
            let by_height = (height - 2.0 * look.border_width) / (ascent - descent);
            let mut size = by_height.clamp(AUTO_MIN, AUTO_MAX);
            let wide = font.widest_line(text, size, f32::MAX);
            let room = (width - 2.0 * edge).max(1.0);
            if wide > room {
                size = (size * room / wide).max(AUTO_MIN);
            }
            size
        }
    }
}

/// One line at `y` (its baseline), aligned inside `width`.
fn put_line(
    out: &mut String,
    font: &Font,
    embedded: &EmbeddedFont,
    line: &str,
    size: f32,
    (width, edge, align): (f32, f32, u8),
    y: f32,
) {
    let hex = embedded.encode(&font.face(), line);
    if hex.is_empty() {
        return;
    }
    let drawn = font.widest_line(line, size, f32::MAX);
    let x = match align {
        1 => (width - drawn) / 2.0,
        2 => width - edge - drawn,
        _ => edge,
    };
    let _ = writeln!(out, "1 0 0 1 {} {} Tm <{hex}> Tj", number(x), number(y));
}

/// Adds the appearance stream of a text or choice field of `width` x `height` points to `doc`.
/// `embedded` must come from a [`FontUse`](crate::pdf::appearance::FontUse) of `font` that was given
/// [`drawn_text`].
pub fn appearance(
    doc: &mut Document,
    field: &Field,
    look: &Look,
    (width, height): (f32, f32),
    font: &Font,
    embedded: &EmbeddedFont,
) -> ObjectId {
    let (w, h) = (number(width), number(height));
    let bw = look.border_width;
    let mut content = String::from("/Tx BMC\nq\n");
    if let Some(fill) = look.background {
        let _ = writeln!(content, "{} rg 0 0 {w} {h} re f", colour(fill));
    }
    if let (Some(border), true) = (look.border, bw > 0.0) {
        let _ = writeln!(
            content,
            "{} RG {} w {} {} {} {} re S",
            colour(border),
            number(bw),
            number(bw / 2.0),
            number(bw / 2.0),
            number(width - bw),
            number(height - bw),
        );
    }
    // The cells of a comb field are told apart by lines in the colour of the border.
    if let (
        Some(border),
        true,
        FieldKind::Text {
            comb: true,
            max_len: Some(cells),
            ..
        },
    ) = (look.border, bw > 0.0, &field.kind)
        && *cells > 1
        // Cells nobody can see: a file may ask for millions of them.
        && width / *cells as f32 >= 1.0
    {
        let _ = write!(content, "{} RG {} w ", colour(border), number(bw));
        for i in 1..*cells {
            let x = width * i as f32 / *cells as f32;
            let _ = write!(
                content,
                "{} {} m {} {} l ",
                number(x),
                number(bw),
                number(x),
                number(height - bw)
            );
        }
        content.push_str("S\n");
    }
    let _ = writeln!(
        content,
        "{} {} {} {} re W n",
        number(bw),
        number(bw),
        number(width - 2.0 * bw),
        number(height - 2.0 * bw)
    );
    let edge = bw + INSET;
    let shown = match &field.kind {
        FieldKind::Text { password: true, .. } => "*".repeat(field.value.chars().count()),
        FieldKind::Text { .. } | FieldKind::Combo { .. } => field.shown_text().into_owned(),
        FieldKind::Button => field.design.caption.clone(),
        _ => String::new(),
    };
    let one_line = single_line(&shown);
    let size = size_for(font, field, look, width, height, &one_line);
    let (ascent, descent) = metrics(font, size);
    let line_height = font.line_height(size);
    // A negative number of a format that says so is red (#78); `/DA` stays.
    let ink = if crate::pdf::form_format::shown(field).1 {
        [255, 0, 0]
    } else {
        look.color
    };
    let _ = writeln!(content, "BT\n/F1 {} Tf\n{} rg", number(size), colour(ink));
    // The caption of a button is in its middle.
    let align = if matches!(field.kind, FieldKind::Button) {
        1
    } else {
        look.align
    };
    let place = (width, edge, align);
    match &field.kind {
        FieldKind::Text {
            comb: true,
            max_len: Some(cells),
            ..
        } if *cells > 0 => {
            let cell = (width - 2.0 * bw) / *cells as f32;
            let baseline = (height - (ascent - descent)) / 2.0 - descent;
            for (i, c) in shown.chars().take(*cells).enumerate() {
                let one = c.to_string();
                let drawn = font.widest_line(&one, size, f32::MAX);
                let x = bw + cell * i as f32 + (cell - drawn) / 2.0;
                let hex = embedded.encode(&font.face(), &one);
                if !hex.is_empty() {
                    let _ = writeln!(
                        content,
                        "1 0 0 1 {} {} Tm <{hex}> Tj",
                        number(x),
                        number(baseline)
                    );
                }
            }
        }
        FieldKind::Text {
            multiline: true, ..
        } => {
            let mut baseline = height - edge - ascent;
            for line in font.layout(&shown, size, (width - 2.0 * edge).max(1.0)) {
                put_line(
                    &mut content,
                    font,
                    embedded,
                    &shown[line.start..line.end],
                    size,
                    place,
                    baseline,
                );
                baseline -= line_height;
            }
        }
        FieldKind::List { choices, multi } => {
            let mut top = height - bw;
            for (index, choice) in choices.iter().enumerate() {
                if top < 0.0 {
                    break;
                }
                let selected = if *multi {
                    field.selected.contains(&index)
                } else {
                    choice.export == field.value
                };
                if selected {
                    let _ = writeln!(
                        content,
                        "ET\n0.6 0.75 0.87 rg {} {} {} {} re f\nBT\n{} rg",
                        number(bw),
                        number(top - line_height),
                        number(width - 2.0 * bw),
                        number(line_height),
                        colour(look.color)
                    );
                }
                put_line(
                    &mut content,
                    font,
                    embedded,
                    &single_line(&choice.label),
                    size,
                    place,
                    top - ascent - (line_height - (ascent - descent)) / 2.0,
                );
                top -= line_height;
            }
        }
        _ => {
            let baseline = (height - (ascent - descent)) / 2.0 - descent;
            put_line(
                &mut content,
                font,
                embedded,
                &one_line,
                size,
                place,
                baseline,
            );
        }
    }
    content.push_str("ET\nQ\nEMC\n");
    doc.add_object(compressed(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), width.into(), height.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => embedded.id } },
        },
        content.into_bytes(),
    ))
}

/// A check mark for an on-state the file does not draw: a tick in a stream of `width` x `height`.
pub fn check_mark(doc: &mut Document, (width, height): (f32, f32)) -> ObjectId {
    let (w, h) = (width, height);
    let content = format!(
        "q\n0 g {} w 1 J 1 j\n{} {} m {} {} l {} {} l S\nQ\n",
        number((w.min(h) / 8.0).max(1.0)),
        number(w * 0.2),
        number(h * 0.5),
        number(w * 0.42),
        number(h * 0.25),
        number(w * 0.8),
        number(h * 0.75),
    );
    doc.add_object(compressed(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), Object::from(width), Object::from(height)],
        },
        content.into_bytes(),
    ))
}

/// The picture of a check box or radio button of `width` x `height` in one of its states (#122):
/// background, border (a circle for a radio button) and, when it is on, the mark that `sign` (the
/// `/MK /CA` of the widget, a letter of ZapfDingbats) names.
pub fn button_state(
    doc: &mut Document,
    look: &Look,
    (width, height): (f32, f32),
    round: bool,
    sign: &str,
    on: bool,
) -> ObjectId {
    let mut content = String::from("q\n");
    let bw = look.border_width;
    let (cx, cy) = (width / 2.0, height / 2.0);
    let radius = (cx.min(cy) - bw / 2.0).max(0.5);
    let frame = |out: &mut String| {
        if round {
            circle(out, (cx, cy), radius);
        } else {
            let _ = write!(
                out,
                "{} {} {} {} re ",
                number(bw / 2.0),
                number(bw / 2.0),
                number((width - bw).max(0.5)),
                number((height - bw).max(0.5)),
            );
        }
    };
    if let Some(fill) = look.background {
        let _ = write!(content, "{} rg ", colour(fill));
        frame(&mut content);
        content.push_str("f\n");
    }
    if let (Some(border), true) = (look.border, bw > 0.0) {
        let _ = write!(content, "{} RG {} w ", colour(border), number(bw));
        frame(&mut content);
        content.push_str("S\n");
    }
    if on {
        let ink = colour(look.color);
        // Half the side of the mark.
        let r = (cx.min(cy) - bw) * 0.6;
        let line = number((r / 4.0).max(0.8));
        let mut path = |points: &[(f32, f32)], paint: &str| {
            let _ = write!(content, "{ink} rg {ink} RG {line} w 1 J 1 j ");
            for (i, (x, y)) in points.iter().enumerate() {
                let step = if i == 0 { "m" } else { "l" };
                let _ = write!(
                    content,
                    "{} {} {step} ",
                    number(cx + x * r),
                    number(cy + y * r)
                );
            }
            let _ = writeln!(content, "{paint}");
        };
        match sign {
            "l" => {
                let _ = write!(content, "{ink} rg ");
                circle(&mut content, (cx, cy), r * 0.85);
                content.push_str("f\n");
            }
            "8" => {
                path(&[(-0.8, -0.8), (0.8, 0.8)], "S");
                path(&[(-0.8, 0.8), (0.8, -0.8)], "S");
            }
            "n" => path(&[(-0.8, -0.8), (0.8, -0.8), (0.8, 0.8), (-0.8, 0.8)], "f"),
            "u" => path(&[(0.0, -1.0), (0.8, 0.0), (0.0, 1.0), (-0.8, 0.0)], "f"),
            _ => path(&[(-0.9, 0.0), (-0.25, -0.75), (0.95, 0.8)], "S"),
        }
    }
    content.push_str("Q\n");
    doc.add_object(compressed(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), Object::from(width), Object::from(height)],
        },
        content.into_bytes(),
    ))
}

/// A circle as a path of four curves.
fn circle(out: &mut String, (cx, cy): (f32, f32), r: f32) {
    let k = r * 0.5523;
    let mut put = |points: &[(f32, f32)], operator: &str| {
        for (x, y) in points {
            let _ = write!(out, "{} {} ", number(cx + x), number(cy + y));
        }
        let _ = write!(out, "{operator} ");
    };
    put(&[(r, 0.0)], "m");
    put(&[(r, k), (k, r), (0.0, r)], "c");
    put(&[(-k, r), (-r, k), (-r, 0.0)], "c");
    put(&[(-r, -k), (-k, -r), (0.0, -r)], "c");
    put(&[(k, -r), (r, -k), (r, 0.0)], "c");
    out.push_str("h ");
}

/// Turns the appearance stream `id` of a widget by its `/MK /R` (`turn`, counterclockwise): the
/// stream is drawn upright in a box with the sides of the widget swapped (90 / 270) and its
/// `/Matrix` carries it into the widget's `/Rect` of `w` x `h` (ISO 32000-1 12.5.5).
pub fn turn_appearance(doc: &mut Document, id: ObjectId, turn: u16, (w, h): (f32, f32)) {
    let matrix: [f32; 6] = match turn {
        90 => [0.0, 1.0, -1.0, 0.0, w, 0.0],
        180 => [-1.0, 0.0, 0.0, -1.0, w, h],
        270 => [0.0, -1.0, 1.0, 0.0, 0.0, h],
        _ => return,
    };
    if let Some(Object::Stream(stream)) = doc.objects.get_mut(&id) {
        stream.dict.set(
            "Matrix",
            matrix.iter().map(|&v| Object::from(v)).collect::<Vec<_>>(),
        );
    }
}
