//! What the Header & Footer, Watermark and Bates Numbering window is set to (#106): kept in
//! `Config` (the last values and named presets), and turned into the texts of each page. Pure.

use serde::{Deserialize, Serialize};

use crate::pdf::marks::{MarkKind, Place, Values, bates, resolve};

/// The six places of a header and footer, in the order of [`MarkSettings::texts`].
pub const PLACES: [Place; 6] = [
    Place::TopLeft,
    Place::TopCentre,
    Place::TopRight,
    Place::BottomLeft,
    Place::BottomCentre,
    Place::BottomRight,
];

/// Points in a millimetre.
pub const MM: f32 = 72.0 / 25.4;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MarkSettings {
    /// PostScript name; empty: the font of the typewriter.
    pub font: String,
    /// Points.
    pub size: f32,
    pub color: [u8; 3],
    /// Percent.
    pub opacity: u8,
    /// From the left and right and from the top and bottom edge, in millimetres.
    pub margin: [f32; 2],
    /// Header and footer: top left, centre, right, bottom left, centre, right.
    pub texts: [String; 6],
    /// The number `{page}` has on the first page of the document.
    pub first_page: u32,
    /// Watermark: the text, or a picture.
    pub text: String,
    pub picture: bool,
    pub picture_path: String,
    /// Width of the picture in percent of the page.
    pub picture_width: u8,
    /// Degrees anticlockwise.
    pub angle: i16,
    pub behind: bool,
    /// Bates: what stands around the number, its first value and least number of digits.
    pub prefix: String,
    pub suffix: String,
    pub start: u64,
    pub digits: u8,
    /// Bates: index into [`PLACES`].
    pub place: usize,
}

impl Default for MarkSettings {
    fn default() -> Self {
        Self::of(MarkKind::HeaderFooter)
    }
}

impl MarkSettings {
    /// What a kind starts with.
    pub fn of(kind: MarkKind) -> Self {
        let watermark = kind == MarkKind::Watermark;
        let mut texts: [String; 6] = Default::default();
        texts[4] = "{page} / {pages}".to_owned();
        Self {
            font: String::new(),
            size: if watermark { 72.0 } else { 10.0 },
            color: if watermark { [200, 30, 30] } else { [0, 0, 0] },
            opacity: if watermark { 30 } else { 100 },
            margin: [15.0, 10.0],
            texts,
            first_page: 1,
            text: String::new(),
            picture: false,
            picture_path: String::new(),
            picture_width: 50,
            angle: 45,
            behind: false,
            prefix: String::new(),
            suffix: String::new(),
            start: 1,
            digits: 6,
            place: 5,
        }
    }

    /// Whether there is something to put on pages.
    pub fn has_content(&self, kind: MarkKind) -> bool {
        match kind {
            MarkKind::HeaderFooter => self.texts.iter().any(|t| !t.trim().is_empty()),
            MarkKind::Watermark if self.picture => !self.picture_path.is_empty(),
            MarkKind::Watermark => !self.text.trim().is_empty(),
            MarkKind::Bates => true,
        }
    }

    /// The texts of one page: `page` is its view index of `pages`, `nth` how many pages of this
    /// run come before it (Bates numbers count the pages marked).
    pub fn texts_of(
        &self,
        kind: MarkKind,
        (page, nth, pages): (usize, usize, usize),
        date: &str,
        name: &str,
    ) -> Vec<(Place, String)> {
        let first = self.first_page as usize;
        let number = self.start.saturating_add(nth as u64);
        let values = Values {
            page: page + first,
            pages: (pages + first).saturating_sub(1),
            date,
            name,
            bates: bates(
                &self.prefix,
                number,
                usize::from(self.digits.min(20)),
                &self.suffix,
            ),
        };
        let one = |place: Place, text: &str| {
            let text = resolve(text, &values);
            (!text.trim().is_empty()).then_some((place, text))
        };
        match kind {
            MarkKind::HeaderFooter => PLACES
                .iter()
                .zip(&self.texts)
                .filter_map(|(&place, text)| one(place, text))
                .collect(),
            MarkKind::Watermark if self.picture => Vec::new(),
            MarkKind::Watermark => one(Place::Middle, &self.text).into_iter().collect(),
            MarkKind::Bates => {
                let place = *PLACES.get(self.place).unwrap_or(&Place::BottomRight);
                one(place, "{bates}").into_iter().collect()
            }
        }
    }
}

/// Settings kept under a name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MarkPreset {
    pub name: String,
    /// `MarkKind::tag` of the kind it is for.
    pub kind: String,
    pub settings: MarkSettings,
}

impl Default for MarkPreset {
    fn default() -> Self {
        Self {
            name: String::new(),
            kind: MarkKind::HeaderFooter.tag().to_owned(),
            settings: MarkSettings::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_count_from_their_first_values() {
        let mut settings = MarkSettings::of(MarkKind::HeaderFooter);
        settings.first_page = 5;
        settings.texts[0] = "{name} {date}".to_owned();
        let texts = settings.texts_of(MarkKind::HeaderFooter, (2, 0, 10), "D", "N");
        assert_eq!(
            texts,
            vec![
                (Place::TopLeft, "N D".to_owned()),
                (Place::BottomCentre, "7 / 14".to_owned()),
            ]
        );
        let mut settings = MarkSettings::of(MarkKind::Bates);
        settings.prefix = "MM".to_owned();
        settings.start = 41;
        // The third of the pages marked, whatever its number in the document.
        assert_eq!(
            settings.texts_of(MarkKind::Bates, (9, 2, 10), "", ""),
            vec![(Place::BottomRight, "MM000043".to_owned())]
        );
    }
}
