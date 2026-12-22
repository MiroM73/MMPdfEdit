//! Writers of the text flow (#121): HTML, RTF and Word (`.docx`, a ZIP with WordprocessingML,
//! written by hand: the deflate and CRC come from `flate2` and `crc32fast`, which the update
//! check uses already).

use std::io::Write;
use std::sync::Arc;

use crate::textflow::{Block, Flow, Kind, Run};
use crate::textflow_write_pictures as pictures;
use crate::textflow_write_tables as table_out;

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

/// The runs of a block; a block made by hand has none and is its plain text.
fn runs_of(block: &Block) -> Vec<Run> {
    if block.runs.is_empty() {
        vec![Run::plain(&block.text)]
    } else {
        block.runs.clone()
    }
}

/// A family name that is safe in every place it is written (a CSS string, an RTF font table, an
/// XML attribute): letters, digits, spaces and a few marks.
fn safe_family(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '.' | '_'))
        .collect::<String>()
        .trim()
        .to_owned()
}

/// `RRGGBB` of a colour.
fn hex(rgb: [u8; 3]) -> String {
    format!("{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}

// ---------------------------------------------------------------------------------------------
// HTML

/// A run as HTML: the text in `<strong>`, `<em>` and a `<span>` for the family and the colour,
/// inside the `<a>` of its link.
fn html_run(run: &Run) -> String {
    let mut out = xml_escape(&run.text);
    let mut css = String::new();
    if let Some(family) = run.style.family.as_deref().map(safe_family)
        && !family.is_empty()
    {
        css.push_str(&format!("font-family:'{family}';"));
    }
    if let Some(color) = run.style.color {
        css.push_str(&format!("color:#{};", hex(color)));
    }
    if !css.is_empty() {
        out = format!("<span style=\"{css}\">{out}</span>");
    }
    if run.style.italic {
        out = format!("<em>{out}</em>");
    }
    if run.style.bold {
        out = format!("<strong>{out}</strong>");
    }
    if let Some(url) = &run.link {
        out = format!("<a href=\"{}\">{out}</a>", xml_escape(url));
    }
    out
}

pub fn html(flow: &Flow, title: &str) -> String {
    let mut out = String::from("<!DOCTYPE html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n");
    out.push_str(&format!("<title>{}</title>\n", xml_escape(title)));
    let family = flow
        .default_family
        .as_deref()
        .map(safe_family)
        .filter(|f| !f.is_empty())
        .map_or_else(String::new, |f| format!("'{f}',"));
    out.push_str(&format!(
        "<style>body{{font-family:{family}Calibri,Arial,sans-serif;max-width:46em;margin:2em auto;\
         line-height:1.4}}p.item{{margin-left:1.5em;text-indent:-1.5em}}</style>\n</head>\n<body>\n"
    ));
    for block in &flow.blocks {
        let text = runs_of(block).iter().map(html_run).collect::<String>();
        match block.kind {
            Kind::Paragraph => out.push_str(&format!("<p>{text}</p>\n")),
            Kind::Heading(n) => out.push_str(&format!("<h{n}>{text}</h{n}>\n")),
            Kind::Item => out.push_str(&format!(
                "<p class=\"item\">{} {text}</p>\n",
                xml_escape(&block.marker)
            )),
            Kind::Picture(i) => {
                if let Some(p) = flow.pictures.get(i) {
                    out.push_str(&pictures::html(p));
                }
            }
            Kind::Table(i) => {
                if let Some(t) = flow.tables.get(i) {
                    out.push_str(&table_out::html(t, &mut |b| {
                        runs_of(b).iter().map(html_run).collect()
                    }));
                }
            }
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

/// The font and the colour table of an RTF file, filled while the body is written.
struct RtfTables {
    /// `fonts[0]` is the font of the document.
    fonts: Vec<String>,
    colors: Vec<[u8; 3]>,
}

impl RtfTables {
    fn font(&mut self, name: &str) -> usize {
        let name = safe_family(name);
        match self.fonts.iter().position(|f| *f == name) {
            Some(i) => i,
            None => {
                self.fonts.push(name);
                self.fonts.len() - 1
            }
        }
    }

    /// The number of a colour in the table (the first entry, 0, is the automatic colour).
    fn color(&mut self, rgb: [u8; 3]) -> usize {
        match self.colors.iter().position(|c| *c == rgb) {
            Some(i) => i + 1,
            None => {
                self.colors.push(rgb);
                self.colors.len()
            }
        }
    }
}

/// The colour of the text of a link, when the run has no colour of its own.
const LINK_BLUE: [u8; 3] = [0x05, 0x63, 0xC1];

/// A run as RTF: a group with its character formatting, inside the field of its link.
fn rtf_run(run: &Run, tables: &mut RtfTables) -> String {
    let mut ctl = String::new();
    if let Some(family) = run.style.family.as_deref() {
        let font = tables.font(family);
        if font != 0 {
            ctl.push_str(&format!("\\f{font}"));
        }
    }
    if run.style.bold {
        ctl.push_str("\\b");
    }
    if run.style.italic {
        ctl.push_str("\\i");
    }
    let color = run.style.color.or(run.link.is_some().then_some(LINK_BLUE));
    if let Some(color) = color {
        ctl.push_str(&format!("\\cf{}", tables.color(color)));
    }
    if run.link.is_some() {
        ctl.push_str("\\ul");
    }
    let text = rtf_escape(&run.text);
    let inner = if ctl.is_empty() {
        text
    } else {
        format!("{{{ctl} {text}}}")
    };
    match &run.link {
        Some(url) => {
            let url = rtf_escape(&url.replace('"', "%22"));
            format!("{{\\field{{\\*\\fldinst HYPERLINK \"{url}\"}}{{\\fldrslt {inner}}}}}")
        }
        None => inner,
    }
}

pub fn rtf(flow: &Flow) -> String {
    let mut tables = RtfTables {
        fonts: vec![
            flow.default_family
                .as_deref()
                .map(safe_family)
                .filter(|f| !f.is_empty())
                .unwrap_or_else(|| "Arial".into()),
        ],
        colors: Vec::new(),
    };
    let mut body = String::new();
    for block in &flow.blocks {
        let text = runs_of(block)
            .iter()
            .map(|r| rtf_run(r, &mut tables))
            .collect::<String>();
        match block.kind {
            Kind::Paragraph => body.push_str(&format!("\\pard\\sa120\\f0\\fs22 {text}\\par\n")),
            Kind::Heading(n) => {
                let size = [40, 32, 26][usize::from(n.clamp(1, 3)) - 1];
                body.push_str(&format!(
                    "\\pard\\sb240\\sa120\\keepn\\f0\\b\\fs{size} {text}\\b0\\par\n"
                ));
            }
            Kind::Item => body.push_str(&format!(
                "\\pard\\li360\\fi-360\\sa60\\f0\\fs22 {}\\tab {text}\\par\n",
                rtf_escape(&block.marker)
            )),
            Kind::Picture(i) => {
                if let Some(p) = flow.pictures.get(i) {
                    body.push_str(&pictures::rtf(p));
                }
            }
            Kind::Table(i) => {
                if let Some(t) = flow.tables.get(i) {
                    body.push_str(&table_out::rtf(t, &mut |b| {
                        runs_of(b).iter().map(|r| rtf_run(r, &mut tables)).collect()
                    }));
                }
            }
        }
    }
    let fonts: String = tables
        .fonts
        .iter()
        .enumerate()
        .map(|(i, f)| format!("{{\\f{i}\\fswiss\\fcharset0 {};}}", rtf_escape(f)))
        .collect();
    let mut out = format!("{{\\rtf1\\ansi\\ansicpg1252\\deff0\\uc1{{\\fonttbl{fonts}}}");
    if !tables.colors.is_empty() {
        out.push_str("{\\colortbl;");
        for [r, g, b] in &tables.colors {
            out.push_str(&format!("\\red{r}\\green{g}\\blue{b};"));
        }
        out.push('}');
    }
    out.push_str("\n\\paperw11906\\paperh16838\\margl1417\\margr1417\\margt1417\\margb1417\n");
    out.push_str(&body);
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

const DOCUMENT_RELS_START: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
<Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/>";

/// The relationships of the document: the styles, then an external one for every link.
fn document_rels(links: &[Arc<str>], media: &pictures::Media) -> String {
    let mut out = String::from(DOCUMENT_RELS_START);
    for (i, url) in links.iter().enumerate() {
        out.push_str(&format!(
            "<Relationship Id=\"rId{}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink\" \
             Target=\"{}\" TargetMode=\"External\"/>",
            i + 2,
            xml_escape(url)
        ));
    }
    out.push_str(&media.relationships());
    out.push_str("</Relationships>");
    out
}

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

/// The addresses of the links of the document; the relationship of a link is `rId` and its
/// number + 2 (`rId1` is the styles).
#[derive(Default)]
struct Links(Vec<Arc<str>>);

impl Links {
    fn id(&mut self, url: &Arc<str>) -> String {
        let at = match self.0.iter().position(|u| u == url) {
            Some(i) => i,
            None => {
                self.0.push(url.clone());
                self.0.len() - 1
            }
        };
        format!("rId{}", at + 2)
    }
}

/// A run with text; the spaces at its ends are kept. The properties follow the order of the
/// schema: fonts, bold, italic, colour, underline.
fn run(run: &Run, links: &mut Links) -> String {
    let mut props = String::new();
    if let Some(family) = run.style.family.as_deref().map(safe_family)
        && !family.is_empty()
    {
        let f = xml_escape(&family);
        props.push_str(&format!(
            "<w:rFonts w:ascii=\"{f}\" w:hAnsi=\"{f}\" w:eastAsia=\"{f}\" w:cs=\"{f}\"/>"
        ));
    }
    if run.style.bold {
        props.push_str("<w:b/>");
    }
    if run.style.italic {
        props.push_str("<w:i/>");
    }
    let color = run.style.color.or(run.link.is_some().then_some(LINK_BLUE));
    if let Some(color) = color {
        props.push_str(&format!("<w:color w:val=\"{}\"/>", hex(color)));
    }
    if run.link.is_some() {
        props.push_str("<w:u w:val=\"single\"/>");
    }
    let props = if props.is_empty() {
        String::new()
    } else {
        format!("<w:rPr>{props}</w:rPr>")
    };
    let xml = format!(
        "<w:r>{props}<w:t xml:space=\"preserve\">{}</w:t></w:r>",
        xml_escape(&run.text)
    );
    match &run.link {
        Some(url) => format!(
            "<w:hyperlink r:id=\"{}\">{xml}</w:hyperlink>",
            links.id(url)
        ),
        None => xml,
    }
}

fn runs_xml(block: &Block, links: &mut Links) -> String {
    runs_of(block).iter().map(|r| run(r, links)).collect()
}

fn paragraph_xml(
    block: &Block,
    flow: &Flow,
    links: &mut Links,
    media: &mut pictures::Media,
) -> String {
    match block.kind {
        Kind::Paragraph => format!("<w:p>{}</w:p>", runs_xml(block, links)),
        Kind::Heading(n) => format!(
            "<w:p><w:pPr><w:pStyle w:val=\"Heading{}\"/></w:pPr>{}</w:p>",
            n.clamp(1, 3),
            runs_xml(block, links)
        ),
        Kind::Item => format!(
            "<w:p><w:pPr><w:tabs><w:tab w:val=\"left\" w:pos=\"360\"/></w:tabs>\
             <w:ind w:left=\"360\" w:hanging=\"360\"/></w:pPr>{}<w:r><w:tab/></w:r>{}</w:p>",
            run(&Run::plain(&block.marker), links),
            runs_xml(block, links)
        ),
        Kind::Picture(i) => flow
            .pictures
            .get(i)
            .map_or_else(String::new, |p| media.paragraph(p)),
        Kind::Table(i) => flow.tables.get(i).map_or_else(String::new, |t| {
            table_out::docx(t, &mut |b| paragraph_xml(b, flow, links, media))
        }),
    }
}

/// The document and the addresses of its links.
fn document_xml(flow: &Flow) -> (String, Links, pictures::Media) {
    let mut links = Links::default();
    let mut media = pictures::Media::default();
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" \
         xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><w:body>",
    );
    for (at, block) in flow.blocks.iter().enumerate() {
        out.push_str(&paragraph_xml(block, flow, &mut links, &mut media));
        // Word wants a paragraph after a table: between two tables, and at the end of the body.
        if matches!(block.kind, Kind::Table(_))
            && flow
                .blocks
                .get(at + 1)
                .is_none_or(|b| matches!(b.kind, Kind::Table(_)))
        {
            out.push_str("<w:p/>");
        }
    }
    // A4 with margins of 2.5 cm; a document must end with its section properties.
    out.push_str(
        "<w:sectPr><w:pgSz w:w=\"11906\" w:h=\"16838\"/>\
         <w:pgMar w:top=\"1417\" w:right=\"1417\" w:bottom=\"1417\" w:left=\"1417\" \
         w:header=\"708\" w:footer=\"708\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>",
    );
    (out, links, media)
}

/// The styles; the font of the document is the one of most of its text.
fn styles_xml(flow: &Flow) -> String {
    let family = flow
        .default_family
        .as_deref()
        .map(safe_family)
        .filter(|f| !f.is_empty())
        .unwrap_or_else(|| "Calibri".into());
    STYLES.replace("Calibri", &xml_escape(&family))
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
    let (document, links, media) = document_xml(flow);
    let content_types =
        CONTENT_TYPES.replace("</Types>", &format!("{}</Types>", media.content_types()));
    let mut files: Vec<(String, Vec<u8>)> = vec![
        ("[Content_Types].xml".into(), content_types.into_bytes()),
        ("_rels/.rels".into(), ROOT_RELS.as_bytes().to_vec()),
        ("word/document.xml".into(), document.into_bytes()),
        (
            "word/_rels/document.xml.rels".into(),
            document_rels(&links.0, &media).into_bytes(),
        ),
        ("word/styles.xml".into(), styles_xml(flow).into_bytes()),
        ("docProps/core.xml".into(), core_xml(title).into_bytes()),
    ];
    files.extend(media.files());
    zip(&files)
}

/// A ZIP archive of the files, each deflated; the time stamp is the fixed 1980-01-01.
pub fn zip<N: AsRef<str>, D: AsRef<[u8]>>(files: &[(N, D)]) -> Result<Vec<u8>, String> {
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
        let (name, data) = (name.as_ref(), data.as_ref());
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
