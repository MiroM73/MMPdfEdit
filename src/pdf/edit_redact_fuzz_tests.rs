//! Redaction (#108) compared with PDFium on pages nobody would write: random text operators in
//! pages and forms. What PDFium finds in the area must be gone, whatever else is on the page has
//! to stay where it was.

use lopdf::dictionary;

use super::redact::{Rasters, apply, verify};
use super::redact_tests::{Builder, fonts, form, on_first, rect};
use super::*;

/// The characters PDFium finds on the first page with their boxes (by ink); `None` without PDFium.
pub(super) fn characters(bytes: &[u8]) -> Option<Vec<(char, UserRect)>> {
    let _engine = crate::pdf::pdfium::lock_engine();
    crate::pdf::pdfium::PdfiumBackend::load().ok()?;
    let pdfium = crate::pdf::pdfium::shared();
    let doc = pdfium.load_pdf_from_byte_slice(bytes, None).ok()?;
    let page = doc.pages().get(0).ok()?;
    let text = page.text().ok()?;
    let chars = text.chars();
    let list = chars.iter().filter_map(|c| {
        let b = c.tight_bounds().ok()?;
        let area = rect(
            b.left().value,
            b.bottom().value,
            b.right().value,
            b.top().value,
        );
        Some((c.unicode_char()?, area))
    });
    let list = list.filter(|(c, _)| !c.is_whitespace()).collect();
    Some(list)
}

struct Random(u32);

impl Random {
    fn below(&mut self, n: u32) -> u32 {
        self.0 = self.0.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (self.0 >> 16) % n
    }

    fn pick<'a>(&mut self, list: &[&'a str]) -> &'a str {
        list[self.below(list.len() as u32) as usize]
    }

    fn number(&mut self, low: i32, high: i32) -> String {
        let v = low * 10 + self.below(((high - low) * 10) as u32) as i32;
        format!("{}", f64::from(v) / 10.0)
    }

    fn word(&mut self) -> String {
        let length = 1 + self.below(8);
        (0..length)
            .map(|_| char::from(b'A' + self.below(26) as u8))
            .collect()
    }

    /// A content of text operators; forms are drawn when there are some.
    fn content(&mut self, forms: &[&str]) -> String {
        let mut out = String::from("/F1 12 Tf ");
        let mut depth = 0;
        for _ in 0..4 + self.below(5) {
            match self.below(9) {
                0 => {
                    out.push_str("q ");
                    depth += 1;
                }
                1 if depth > 0 => {
                    out.push_str("Q ");
                    depth -= 1;
                }
                2 => {
                    let (x, y) = (self.number(-40, 40), self.number(-40, 40));
                    let turn = self.pick(&[
                        "1 0 0 1",
                        "1 0 0 1",
                        "0.8 0 0 1.2",
                        "0.98 0.17 -0.17 0.98",
                        "1 0 0.2 1",
                    ]);
                    out.push_str(&format!("{turn} {x} {y} cm "));
                }
                3 => out.push_str(&format!("{} Tz ", self.number(50, 150))),
                4 => out.push_str(&format!("{} Ts ", self.number(-5, 8))),
                5 => out.push_str(&format!("{} Tc ", self.number(-1, 4))),
                6 => out.push_str(&format!("{} TL ", self.number(8, 20))),
                7 if !forms.is_empty() => {
                    out.push_str(&format!("{} Do ", self.pick(forms)));
                }
                _ => {}
            }
            if self.below(3) > 0 {
                out.push_str("BT ");
                let (x, y) = (self.number(50, 200), self.number(660, 740));
                out.push_str(&format!("{x} {y} Td "));
                for _ in 0..1 + self.below(5) {
                    let (a, b) = (self.word(), self.word());
                    let v = self.number(-900, 900);
                    let part = match self.below(8) {
                        0 => format!("[({a}) {v} ({b})] TJ "),
                        1 => format!("({a}) ' "),
                        2 => format!("{} 1 ({a} {b}) \" ", self.number(0, 9)),
                        3 => format!("T* ({a}) Tj "),
                        4 => format!("{} Tw ({a} {b}) Tj ", self.number(0, 9)),
                        5 => format!("/F1 {} Tf ({a}) Tj ", self.number(6, 20)),
                        6 => format!("[{v}] TJ ({a}) Tj "),
                        _ => format!("({a}) Tj "),
                    };
                    out.push_str(&part);
                }
                out.push_str("ET ");
            }
        }
        out
    }
}

fn file(seed: u32) -> Vec<u8> {
    let mut random = Random(seed.wrapping_mul(2_654_435_761));
    let mut builder = Builder::new();
    let mut names = dictionary! {};
    let unit = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let text = random.content(&[]);
    // One with resources of its own and one without, which draws the first.
    let first = builder.doc.add_object(form(&unit, Some(fonts()), &text));
    names.set("A", first);
    let text = random.content(&[]) + " /A Do";
    let second = builder.doc.add_object(form(&unit, None, &text));
    names.set("B", second);
    let mut resources = fonts();
    resources.set("XObject", names);
    let text = random.content(&["/A", "/B"]);
    builder.page(text, resources);
    builder.bytes()
}

