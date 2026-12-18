//! TIFF pictures for Create PDF (#119): every page (image directory) of the file is a picture.
//! Black and white stays 1 bit, a palette stays a palette, 16 bit samples become 8 bit, alpha is
//! shown on white. The `tiff` crate decodes (LZW, deflate, PackBits, CCITT fax, JPEG in TIFF).

use std::io::{Read, Seek};

use crate::imagepdf_read::{
    Info, Kind, MAX_TIFF_PAGES, Picture, ReadError, Space, check_size, on_white, raw_picture,
    sane_dpi,
};

fn error(e: tiff::TiffError) -> ReadError {
    use tiff::TiffError;
    match e {
        TiffError::IoError(e) => ReadError::Io(e.to_string()),
        TiffError::UnsupportedError(e) => ReadError::Unsupported(format!("TIFF, {e}")),
        TiffError::LimitsExceeded => ReadError::TooBig {
            width: 0,
            height: 0,
        },
        other => ReadError::Damaged(format!("TIFF, {other}")),
    }
}

pub(crate) fn probe<R: Read + Seek>(r: &mut R) -> Result<Info, ReadError> {
    let mut d = tiff::decoder::Decoder::new(std::io::BufReader::new(r)).map_err(error)?;
    let (width, height) = d.dimensions().map_err(error)?;
    let mut pages = 1;
    while d.more_images() && pages < MAX_TIFF_PAGES {
        d.next_image().map_err(error)?;
        pages += 1;
    }
    check_size(u64::from(width), u64::from(height))?;
    Ok(Info {
        kind: Kind::Tiff,
        width,
        height,
        pages,
    })
}

pub(crate) fn read<R: Read + Seek>(r: &mut R) -> Result<Vec<Picture>, ReadError> {
    let mut d = tiff::decoder::Decoder::new(std::io::BufReader::new(r)).map_err(error)?;
    let mut out = Vec::new();
    loop {
        out.push(page(&mut d)?);
        if !d.more_images() {
            return Ok(out);
        }
        if out.len() >= MAX_TIFF_PAGES {
            return Err(ReadError::TooBig {
                width: 0,
                height: 0,
            });
        }
        d.next_image().map_err(error)?;
    }
}

fn page<R: Read + Seek>(d: &mut tiff::decoder::Decoder<R>) -> Result<Picture, ReadError> {
    use tiff::ColorType as C;
    use tiff::decoder::DecodingResult;
    use tiff::tags::Tag;
    let (width, height) = d.dimensions().map_err(error)?;
    check_size(u64::from(width), u64::from(height))?;
    let color = d.colortype().map_err(error)?;
    let unit = d
        .find_tag_unsigned::<u16>(Tag::ResolutionUnit)
        .ok()
        .flatten()
        .unwrap_or(2);
    let resolution = |d: &mut tiff::decoder::Decoder<R>, tag: Tag| {
        d.find_tag(tag).ok().flatten().and_then(|v| match v {
            tiff::decoder::ifd::Value::Rational(n, d) if d != 0 => Some(n as f32 / d as f32),
            _ => None,
        })
    };
    let scale = match unit {
        2 => 1.0,
        3 => 2.54,
        _ => 0.0,
    };
    let dpi = resolution(d, Tag::XResolution)
        .zip(resolution(d, Tag::YResolution))
        .and_then(|(x, y)| sane_dpi(x * scale, y * scale));
    let orientation = d
        .find_tag_unsigned::<u8>(Tag::Orientation)
        .ok()
        .flatten()
        .filter(|v| (1..=8).contains(v))
        .unwrap_or(1);
    let planar = d
        .find_tag_unsigned::<u16>(Tag::PlanarConfiguration)
        .ok()
        .flatten()
        .unwrap_or(1);
    if planar == 2 && !matches!(color, C::Gray(_) | C::Palette(_)) {
        return Err(ReadError::Unsupported(
            "TIFF, separate colour planes".into(),
        ));
    }
    let palette = if let C::Palette(bits) = color {
        let map = d
            .find_tag(Tag::ColorMap)
            .ok()
            .flatten()
            .and_then(|v| v.into_u16_vec().ok())
            .ok_or_else(|| ReadError::Damaged("TIFF, no colour map".into()))?;
        let n = 1usize << bits.min(8);
        if map.len() < 3 * n {
            return Err(ReadError::Damaged("TIFF, short colour map".into()));
        }
        let mut table = Vec::with_capacity(3 * n);
        for i in 0..n {
            table.extend([map[i], map[n + i], map[2 * n + i]].map(|v| (v >> 8) as u8));
        }
        Some(table)
    } else {
        None
    };
    let samples: Vec<u8> = match d.read_image().map_err(error)? {
        DecodingResult::U8(v) => v,
        DecodingResult::U16(v) => v.iter().map(|&x| (x >> 8) as u8).collect(),
        _ => return Err(ReadError::Unsupported("TIFF, sample format".into())),
    };
    let (w, h) = (width as usize, height as usize);
    let (space, bits, channels) = match color {
        C::Gray(b @ (1 | 2 | 4 | 8)) => (Space::Gray, b, 1usize),
        C::Gray(16) => (Space::Gray, 8, 1),
        C::GrayA(8 | 16) => (Space::Gray, 8, 2),
        C::Palette(b @ (1 | 2 | 4 | 8)) => (
            Space::Indexed {
                palette: palette.unwrap_or_default(),
            },
            b,
            1,
        ),
        C::RGB(8 | 16) => (Space::Rgb, 8, 3),
        C::RGBA(8 | 16) => (Space::Rgb, 8, 4),
        C::CMYK(8 | 16) => (Space::Cmyk, 8, 4),
        other => return Err(ReadError::Unsupported(format!("TIFF, {other:?}"))),
    };
    // Samples of up to 8 bits are packed in rows padded to bytes; 16 bit ones were made 8 bit.
    let expected = if bits < 8 {
        (w * usize::from(bits)).div_ceil(8) * h
    } else {
        w * h * channels
    };
    if samples.len() < expected {
        return Err(ReadError::Damaged("TIFF, pixels cut short".into()));
    }
    let samples = &samples[..expected];
    let stored = match (&space, channels) {
        (Space::Gray, 2) | (Space::Rgb, 4) => on_white(samples, channels),
        _ => samples.to_vec(),
    };
    Ok(raw_picture(
        width,
        height,
        dpi,
        orientation,
        space,
        bits,
        &stored,
    ))
}
