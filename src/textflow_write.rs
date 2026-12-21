//! Writers of the text flow (#121): HTML, RTF and Word (`.docx`, a ZIP with WordprocessingML,
//! written by hand: the deflate and CRC come from `flate2` and `crc32fast`, which the update
//! check uses already).

use std::io::Write;

use crate::textflow::{Block, Flow, Kind};

/// What the text flow is written as.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum WordFormat {
    #[default]
    Docx,
    Rtf,
    Html,
}

impl WordFormat {
    pub fn extension(self) -> &'static str {
        match self {
            WordFormat::Docx => "docx",
            WordFormat::Rtf => "rtf",
            WordFormat::Html => "html",
        }
    }

    /// The bytes of the file; `title` is the title of the document.
    pub fn write(self, flow: &Flow, title: &str) -> Result<Vec<u8>, String> {
        match self {
            WordFormat::Docx => docx(flow, title),
            WordFormat::Rtf => Ok(rtf(flow).into_bytes()),
            WordFormat::Html => Ok(html(flow, title).into_bytes()),
        }
    }
}

/// Characters XML 1.0 allows (Word refuses a file with the others, e.g. a form feed).
fn xml_ok(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r')
        || ('\u{20}'..='\u{d7ff}').contains(&c)
        || ('\u{e000}'..='\u{fffd}').contains(&c)
        || c >= '\u{10000}'
}

/// Text for the content of an XML element or an attribute.
pub fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars().filter(|c| xml_ok(*c)) {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// HTML

pub fn html(flow: &Flow, title: &str) -> String {
    let mut out = String::from("<!DOCTYPE html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n");
    out.push_str(&format!("<title>{}</title>\n", xml_escape(title)));
    out.push_str(
        "<style>body{font-family:Calibri,Arial,sans-serif;max-width:46em;margin:2em auto;\
         line-height:1.4}p.item{margin-left:1.5em;text-indent:-1.5em}</style>\n</head>\n<body>\n",
    );
    for block in &flow.blocks {
        let text = xml_escape(&block.text);
        match block.kind {
            Kind::Paragraph => out.push_str(&format!("<p>{text}</p>\n")),
            Kind::Heading(n) => out.push_str(&format!("<h{n}>{text}</h{n}>\n")),
            Kind::Item => out.push_str(&format!(
                "<p class=\"item\">{} {text}</p>\n",
                xml_escape(&block.marker)
            )),
        }
    }
    out.push_str("</body>\n</html>\n");
    out
}

// ---------------------------------------------------------------------------------------------
// RTF

/// Text for RTF: `\`, `{` and `}` escaped, everything beyond ASCII as `\uN?` (N a signed 16-bit
/// number, a UTF-16 pair above the BMP).
pub fn rtf_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            '\t' => out.push_str("\\tab "),
            c if (' '..='~').contains(&c) => out.push(c),
            c if c.is_control() => {}
            c => {
                let mut units = [0u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{}?", *unit as i16));
                }
            }
        }
    }
    out
}

pub fn rtf(flow: &Flow) -> String {
    let mut out = String::from(
        "{\\rtf1\\ansi\\ansicpg1252\\deff0\\uc1{\\fonttbl{\\f0\\fswiss\\fcharset0 Arial;}}\n\
         \\paperw11906\\paperh16838\\margl1417\\margr1417\\margt1417\\margb1417\n",
    );
    for block in &flow.blocks {
        let text = rtf_escape(&block.text);
        match block.kind {
            Kind::Paragraph => out.push_str(&format!("\\pard\\sa120\\f0\\fs22 {text}\\par\n")),
            Kind::Heading(n) => {
                let size = [40, 32, 26][usize::from(n.clamp(1, 3)) - 1];
                out.push_str(&format!(
                    "\\pard\\sb240\\sa120\\keepn\\f0\\b\\fs{size} {text}\\b0\\par\n"
                ));
            }
            Kind::Item => out.push_str(&format!(
                "\\pard\\li360\\fi-360\\sa60\\f0\\fs22 {}\\tab {text}\\par\n",
                rtf_escape(&block.marker)
            )),
        }
    }
    out.push_str("}\n");
    out
}

