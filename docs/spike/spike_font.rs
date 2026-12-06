//! Spike #1, point 2: a FreeText annotation whose appearance stream uses an embedded, user-chosen
//! TrueType font (Type0 / CIDFontType2, Identity-H), so any Unicode text renders correctly.
//! Run: `cargo run --release --example spike_font -- C:\Windows\Fonts\calibri.ttf`
use lopdf::{Dictionary, Object, Stream, dictionary};
use pdfium_render::prelude::*;

const OUT: &str = "target/spike";
const TEXT: &str = "Čťľňĺŕôžšď ČŤĽŇĹŔÔŽŠĎ – príklad";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let font_path = std::env::args()
        .nth(1)
        .unwrap_or_else(|| r"C:\Windows\Fonts\arial.ttf".into());
    let font_bytes = std::fs::read(&font_path)?;
    let face = ttf_parser::Face::parse(&font_bytes, 0)?;
    let upem = f32::from(face.units_per_em());
    let pdf_name = "SpikeFont";

    // glyph ids + widths (1/1000 em) for the used characters
    let mut gids = Vec::new();
    let mut widths: Vec<(u16, i64)> = Vec::new();
    let mut to_unicode: Vec<(u16, char)> = Vec::new();
    for c in TEXT.chars() {
        let g = face.glyph_index(c).map_or(0, |g| g.0);
        gids.push(g);
        let w = face.glyph_hor_advance(ttf_parser::GlyphId(g)).unwrap_or(0);
        if !widths.iter().any(|x| x.0 == g) {
            widths.push((g, (f32::from(w) * 1000.0 / upem).round() as i64));
            to_unicode.push((g, c));
        }
    }

    // 1. a FreeText annotation made by PDFium
    let pdfium = Pdfium::new(Pdfium::bind_to_library(format!("{OUT}/pdfium.dll"))?);
    let mut doc = pdfium.create_new_pdf()?;
    doc.pages_mut().create_page_at_end(PdfPagePaperSize::a4())?;
    {
        let mut page = doc.pages().get(0)?;
        let mut a = page.annotations_mut().create_free_text_annotation(TEXT)?;
        a.set_bounds(PdfRect::new_from_values(600.0, 50.0, 700.0, 500.0))?;
    }
    doc.save_to_file(&format!("{OUT}/font_in.pdf"))?;

    // 2. add the font + appearance stream with lopdf
    let mut d = lopdf::Document::load(format!("{OUT}/font_in.pdf"))?;
    let file_id = d.add_object(Stream::new(
        dictionary! { "Length1" => font_bytes.len() as i64 },
        font_bytes.clone(),
    ));
    let desc_id = d.add_object(dictionary! {
        "Type" => "FontDescriptor", "FontName" => pdf_name, "Flags" => 4,
        "FontBBox" => vec![0.into(), (-250).into(), 1000.into(), 900.into()],
        "ItalicAngle" => 0, "Ascent" => 900, "Descent" => -250, "CapHeight" => 700, "StemV" => 80,
        "FontFile2" => file_id,
    });
    let mut w = Vec::new();
    for (g, wd) in &widths {
        w.push(Object::Integer(i64::from(*g)));
        w.push(Object::Array(vec![Object::Integer(*wd)]));
    }
    let cid_id = d.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "CIDFontType2", "BaseFont" => pdf_name,
        "CIDSystemInfo" => dictionary! {
            "Registry" => Object::string_literal("Adobe"),
            "Ordering" => Object::string_literal("Identity"), "Supplement" => 0 },
        "FontDescriptor" => desc_id, "CIDToGIDMap" => "Identity", "W" => w,
    });
    let mut cmap = String::from(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap\n\
         /CMapName /Adobe-Identity-UCS def /CMapType 2 def\n\
         1 begincodespacerange <0000> <FFFF> endcodespacerange\n",
    );
    cmap += &format!("{} beginbfchar\n", to_unicode.len());
    for (g, c) in &to_unicode {
        let mut b = [0u16; 2];
        let u = c.encode_utf16(&mut b);
        cmap += &format!("<{g:04X}> <{}>\n", u.iter().map(|x| format!("{x:04X}")).collect::<String>());
    }
    cmap += "endbfchar\nendcmap CMapName currentdict /CMap defineresource pop end end\n";
    let tu_id = d.add_object(Stream::new(Dictionary::new(), cmap.into_bytes()));
    let font_id = d.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type0", "BaseFont" => pdf_name,
        "Encoding" => "Identity-H", "DescendantFonts" => vec![cid_id.into()], "ToUnicode" => tu_id,
    });

    let hex: String = gids.iter().map(|g| format!("{g:04X}")).collect();
    let content = format!("q 1 1 1 rg 0 0 450 100 re f Q BT /F1 14 Tf 0 0 0 rg 5 45 Td <{hex}> Tj ET");
    let ap = Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 450.into(), 100.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
        },
        content.into_bytes(),
    );
    let ap_id = d.add_object(ap);
    let page_id = *d.get_pages().get(&1).ok_or("no page")?;
    let annots = d.get_dictionary(page_id)?.get(b"Annots")?.clone();
    let list: Vec<Object> = match annots {
        Object::Array(a) => a,
        Object::Reference(r) => d.get_object(r)?.as_array()?.clone(),
        _ => vec![],
    };
    for o in list {
        let id = o.as_reference()?;
        let dict = d.get_object_mut(id)?.as_dict_mut()?;
        dict.set("AP", dictionary! { "N" => ap_id });
        dict.set("F", 4);
    }
    d.save(format!("{OUT}/font_out.pdf"))?;

    // 3. render with PDFium
    let r = pdfium.load_pdf_from_file(&format!("{OUT}/font_out.pdf"), None)?;
    r.pages()
        .get(0)?
        .render_with_config(&PdfRenderConfig::new().set_target_width(600))?
        .as_image()?
        .save(format!("{OUT}/font_out.png"))?;
    println!("font {font_path}: {} glyphs, wrote font_out.pdf/png", gids.len());
    Ok(())
}
