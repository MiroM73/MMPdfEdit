//! The fields of a printer's `DEVMODEW` the Print window shows and changes itself (#253): two-sided
//! printing and colour. The structure is kept as the bytes the driver gave, because its private
//! part follows the public one. Every access is checked against the buffer and against `dmSize`:
//! a driver may return an older, shorter structure.

use serde::{Deserialize, Serialize};

// The layout of `DEVMODEW`: 32 UTF-16 units of the device name, four 16-bit numbers, `dmFields`,
// eight 16-bit numbers, `dmColor`, `dmDuplex`.
const SIZE: usize = 68;
#[cfg(any(windows, test))]
const DRIVER_EXTRA: usize = 70;
const FIELDS: usize = 72;
const COLOR: usize = 92;
const DUPLEX: usize = 94;

const DM_COLOR: u32 = 0x0800;
const DM_DUPLEX: u32 = 0x1000;

const DMCOLOR_MONOCHROME: u16 = 1;
const DMCOLOR_COLOR: u16 = 2;
const DMDUP_SIMPLEX: u16 = 1;
const DMDUP_VERTICAL: u16 = 2;
const DMDUP_HORIZONTAL: u16 = 3;

/// The sides of the sheet that are printed and the edge of the **paper** it is turned over, also
/// for landscape: the driver knows the orientation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Sides {
    #[default]
    One,
    LongEdge,
    ShortEdge,
}

impl Sides {
    pub fn two(self) -> bool {
        self != Sides::One
    }
}