// ---------------------------------------------------------------------------------------------
// DOCX

const CONTENT_TYPES: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
<Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
<Default Extension=\"xml\" ContentType=\"application/xml\"/>\
<Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/>\
<Override PartName=\"/word/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml\"/>\
<Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/>\
</Types>";

const ROOT_RELS: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
<Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/>\
<Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" Target=\"docProps/core.xml\"/>\
</Relationships>";

const DOCUMENT_RELS: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
<Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/>\
</Relationships>";

const STYLES: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
<w:styles xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\">\
<w:docDefaults><w:rPrDefault><w:rPr>\
<w:rFonts w:ascii=\"Calibri\" w:hAnsi=\"Calibri\" w:eastAsia=\"Calibri\" w:cs=\"Calibri\"/>\
<w:sz w:val=\"22\"/><w:szCs w:val=\"22\"/></w:rPr></w:rPrDefault>\
<w:pPrDefault><w:pPr><w:spacing w:after=\"120\" w:line=\"264\" w:lineRule=\"auto\"/></w:pPr></w:pPrDefault>\
</w:docDefaults>\
<w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/><w:qFormat/></w:style>\
<w:style w:type=\"paragraph\" w:styleId=\"Heading1\"><w:name w:val=\"heading 1\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:qFormat/>\
<w:pPr><w:keepNext/><w:spacing w:before=\"360\" w:after=\"120\"/><w:outlineLvl w:val=\"0\"/></w:pPr><w:rPr><w:b/><w:sz w:val=\"36\"/><w:szCs w:val=\"36\"/></w:rPr></w:style>\
<w:style w:type=\"paragraph\" w:styleId=\"Heading2\"><w:name w:val=\"heading 2\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:qFormat/>\
<w:pPr><w:keepNext/><w:spacing w:before=\"280\" w:after=\"100\"/><w:outlineLvl w:val=\"1\"/></w:pPr><w:rPr><w:b/><w:sz w:val=\"30\"/><w:szCs w:val=\"30\"/></w:rPr></w:style>\
<w:style w:type=\"paragraph\" w:styleId=\"Heading3\"><w:name w:val=\"heading 3\"/><w:basedOn w:val=\"Normal\"/><w:next w:val=\"Normal\"/><w:qFormat/>\
<w:pPr><w:keepNext/><w:spacing w:before=\"200\" w:after=\"80\"/><w:outlineLvl w:val=\"2\"/></w:pPr><w:rPr><w:b/><w:sz w:val=\"26\"/><w:szCs w:val=\"26\"/></w:rPr></w:style>\
</w:styles>";

/// A run with text; the spaces at its ends are kept.
fn run(text: &str) -> String {
    format!(
        "<w:r><w:t xml:space=\"preserve\">{}</w:t></w:r>",
        xml_escape(text)
    )
}

fn paragraph_xml(block: &Block) -> String {
    match block.kind {
        Kind::Paragraph => format!("<w:p>{}</w:p>", run(&block.text)),
        Kind::Heading(n) => format!(
            "<w:p><w:pPr><w:pStyle w:val=\"Heading{}\"/></w:pPr>{}</w:p>",
            n.clamp(1, 3),
            run(&block.text)
        ),
        Kind::Item => format!(
            "<w:p><w:pPr><w:tabs><w:tab w:val=\"left\" w:pos=\"360\"/></w:tabs>\
             <w:ind w:left=\"360\" w:hanging=\"360\"/></w:pPr>{}<w:r><w:tab/></w:r>{}</w:p>",
            run(&block.marker),
            run(&block.text)
        ),
    }
}

fn document_xml(flow: &Flow) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body>",
    );
    for block in &flow.blocks {
        out.push_str(&paragraph_xml(block));
    }
    // A4 with margins of 2.5 cm; a document must end with its section properties.
    out.push_str(
        "<w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/>\
         <w:pgMar w:top=\"1417\" w:right=\"1417\" w:bottom=\"1417\" w:left=\"1417\" \
         w:header=\"708\" w:footer=\"708\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>",
    );
    out
}

