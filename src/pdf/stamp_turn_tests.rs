//! Turned stamps in the file (#132), looked at with PDFium.

use std::sync::Arc;

use super::*;
use crate::pdf::picture::EncodedImage;
use crate::pdf::stamp::{Stamp, StampLook, turned_bounds};

fn turned(rect: TextRect, angle: f32, look: StampLook) -> Stamp {
    Stamp {
        page: 0,
        rect,
        opacity: 1.0,
        comment: String::new(),
        look,
        angle,
    }
}

/// Red and green on top, blue and see-through at the bottom.
fn four_colours() -> Arc<EncodedImage> {
    let pixels = [230, 0, 0, 255, 0, 230, 0, 255, 0, 0, 230, 255, 0, 0, 0, 0];
    Arc::new(EncodedImage::from_pixels(2, 2, 4, pixels.to_vec(), 0).unwrap())
}

fn name([r, g, b]: [u8; 3]) -> char {
    match (r > 150, g > 150, b > 150) {
        (true, true, true) => 'w',
        (true, false, false) => 'r',
        (false, true, false) => 'g',
        (false, false, true) => 'b',
        _ => '?',
    }
}

/// The colours at the middles of the quarters of the unturned box `r`, the box turned by `angle`
/// degrees clockwise about its middle: top left, top right, bottom left, bottom right.
fn quarters_of(pixels: &Pixels<'_>, r: TextRect, angle: f32) -> [char; 4] {
    let (w, h) = (r.x1 - r.x0, r.y1 - r.y0);
    let (cx, cy) = ((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0);
    let (s, c) = angle.to_radians().sin_cos();
    [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)].map(|(x, y): (f32, f32)| {
        let (lx, ly) = (x * w / 4.0, y * h / 4.0);
        name(pixels.at(cx + lx * c - ly * s, cy + lx * s + ly * c))
    })
}

fn stamp_of(read: &[Listed]) -> Stamp {
    let Annot::Stamp(stamp) = &read[0].annot else {
        panic!("not a stamp");
    };
    stamp.clone()
}

/// The `/Rect` of the first annotation of page 0, as the file has it.
fn file_rect(bytes: &[u8]) -> [f32; 4] {
    let doc = Document::load_mem(bytes).unwrap();
    let page = doc.get_pages()[&1];
    let annots = doc.get_page_annotations(page).unwrap();
    let rect = annots[0].get(b"Rect").unwrap().as_array().unwrap();
    let n = |i: usize| rect[i].as_float().unwrap();
    [n(0), n(1), n(2), n(3)]
}

/// How many forms the appearance of the first annotation of page 0 draws through `/MMWrap` before
/// it comes to one that is not ours: 0 for the form of the file, 1 for a turned stamp.
fn wrapping(bytes: &[u8]) -> usize {
    let doc = Document::load_mem(bytes).unwrap();
    let page = doc.get_pages()[&1];
    let annot = doc.get_page_annotations(page).unwrap()[0];
    let ap = annot.get(b"AP").unwrap().as_dict().unwrap();
    let mut id = ap.get(b"N").unwrap().as_reference().unwrap();
    let mut depth = 0;
    while let Ok(inner) = doc
        .get_object(id)
        .unwrap()
        .as_stream()
        .unwrap()
        .dict
        .get(b"MMWrap")
        .and_then(Object::as_dict)
        .and_then(|w| w.get(b"Inner"))
        .and_then(Object::as_reference)
    {
        id = inner;
        depth += 1;
    }
    depth
}

fn close_to(a: (f32, f32), b: (f32, f32), by: f32) -> bool {
    (a.0 - b.0).abs() < by && (a.1 - b.1).abs() < by
}

fn size_of(r: TextRect) -> (f32, f32) {
    (r.x1 - r.x0, r.y1 - r.y0)
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.05
}

#[test]
fn a_turned_picture_is_turned_the_right_way_and_not_stretched() {
    for rotate in [0, 90, 180, 270] {
        let (width, height) = geometry(rotate).view_size();
        let upright = rect(
            width / 2.0 - 40.0,
            height / 2.0 - 20.0,
            width / 2.0 + 40.0,
            height / 2.0 + 20.0,
        );
        for angle in [90.0, 30.0, 200.0] {
            let stamp = turned(upright, angle, StampLook::Image(four_colours()));
            let Some((_, after)) = write_and_look(rotate, Annot::Stamp(stamp)) else {
                return;
            };
            let pixels = Pixels::new(&after.drawn, width);
            // The picture is 2 x 2, so the quarters are its pixels: they keep their order round the
            // middle, turned with the stamp.
            let names = quarters_of(&pixels, upright, angle);
            let first = ['r', 'g', 'b', 'w'];
            assert_eq!(names, first, "{rotate} {angle}");
        }
    }
}

