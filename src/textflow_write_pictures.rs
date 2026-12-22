//! The pictures of the text flow in the writers (#193): HTML (`data:` URI), RTF (`\pict`) and Word
//! (`word/media/imageN.*` with an inline `w:drawing`).

use std::fmt::Write as _;
use std::sync::Arc;

use crate::textflow::FlowPicture;
use crate::textflow_pictures::{EMU_PER_POINT, PictureFormat};

/// The text area of the page the files are set to (A4 with margins of 2.5 cm), in points.
pub(crate) const AREA_WIDTH: f32 = 451.0;
const AREA_HEIGHT: f32 = 680.0;
const EMU_PER_PIXEL: i64 = 9525;
const EMU_PER_TWIP: i64 = 635;

/// The size of a picture in EMU: as on the page, made smaller in proportion to fit the text area.
pub fn fitted(p: &FlowPicture) -> (i64, i64) {
    let (w, h) = (p.width_emu.max(1) as f64, p.height_emu.max(1) as f64);
    let (max_w, max_h) = (
        f64::from(AREA_WIDTH * EMU_PER_POINT),
        f64::from(AREA_HEIGHT * EMU_PER_POINT),
    );
    let scale = (max_w / w).min(max_h / h).min(1.0);
    (
        ((w * scale).round() as i64).max(1),
        ((h * scale).round() as i64).max(1),
    )
}

/// Base64 (RFC 4648, with padding).
pub fn base64(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A paragraph of HTML with the picture in it.
pub fn html(p: &FlowPicture) -> String {
    let (w, h) = fitted(p);
    format!(
        "<p><img src=\"data:{};base64,{}\" width=\"{}\" height=\"{}\" alt=\"\"></p>\n",
        p.format.mime(),
        base64(&p.data),
        (w / EMU_PER_PIXEL).max(1),
        (h / EMU_PER_PIXEL).max(1)
    )
}

/// A paragraph of RTF with the picture in it (the bytes as hex digits, 128 to a line).
pub fn rtf(p: &FlowPicture) -> String {
    let (w, h) = fitted(p);
    let kind = match p.format {
        PictureFormat::Png => "pngblip",
        PictureFormat::Jpeg => "jpegblip",
    };
    let mut out = format!(
        "\\pard\\sa120{{\\pict\\{kind}\\picw{}\\pich{}\\picwgoal{}\\pichgoal{}\n",
        p.width_px,
        p.height_px,
        (w / EMU_PER_TWIP).max(1),
        (h / EMU_PER_TWIP).max(1)
    );
    for line in p.data.chunks(64) {
        for byte in line {
            let _ = write!(out, "{byte:02x}");
        }
        out.push('\n');
    }
    out.push_str("}\\par\n");
    out
}

/// The picture files of a Word document and the drawings that use them.
#[derive(Default)]
pub struct Media {
    files: Vec<(Arc<[u8]>, PictureFormat)>,
    drawings: usize,
}

impl Media {
    /// The number (from 1) of the file of `p`, which is added when it is new.
    fn file(&mut self, p: &FlowPicture) -> usize {
        let at = self
            .files
            .iter()
            .position(|(d, _)| Arc::ptr_eq(d, &p.data) || **d == *p.data);
        match at {
            Some(i) => i + 1,
            None => {
                self.files.push((p.data.clone(), p.format));
                self.files.len()
            }
        }
    }

    /// The paragraph of the picture: an inline drawing that points to its file by a relationship.
    pub fn paragraph(&mut self, p: &FlowPicture) -> String {
        let n = self.file(p);
        self.drawings += 1;
        let format = self.files[n - 1].1;
        let (w, h) = fitted(p);
        format!(
            "<w:p><w:r><w:drawing>\
             <wp:inline xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\" \
             xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" \
             xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\" \
             distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\">\
             <wp:extent cx=\"{w}\" cy=\"{h}\"/>\
             <wp:docPr id=\"{id}\" name=\"Picture {id}\"/>\
             <wp:cNvGraphicFramePr><a:graphicFrameLocks noChangeAspect=\"1\"/></wp:cNvGraphicFramePr>\
             <a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\">\
             <pic:pic><pic:nvPicPr><pic:cNvPr id=\"{id}\" name=\"image{n}.{ext}\"/><pic:cNvPicPr/></pic:nvPicPr>\
             <pic:blipFill><a:blip r:embed=\"rIdImg{n}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill>\
             <pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{w}\" cy=\"{h}\"/></a:xfrm>\
             <a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic>\
             </a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>",
            id = self.drawings,
            ext = format.extension()
        )
    }

    /// The relationships of the picture files.
    pub fn relationships(&self) -> String {
        let mut out = String::new();
        for (i, (_, format)) in self.files.iter().enumerate() {
            let _ = write!(
                out,
                "<Relationship Id=\"rIdImg{n}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/image\" \
                 Target=\"media/image{n}.{}\"/>",
                format.extension(),
                n = i + 1
            );
        }
        out
    }

    /// The `<Default>` entries of the picture types that occur.
    pub fn content_types(&self) -> String {
        let mut out = String::new();
        for format in [PictureFormat::Png, PictureFormat::Jpeg] {
            if self.files.iter().any(|(_, f)| *f == format) {
                let _ = write!(
                    out,
                    "<Default Extension=\"{}\" ContentType=\"{}\"/>",
                    format.extension(),
                    format.mime()
                );
            }
        }
        out
    }

    /// The picture files with their names in the package.
    pub fn files(&self) -> Vec<(String, Vec<u8>)> {
        self.files
            .iter()
            .enumerate()
            .map(|(i, (data, format))| {
                (
                    format!("word/media/image{}.{}", i + 1, format.extension()),
                    data.to_vec(),
                )
            })
            .collect()
    }
}

#[cfg(test)]
#[path = "textflow_write_pictures_tests.rs"]
mod tests;