fn core_xml(title: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:title>{}</dc:title></cp:coreProperties>",
        xml_escape(title)
    )
}

pub fn docx(flow: &Flow, title: &str) -> Result<Vec<u8>, String> {
    zip(&[
        ("[Content_Types].xml", CONTENT_TYPES.as_bytes().to_vec()),
        ("_rels/.rels", ROOT_RELS.as_bytes().to_vec()),
        ("word/document.xml", document_xml(flow).into_bytes()),
        (
            "word/_rels/document.xml.rels",
            DOCUMENT_RELS.as_bytes().to_vec(),
        ),
        ("word/styles.xml", STYLES.as_bytes().to_vec()),
        ("docProps/core.xml", core_xml(title).into_bytes()),
    ])
}

/// A ZIP archive of the files, each deflated; the time stamp is the fixed 1980-01-01.
pub fn zip(files: &[(&str, Vec<u8>)]) -> Result<Vec<u8>, String> {
    const TOO_BIG: &str = "the document is too large for a ZIP file";
    struct Entry {
        name: Vec<u8>,
        crc: u32,
        packed: u32,
        size: u32,
        offset: u32,
    }
    let mut out: Vec<u8> = Vec::new();
    let mut entries: Vec<Entry> = Vec::new();
    for (name, data) in files {
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(data).map_err(|e| e.to_string())?;
        let packed = encoder.finish().map_err(|e| e.to_string())?;
        let entry = Entry {
            name: name.as_bytes().to_vec(),
            crc: crc32fast::hash(data),
            packed: u32::try_from(packed.len()).map_err(|_| TOO_BIG)?,
            size: u32::try_from(data.len()).map_err(|_| TOO_BIG)?,
            offset: u32::try_from(out.len()).map_err(|_| TOO_BIG)?,
        };
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&8u16.to_le_bytes()); // deflate
        out.extend_from_slice(&0u16.to_le_bytes()); // time
        out.extend_from_slice(&0x21u16.to_le_bytes()); // date: 1980-01-01
        out.extend_from_slice(&entry.crc.to_le_bytes());
        out.extend_from_slice(&entry.packed.to_le_bytes());
        out.extend_from_slice(&entry.size.to_le_bytes());
        out.extend_from_slice(
            &u16::try_from(entry.name.len())
                .map_err(|_| TOO_BIG)?
                .to_le_bytes(),
        );
        out.extend_from_slice(&0u16.to_le_bytes()); // extra
        out.extend_from_slice(&entry.name);
        out.extend_from_slice(&packed);
        entries.push(entry);
    }
    let directory = u32::try_from(out.len()).map_err(|_| TOO_BIG)?;
    for e in &entries {
        out.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // made by
        out.extend_from_slice(&20u16.to_le_bytes()); // needed
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&8u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0x21u16.to_le_bytes());
        out.extend_from_slice(&e.crc.to_le_bytes());
        out.extend_from_slice(&e.packed.to_le_bytes());
        out.extend_from_slice(&e.size.to_le_bytes());
        out.extend_from_slice(
            &u16::try_from(e.name.len())
                .map_err(|_| TOO_BIG)?
                .to_le_bytes(),
        );
        out.extend_from_slice(&[0; 8]); // extra, comment, disk, internal attributes
        out.extend_from_slice(&0u32.to_le_bytes()); // external attributes
        out.extend_from_slice(&e.offset.to_le_bytes());
        out.extend_from_slice(&e.name);
    }
    let size = u32::try_from(out.len()).map_err(|_| TOO_BIG)? - directory;
    let count = u16::try_from(entries.len()).map_err(|_| TOO_BIG)?;
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0; 4]); // disks
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out.extend_from_slice(&directory.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment
    Ok(out)
}

#[cfg(test)]
#[path = "textflow_write_tests.rs"]
mod tests;