#[test]
fn a_turned_stamp_is_read_back_with_its_angle_and_box_and_does_not_grow() {
    for rotate in [0, 90] {
        let (width, height) = geometry(rotate).view_size();
        let upright = rect(width - 130.0, height - 80.0, width - 50.0, height - 40.0);
        let first = turned(upright, 30.0, StampLook::Image(four_colours()));
        let base = saved(document(1, rotate));
        let mut s = session(&base, None);
        s.apply(None, Some(Annot::Stamp(first.clone()))).unwrap();
        let mut bytes = whole(&mut s);
        let wanted = turned_bounds(upright, 30.0);
        let mut rects = Vec::new();
        for pass in 0..3 {
            let mut again = session(&bytes, None);
            let listed = again.annotations();
            let read = stamp_of(&listed);
            assert!(close(read.angle, 30.0), "{rotate} {pass}: {}", read.angle);
            assert!(near(read.rect, upright), "{rotate} {pass}: {:?}", read.rect);
            assert!(near(read.bounds(), wanted));
            // Moving it by a few points writes the box again, the picture stays.
            let mut moved = read.clone();
            moved.rect = rect(upright.x0 - 3.0, upright.y0, upright.x1 - 3.0, upright.y1);
            again
                .apply(Some(listed[0].key), Some(Annot::Stamp(moved)))
                .unwrap();
            assert!(again.tail().unwrap().bytes.len() < 2048);
            bytes = whole(&mut again);
            // And back.
            let mut back = session(&bytes, None);
            let listed = back.annotations();
            let mut stamp = stamp_of(&listed);
            stamp.rect = upright;
            back.apply(Some(listed[0].key), Some(Annot::Stamp(stamp)))
                .unwrap();
            bytes = whole(&mut back);
            rects.push(file_rect(&bytes));
        }
        assert!(
            rects.windows(2).all(|w| w[0] == w[1]),
            "{rotate}: {rects:?}"
        );
    }
}

#[test]
fn a_text_stamp_turned_by_a_quarter_fills_the_box_that_holds_it() {
    let font = font();
    let layout = crate::pdf::stamp::text_layout(&font, "APPROVED", "");
    let (width, _) = geometry(0).view_size();
    let at = (150.0, 80.0);
    let upright = rect(
        at.0 - layout.width / 2.0,
        at.1 - layout.height / 2.0,
        at.0 + layout.width / 2.0,
        at.1 + layout.height / 2.0,
    );
    let look = StampLook::Text {
        label: "APPROVED".into(),
        line: String::new(),
        color: [230, 0, 0],
        font: font.name().to_owned(),
    };
    for angle in [90.0, 30.0] {
        let stamp = turned(upright, angle, look.clone());
        let Some((_, after)) = write_and_look(0, Annot::Stamp(stamp.clone())) else {
            return;
        };
        let drawn = Pixels::new(&after.drawn, width);
        let found = drawn
            .bounds(|x, y, p| x > 20.0 && y > 5.0 && red(x, y, p))
            .unwrap();
        let wanted = stamp.bounds();
        assert!(
            (found.x0 - wanted.x0).abs() < 3.0
                && (found.y0 - wanted.y0).abs() < 3.0
                && (found.x1 - wanted.x1).abs() < 3.0
                && (found.y1 - wanted.y1).abs() < 3.0,
            "{angle}: {found:?} is not {wanted:?}"
        );
    }
}

/// A stamp of another program: a box of its own that does not start at 0, 0 and a matrix that
/// turns it a quarter. Red below, blue above (user space), 50 x 100 on the page.
fn foreign(rotate: i64) -> Vec<u8> {
    let mut doc = document(1, rotate);
    let form = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![20.into(), 20.into(), 120.into(), 70.into()],
            "Matrix" => vec![0.into(), 1.into(), (-1).into(), 0.into(), 0.into(), 0.into()],
        },
        b"1 0 0 rg 20 20 50 50 re f 0 0 1 rg 70 20 50 50 re f".to_vec(),
    ));
    let annot = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Stamp",
        "Rect" => vec![100.into(), 60.into(), 150.into(), 160.into()],
        "F" => 4,
        "AP" => dictionary! { "N" => form },
    });
    let pages = doc.get_pages();
    doc.get_object_mut(pages[&1])
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set("Annots", vec![Object::Reference(annot)]);
    saved(doc)
}