#[test]
fn what_pdfium_finds_in_an_area_is_gone_and_nothing_else() {
    let area = rect(150.0, 690.0, 230.0, 712.0);
    let areas = on_first(area);
    let (mut pictures, mut removed) = (0, 0);
    let count = 150;
    for seed in 0..count {
        let before = file(seed);
        let Some(old) = characters(&before) else {
            return;
        };
        let Ok(done) = apply(&before, None, &areas, &Rasters::new()) else {
            pictures += 1;
            continue;
        };
        assert_eq!(verify(&done.bytes, None, &areas).unwrap(), [], "{seed}");
        let new = characters(&done.bytes).unwrap();
        let meets = |r: &UserRect, by: f32| {
            r.x0 < area.x1 - by && r.x1 > area.x0 + by && r.y0 < area.y1 - by && r.y1 > area.y0 + by
        };
        for (c, place) in &new {
            assert!(!meets(place, 0.3), "{seed}: {c} is left at {place:?}");
        }
        // The cell of a character is larger than its ink: half an em is near.
        let far = |list: &[(char, UserRect)]| -> Vec<(char, i32, i32)> {
            let list = list.iter().filter(|(_, r)| !meets(r, -14.0));
            let mut list: Vec<_> = list
                .map(|(c, r)| (*c, r.x0.round() as i32, r.y0.round() as i32))
                .collect();
            list.sort_unstable();
            list
        };
        let (old_far, new_far) = (far(&old), far(&new));
        // PDFium leaves out a letter that is twice in one place, so the lists are compared as sets.
        for (some, others) in [(&old_far, &new_far), (&new_far, &old_far)] {
            for a in some {
                let same = |b: &(char, i32, i32)| {
                    a.0 == b.0 && a.1.abs_diff(b.1) <= 1 && a.2.abs_diff(b.2) <= 1
                };
                assert!(others.iter().any(same), "{seed}: {a:?}");
            }
        }
        removed += done.removed.characters;
    }
    assert!(pictures * 3 < count * 2 && removed > 0);
}

impl Random {
    /// Paths, clips and pictures.
    fn drawing(&mut self, depth: usize) -> String {
        let mut out = String::new();
        for _ in 0..1 + self.below(6) {
            let colour = format!("0.{} 0.{} 0.9 ", 3 + self.below(6), 3 + self.below(6));
            let (x, y) = (self.number(60, 260), self.number(640, 730));
            let (w, h) = (self.number(1, 160), self.number(1, 60));
            let (u, v) = (self.number(60, 360), self.number(640, 760));
            let part = match self.below(if depth < 3 { 10 } else { 8 }) {
                0 => format!("{colour} rg {x} {y} {w} {h} re f "),
                1 => format!("{colour} rg {x} {y} {w} {h} re {u} {v} 30 20 re f* "),
                2 => format!(
                    "{colour} RG {} w {x} {y} m {u} {y} l S ",
                    self.number(0, 12)
                ),
                3 => format!(
                    "{colour} RG {} w {x} {y} m {x} {v} l S ",
                    self.number(0, 12)
                ),
                4 => format!(
                    "{colour} RG {} w [{w} 5] 3 d {x} {y} m {u} {v} l S [] 0 d ",
                    self.number(0, 6)
                ),
                5 => format!("{colour} RG {} w {x} {y} {w} {h} re S ", self.number(0, 4)),
                6 => format!("{} J ", self.below(3)),
                7 => format!("q {w} 0 0 {h} {x} {y} cm /Im Do Q "),
                8 => format!("q {x} {y} {w} {h} re W n {} Q ", self.drawing(depth + 1)),
                _ => format!(
                    "q {} 0 0 1 {} 0 cm {} Q ",
                    self.pick(&["1", "0.7", "-1"]),
                    self.number(0, 300),
                    self.drawing(depth + 1)
                ),
            };
            out.push_str(&part);
        }
        out
    }
}

#[test]
fn drawings_outside_of_an_area_stay_as_they_were() {
    let area = rect(150.0, 690.0, 230.0, 712.0);
    let areas = on_first(area);
    let count = 60;
    let mut pictures = 0;
    for seed in 0..count {
        let mut random = Random((seed + 7_u32).wrapping_mul(2_654_435_761));
        let data: Vec<u8> = (0..10_000u32).map(|i| (80 + i / 100) as u8).collect();
        let mut im = super::redact_more_tests::picture(
            "DeviceGray",
            8,
            "FlateDecode",
            super::redact_more_tests::flate(&data),
        );
        if random.below(2) == 0 {
            im.dict.set("Width", 10);
            im.dict.set("Height", 1000);
        }
        let mut builder = Builder::new();
        let im = builder.doc.add_object(im);
        let resources = dictionary! { "XObject" => dictionary! { "Im" => im } };
        let text = random.drawing(0);
        builder.page(text.clone(), resources);
        let before = builder.bytes();
        let Ok(done) = apply(&before, None, &areas, &Rasters::new()) else {
            pictures += 1;
            continue;
        };
        assert_eq!(
            verify(&done.bytes, None, &areas).unwrap(),
            [],
            "{seed}: {text}"
        );
        let (Some(old), Some(new)) = (
            super::tests::look(&before, None, 0),
            super::tests::look(&done.bytes, None, 0),
        ) else {
            return;
        };
        // Along an edge one row of pixels may have another shade: PDFium fits a lone rectangle to
        // the pixels, but not what is left of it. More than one row is damage.
        let differs = |at: usize| {
            let (x, y) = ((at % 600) as f32 + 0.5, 799.5 - (at / 600) as f32);
            let near = 5.0;
            let inside = x > area.x0 - near
                && x < area.x1 + near
                && y > area.y0 - near
                && y < area.y1 + near;
            let (p, q) = (&old.bare[at * 4..], &new.bare[at * 4..]);
            !inside && (0..3).any(|i| p[i].abs_diff(q[i]) > 60)
        };
        let block = |at: &usize| [0, 1, 600, 601].iter().all(|by| differs(at + by));
        let damage: Vec<usize> = (0..599 * 799).filter(block).collect();
        let first = damage.first().map(|at| (at % 600, 799 - at / 600));
        assert_eq!(damage.len(), 0, "{seed}: at {first:?}, {text}");
    }
    assert!(pictures * 3 < count * 2);
}