fn word(mode: &[u8], at: usize) -> Option<u16> {
    let bytes = mode.get(at..at + 2)?;
    Some(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn fields(mode: &[u8]) -> Option<u32> {
    let bytes = mode.get(FIELDS..FIELDS + 4)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

/// The structure has the 16-bit field at `at`: both the buffer and `dmSize` reach past it.
fn covers(mode: &[u8], at: usize) -> bool {
    mode.len() >= at + 2 && word(mode, SIZE).is_some_and(|size| usize::from(size) >= at + 2)
}

/// The value of a field the driver says it uses.
fn get(mode: &[u8], at: usize, bit: u32) -> Option<u16> {
    (covers(mode, at) && fields(mode)? & bit != 0).then(|| word(mode, at))?
}

/// Writes a field and its bit in `dmFields`; `false` (nothing changed) when the structure has none.
fn set(mode: &mut [u8], at: usize, bit: u32, value: u16) -> bool {
    let (true, Some(used)) = (covers(mode, at), fields(mode)) else {
        return false;
    };
    mode[at..at + 2].copy_from_slice(&value.to_le_bytes());
    mode[FIELDS..FIELDS + 4].copy_from_slice(&(used | bit).to_le_bytes());
    true
}

/// The bytes a driver reads from this structure (`dmSize` + `dmDriverExtra`), whatever the length
/// of the buffer is.
#[cfg(any(windows, test))]
pub fn declared_len(mode: &[u8]) -> usize {
    let part = |at| usize::from(word(mode, at).unwrap_or(0));
    part(SIZE) + part(DRIVER_EXTRA)
}

/// `None` = the driver does not use the field, or it holds an unknown value.
pub fn sides(mode: &[u8]) -> Option<Sides> {
    match get(mode, DUPLEX, DM_DUPLEX)? {
        DMDUP_SIMPLEX => Some(Sides::One),
        DMDUP_VERTICAL => Some(Sides::LongEdge),
        DMDUP_HORIZONTAL => Some(Sides::ShortEdge),
        _ => None,
    }
}

pub fn set_sides(mode: &mut [u8], sides: Sides) -> bool {
    let value = match sides {
        Sides::One => DMDUP_SIMPLEX,
        Sides::LongEdge => DMDUP_VERTICAL,
        Sides::ShortEdge => DMDUP_HORIZONTAL,
    };
    set(mode, DUPLEX, DM_DUPLEX, value)
}

/// The sides that are really printed: a printer that cannot do two prints on one, whatever is set.
/// `duplex` is what its driver says (`None` = nothing), asked only when it matters.
pub fn printed_sides(mode: &[u8], duplex: impl FnOnce() -> Option<bool>) -> Sides {
    match sides(mode) {
        Some(sides) if sides.two() && duplex() != Some(false) => sides,
        _ => Sides::One,
    }
}

/// `true` = colour, `false` = black and white, `None` = the driver does not say.
pub fn color(mode: &[u8]) -> Option<bool> {
    match get(mode, COLOR, DM_COLOR)? {
        DMCOLOR_COLOR => Some(true),
        DMCOLOR_MONOCHROME => Some(false),
        _ => None,
    }
}

pub fn set_color(mode: &mut [u8], color: bool) -> bool {
    let value = if color {
        DMCOLOR_COLOR
    } else {
        DMCOLOR_MONOCHROME
    };
    set(mode, COLOR, DM_COLOR, value)
}

/// The settings after the driver's property box was confirmed: `answer`, what the box gave. Only
/// black and white chosen `before` stays when the driver cannot keep it: `tried` is what it made
/// of `before` without a box (`None` = it was not asked or refused). Its box says colour then
/// whatever the user did, and the program draws in grey by itself.
pub fn after_box(before: &[u8], tried: Option<&[u8]>, mut answer: Vec<u8>) -> Vec<u8> {
    let lost = tried.is_some_and(|tried| color(tried) != Some(false));
    if color(before) == Some(false) && lost {
        set_color(&mut answer, false);
    }
    answer
}

/// The structure has both fields, so the window can change them.
pub fn can_change(mode: &[u8]) -> bool {
    covers(mode, COLOR) && covers(mode, DUPLEX)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A `DEVMODEW` of today's size (220 bytes) with four private bytes, without any field.
    pub(crate) fn sample() -> Vec<u8> {
        let mut mode = vec![0u8; 224];
        mode[SIZE..SIZE + 2].copy_from_slice(&220u16.to_le_bytes());
        mode[DRIVER_EXTRA..DRIVER_EXTRA + 2].copy_from_slice(&4u16.to_le_bytes());
        mode[220..].copy_from_slice(&[9, 8, 7, 6]);
        mode
    }

    #[test]
    fn fields_are_read_only_when_the_driver_uses_them() {
        let mut mode = sample();
        assert_eq!((sides(&mode), color(&mode)), (None, None));
        mode[DUPLEX] = 2;
        mode[COLOR] = 1;
        assert_eq!((sides(&mode), color(&mode)), (None, None));
        mode[FIELDS + 1] = 0x10;
        assert_eq!((sides(&mode), color(&mode)), (Some(Sides::LongEdge), None));
        mode[FIELDS + 1] = 0x18;
        assert_eq!(color(&mode), Some(false));
        mode[DUPLEX] = 77;
        assert_eq!(sides(&mode), None);
    }

    #[test]
    fn a_change_touches_only_its_field_and_its_bit() {
        let before = sample();
        let mut mode = before.clone();
        mode[FIELDS] = 1;
        for side in [Sides::LongEdge, Sides::ShortEdge, Sides::One] {
            assert!(set_sides(&mut mode, side));
            assert_eq!(sides(&mode), Some(side));
        }
        assert_eq!(mode[FIELDS..FIELDS + 4], [1, 0x10, 0, 0]);
        for on in [false, true] {
            assert!(set_color(&mut mode, on));
            assert_eq!(color(&mode), Some(on));
        }
        assert_eq!(mode[FIELDS..FIELDS + 4], [1, 0x18, 0, 0]);
        // dmColor at 92 = 2, dmDuplex at 94 = 1; all the rest is as before.
        assert_eq!(mode[92..96], [2, 0, 1, 0]);
        assert_eq!(mode[96..], before[96..]);
        assert_eq!(mode[..FIELDS], before[..FIELDS]);
    }

    #[test]
    fn a_short_structure_is_neither_read_nor_written() {
        let mut full = sample();
        set_sides(&mut full, Sides::LongEdge);
        set_color(&mut full, false);
        // Cut anywhere, also in the middle of a field: no panic, and no field past the end.
        for len in 0..=full.len() {
            let mut cut = full[..len].to_vec();
            assert_eq!(sides(&cut).is_some(), len >= 96, "{len}");
            assert_eq!(color(&cut).is_some(), len >= 94, "{len}");
            assert_eq!(set_sides(&mut cut, Sides::One), len >= 96, "{len}");
            assert_eq!(can_change(&cut), len >= 96, "{len}");
            declared_len(&cut);
        }
        // The buffer is long enough, but `dmSize` says the structure ends before the fields: what
        // is there belongs to the driver.
        for (size, colour, duplex) in [(92u16, false, false), (94, true, false), (96, true, true)] {
            let mut old = full.clone();
            old[SIZE..SIZE + 2].copy_from_slice(&size.to_le_bytes());
            assert_eq!(color(&old).is_some(), colour);
            assert_eq!(sides(&old).is_some(), duplex);
            let before = old.clone();
            assert_eq!(set_sides(&mut old, Sides::ShortEdge), duplex);
            assert_eq!(old == before, !duplex);
        }
    }

    #[test]
    fn two_sides_are_printed_unless_the_printer_cannot() {
        let mut mode = sample();
        // Nothing set or one side: the driver is not even asked.
        let unasked = || panic!("asked");
        assert_eq!(printed_sides(&mode, unasked), Sides::One);
        assert_eq!(printed_sides(&[], unasked), Sides::One);
        set_sides(&mut mode, Sides::One);
        assert_eq!(printed_sides(&mode, unasked), Sides::One);
        for sides in [Sides::LongEdge, Sides::ShortEdge] {
            set_sides(&mut mode, sides);
            assert_eq!(printed_sides(&mode, || Some(true)), sides);
            assert_eq!(printed_sides(&mode, || None), sides);
            assert_eq!(printed_sides(&mode, || Some(false)), Sides::One);
        }
    }

    #[test]
    fn black_and_white_outlives_a_box_that_cannot_keep_it() {
        let with = |color: bool| {
            let mut mode = sample();
            set_color(&mut mode, color);
            mode
        };
        let (colour, grey) = (with(true), with(false));
        // The box also changed the orientation.
        let mut answer = colour.clone();
        answer[76] = 2;
        // The driver turns it back to colour, or drops the field: the choice stays, and so does
        // all else of the answer.
        for tried in [&colour, &sample()] {
            let after = after_box(&grey, Some(tried), answer.clone());
            assert_eq!((color(&after), after[76]), (Some(false), 2));
        }
        // The driver keeps it, or nobody knows: colour was chosen in the box.
        assert_eq!(after_box(&grey, Some(&grey), answer.clone()), answer);
        assert_eq!(after_box(&grey, None, answer.clone()), answer);
        // Colour or nothing was chosen before: the box wins.
        assert_eq!(after_box(&colour, Some(&colour), grey.clone()), grey);
        assert_eq!(after_box(&[], None, grey.clone()), grey);
        assert_eq!(after_box(&colour, Some(&colour), answer.clone()), answer);
    }

    #[test]
    fn the_declared_length_has_the_private_part() {
        assert_eq!(declared_len(&sample()), 224);
        assert_eq!(declared_len(&[]), 0);
    }
}