/// The bounds of the red and of the blue pixels of what PDFium draws.
fn coloured(bytes: &[u8], rotate: i64) -> Option<(TextRect, TextRect, Vec<u8>)> {
    let seen = look(bytes, None, 0)?;
    let width = geometry(rotate).view_size().0;
    let pixels = Pixels::new(&seen.drawn, width);
    let red = pixels.bounds(|_, _, p| name(p) == 'r')?;
    let blue = pixels.bounds(|_, _, p| name(p) == 'b')?;
    Some((red, blue, seen.drawn))
}

#[test]
fn a_stamp_of_another_program_is_wrapped_once_and_turned_back_to_what_it_was() {
    for rotate in [0, 90] {
        let base = foreign(rotate);
        let Some((red, blue, original)) = coloured(&base, rotate) else {
            return;
        };
        let before = stamp_of(&session(&base, None).annotations());
        assert!(close(before.angle, 0.0));
        let mut bytes = base.clone();
        let mut sizes = Vec::new();
        // Turned three times, from the file each time (saved and opened in between).
        for angle in [90.0, 30.0, 200.0, 0.0] {
            let mut turning = session(&bytes, None);
            let listed = turning.annotations();
            let mut now = stamp_of(&listed);
            now.angle = angle;
            turning
                .apply(Some(listed[0].key), Some(Annot::Stamp(now)))
                .unwrap();
            let tail = turning.tail().unwrap().bytes.len();
            assert!(tail < 4096, "{rotate} {angle}: {tail} bytes");
            sizes.push(tail);
            bytes = whole(&mut turning);
            let read = stamp_of(&session(&bytes, None).annotations());
            assert!(close(read.angle, angle), "{rotate}: {}", read.angle);
            assert_eq!(
                wrapping(&bytes),
                usize::from(angle != 0.0),
                "{rotate} {angle}"
            );
            assert!(
                (size_of(read.rect).0 - size_of(before.rect).0).abs() < 0.1
                    && (size_of(read.rect).1 - size_of(before.rect).1).abs() < 0.1,
                "{rotate} {angle}: {:?} is not {:?}",
                read.rect,
                before.rect
            );
            if angle == 90.0 {
                let Some((red90, blue90, _)) = coloured(&bytes, rotate) else {
                    return;
                };
                // The two halves are as large as before, and the line from the red one to the blue
                // one is turned a quarter clockwise (view coordinates, y down: (x, y) to (-y, x)).
                let sizes = [size_of(red), size_of(blue), size_of(red90), size_of(blue90)];
                assert!(
                    sizes.iter().all(|s| close_to(*s, sizes[0], 2.0)),
                    "{rotate}: {sizes:?}"
                );
                let to_blue = |r: TextRect, b: TextRect| {
                    (
                        (b.x0 + b.x1 - r.x0 - r.x1) / 2.0,
                        (b.y0 + b.y1 - r.y0 - r.y1) / 2.0,
                    )
                };
                let (x, y) = to_blue(red, blue);
                assert!(
                    close_to(to_blue(red90, blue90), (-y, x), 2.0),
                    "{rotate}: {red90:?} {blue90:?}"
                );
            }
        }
        // The wrapper is of one level and the file does not grow by more than a form each time.
        assert!(sizes.iter().all(|&s| s < 2500), "{sizes:?}");
        let doc = Document::load_mem(&bytes).unwrap();
        let nested = doc
            .objects
            .values()
            .filter_map(|o| o.as_stream().ok())
            .filter(|s| s.dict.has(b"MMWrap"))
            .count();
        assert!(nested <= 3, "{rotate}: {nested} wrappers");
        // Turned back to 0 it is the appearance of the file again, drawn as before.
        let Some((_, _, drawn)) = coloured(&bytes, rotate) else {
            return;
        };
        assert!(drawn == original, "{rotate}: it does not look as before");
    }
}

#[test]
fn turning_is_one_step_that_can_be_undone() {
    let base = saved(document(1, 0));
    let mut s = session(&base, None);
    let upright = rect(150.0, 80.0, 230.0, 120.0);
    let placed = turned(upright, 0.0, StampLook::Image(four_colours()));
    let applied = s.apply(None, Some(Annot::Stamp(placed))).unwrap();
    let key = applied.key;
    let mut stamp = stamp_of(&s.annotations());
    stamp.angle = 45.0;
    let turn = s
        .apply(Some(key), Some(Annot::Stamp(stamp.clone())))
        .unwrap();
    assert!(close(stamp_of(&s.annotations()).angle, 45.0));
    s.revert(&[turn]);
    assert!(close(stamp_of(&s.annotations()).angle, 0.0));
}

#[test]
fn a_stamp_that_is_not_turned_is_written_as_before() {
    let base = saved(document(1, 0));
    let mut s = session(&base, None);
    let upright = rect(150.0, 80.0, 230.0, 120.0);
    s.apply(
        None,
        Some(Annot::Stamp(turned(
            upright,
            0.0,
            StampLook::Image(four_colours()),
        ))),
    )
    .unwrap();
    let bytes = whole(&mut s);
    let doc = Document::load_mem(&bytes).unwrap();
    let page = doc.get_pages()[&1];
    let annot = doc.get_page_annotations(page).unwrap()[0];
    assert!(!annot.has(b"MMStamp"));
    let wrappers = doc
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .filter(|s| s.dict.has(b"MMWrap"))
        .count();
    assert_eq!(wrappers, 0);
}

#[test]
fn a_stamp_resized_by_another_program_is_read_unturned() {
    let base = saved(document(1, 0));
    let mut s = session(&base, None);
    let upright = rect(150.0, 80.0, 230.0, 120.0);
    s.apply(
        None,
        Some(Annot::Stamp(turned(
            upright,
            30.0,
            StampLook::Image(four_colours()),
        ))),
    )
    .unwrap();
    let bytes = whole(&mut s);
    let mut doc = Document::load_mem(&bytes).unwrap();
    let page = doc.get_pages()[&1];
    let annots = doc
        .get_dictionary(page)
        .unwrap()
        .get(b"Annots")
        .unwrap()
        .clone();
    let annot_id = match &annots {
        Object::Array(a) => a[0].as_reference().unwrap(),
        Object::Reference(r) => doc.get_object(*r).unwrap().as_array().unwrap()[0]
            .as_reference()
            .unwrap(),
        _ => panic!(),
    };
    // Another program moved it (the box is the same size): the turn stays.
    let mut moved = doc.clone();
    let r = file_rect(&bytes);
    moved
        .get_object_mut(annot_id)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set(
            "Rect",
            vec![
                (r[0] + 5.0).into(),
                r[1].into(),
                (r[2] + 5.0).into(),
                r[3].into(),
            ],
        );
    let read = stamp_of(&session(&saved(moved), None).annotations());
    assert!(close(read.angle, 30.0));
    // And one that resized it: the turn is void and the box is what the file says.
    doc.get_object_mut(annot_id)
        .unwrap()
        .as_dict_mut()
        .unwrap()
        .set(
            "Rect",
            vec![
                r[0].into(),
                r[1].into(),
                (r[2] + 30.0).into(),
                (r[3] + 30.0).into(),
            ],
        );
    let read = stamp_of(&session(&saved(doc), None).annotations());
    assert!(close(read.angle, 0.0));
    assert!(size_of(read.rect).0 > size_of(turned_bounds(upright, 30.0)).0 + 20.0);
}

/// #101 with #132: a copy of a turned stamp of the file keeps its angle and shares the picture.
#[test]
fn a_copy_of_a_turned_stamp_of_the_file_is_turned_too() {
    let base = saved(document(1, 0));
    let mut first = session(&base, None);
    let upright = rect(150.0, 80.0, 210.0, 110.0);
    let placed = turned(upright, 30.0, StampLook::Image(four_colours()));
    first.apply(None, Some(Annot::Stamp(placed))).unwrap();
    let bytes = whole(&mut first);
    let mut again = session(&bytes, None);
    let mut copy = stamp_of(&again.annotations());
    copy.rect = rect(20.0, 80.0, 80.0, 110.0);
    again.apply(None, Some(Annot::Stamp(copy))).unwrap();
    assert!(again.tail().unwrap().bytes.len() < 2048);
    let bytes = whole(&mut again);
    let read = again.annotations();
    assert_eq!(read.len(), 2);
    for listed in read {
        let Annot::Stamp(stamp) = listed.annot else {
            panic!("not a stamp");
        };
        assert!(close(stamp.angle, 30.0));
    }
    let width = geometry(0).view_size().0;
    let Some(seen) = look(&bytes, None, 0) else {
        return;
    };
    for r in [upright, rect(20.0, 80.0, 80.0, 110.0)] {
        let names = quarters_of(&Pixels::new(&seen.drawn, width), r, 30.0);
        assert_eq!(names, ['r', 'g', 'b', 'w']);
    }
}
