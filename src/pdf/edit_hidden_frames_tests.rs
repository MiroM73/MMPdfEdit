//! Hidden layers and hidden text (#208): what the matrices (`cm`) and clip paths around removed
//! content still tell.

use std::time::{Duration, Instant};

use lopdf::{Dictionary, dictionary};

use super::hidden_tests::{BODY, LAYERS, Layered, TEXT, cleaned, content_of, same_look, try_clean};
use super::redact_tests::{form, numbers};
use super::*;

fn page(content: &str, more: Dictionary) -> Vec<u8> {
    let mut l = Layered::new();
    l.page(content, more);
    l.bytes()
}

/// The copy of a page with this content and what is left of the content; it looks the same.
fn copy_with(content: &str, more: Dictionary, items: &[Item]) -> String {
    let file = page(&format!("{BODY}{content}"), more);
    let new = cleaned(&file, items);
    same_look(&file, &new);
    content_of(&new, 0)
}

fn copy(content: &str, items: &[Item]) -> String {
    copy_with(content, Dictionary::new(), items)
}

/// The matrices of a content, each as the line that sets it.
fn matrices(content: &str) -> Vec<&str> {
    content
        .lines()
        .filter_map(|line| line.trim().strip_suffix(" cm"))
        .collect()
}

/// [`matrices`] with 4 digits: products are made in 32 bit, as readers do it.
fn rounded(content: &str) -> Vec<String> {
    let short = |n: &str| {
        let n: f64 = n.parse().unwrap();
        ((n * 1e4).round() / 1e4).to_string()
    };
    let line = |line: &str| line.split(' ').map(short).collect::<Vec<_>>().join(" ");
    matrices(content).into_iter().map(line).collect()
}

/// A letter in a hidden span of its own.
fn hidden(letter: char) -> String {
    format!("/OC /Off BDC BT /F1 12 Tf ({letter}) Tj ET EMC")
}

/// A letter in invisible text.
fn invisible(letter: char) -> String {
    format!("BT 3 Tr /F1 12 Tf ({letter}) Tj ET")
}

const SEEN: &str = "BT 0 Tr /F1 12 Tf (after) Tj ET";

#[test]
fn single_steps_between_hidden_letters_become_one() {
    for (letter, items) in [
        (hidden as fn(char) -> String, LAYERS),
        (invisible as fn(char) -> String, TEXT),
    ] {
        let (s, e, c) = (letter('S'), letter('E'), letter('C'));
        let left = copy(
            &format!(
                "q 1 0 0 1 50 650 cm {s} 1 0 0 1 8.004 0 cm {e} 1 0 0 1 7.99 0 cm {c}
                 1 0 0 1 8.6 0 cm {SEEN} Q"
            ),
            items,
        );
        assert_eq!(rounded(&left), ["1 0 0 1 74.594 650"], "{left}");
    }
}

/// Matrices and text moves between hidden and visible text of one text object.
#[test]
fn matrices_and_moves_in_one_text_object_lead_to_the_same_place() {
    let left = copy(
        "q 1 0 0 1 50 650 cm BT /F1 12 Tf 10 0 Td /OC /Off BDC (S) Tj EMC 1 0 0 1 8.004 0 cm
         7.99 0 Td /OC /Off BDC (E) Tj EMC 1 0 0 1 8.6 0 cm 9.1 0 Td (after) Tj ET Q",
        LAYERS,
    );
    assert_eq!(matrices(&left), ["1 0 0 1 66.604 650"], "{left}");
    for step in ["8.004", "7.99", "9.1"] {
        assert!(!left.contains(step), "{left}");
    }
}

/// Every letter is scaled and the scale taken back; states and graphics states are between them.
#[test]
fn chains_with_scales_states_and_graphics_states_become_one() {
    let (s, e, c) = (hidden('S'), hidden('E'), hidden('C'));
    let left = copy(
        &format!(
            "q 1 0 0 1 50 650 cm 2 0 0 2 0 0 cm {s} 0.5 0 0 0.5 0 0 cm 1 0 0 1 8.004 0 cm
             2 0 0 2 0 0 cm {e} 0.5 0 0 0.5 0 0 cm 1 0 0 1 7.99 0 cm {SEEN} Q"
        ),
        LAYERS,
    );
    assert_eq!(rounded(&left), ["1 0 0 1 65.994 650"], "{left}");
    let gs = dictionary! { "ExtGState" => dictionary! { "G" => dictionary! { "LW" => 2 } } };
    let left = copy_with(
        &format!(
            "q 1 0 0 1 50 650 cm q {s} Q 1 0 0 1 8.004 0 cm /G gs q 1 0 0 1 0 3.5 cm {e} Q q
             1 0 0 1 7.99 0 cm q {c} 1 0 0 1 8.6 0 cm {SEEN} Q Q Q"
        ),
        gs,
        LAYERS,
    );
    assert_eq!(rounded(&left), ["1 0 0 1 74.594 650"], "{left}");
}

/// Nothing is painted after the last step.
#[test]
fn a_step_after_the_last_hidden_letter_goes() {
    let (s, e) = (hidden('S'), hidden('E'));
    for end in ["Q", ""] {
        let left = copy(
            &format!("q 1 0 0 1 50 650 cm {s} 1 0 0 1 8.004 0 cm {e} 1 0 0 1 7.99 0 cm {end}"),
            LAYERS,
        );
        assert_eq!(matrices(&left), [""; 0], "{left}");
    }
    let (s, e) = (invisible('S'), invisible('E'));
    let left = copy(
        &format!("q 1 0 0 1 50 650 cm {s} 1 0 0 1 8.004 0 cm {e} 1 0 0 1 7.99 0 cm Q"),
        TEXT,
    );
    assert_eq!(matrices(&left), [""; 0], "{left}");
}

#[test]
fn visible_content_stays_in_its_place_under_a_rotation_and_a_scale() {
    let (s, e) = (hidden('S'), hidden('E'));
    let left = copy(
        &format!(
            "q 0.866 0.5 -0.5 0.866 200 300 cm 1.5 0 0 1.5 0 0 cm {s} 1 0 0 1 8.004 0 cm {e}
             1 0 0 1 7.99 0 cm 0 0 100 40 re f {SEEN} Q"
        ),
        LAYERS,
    );
    assert_eq!(matrices(&left).len(), 1, "{left}");
}

/// A matrix from which two ways lead to something visible stays; the one after a `Q` is under the
/// one before the `q`.
#[test]
fn a_matrix_under_which_the_content_branches_stays() {
    let (s, e) = (hidden('S'), hidden('E'));
    let left = copy(
        &format!(
            "q 1 0 0 1 50 650 cm {s} q 1 0 0 1 8.004 0 cm {SEEN} Q 1 0 0 1 7.99 -20 cm {e}
             1 0 0 1 8.6 0 cm {SEEN} Q"
        ),
        LAYERS,
    );
    let numbers = matrices(&left);
    assert_eq!(
        numbers,
        ["1 0 0 1 50 650", "1 0 0 1 8.004 0", "1 0 0 1 16.59 -20"]
    );
    // Something visible right under a matrix keeps it, also after the `Q` of a later one.
    let left = copy(
        &format!("q 1 0 0 1 50 650 cm {s} q 1 0 0 1 8.004 -20 cm {SEEN} Q {SEEN} Q"),
        LAYERS,
    );
    assert_eq!(matrices(&left).len(), 2, "{left}");
}

/// A form, an inline picture and a shading are painted with the innermost matrix too.
#[test]
fn drawings_keep_the_matrix_they_are_drawn_with() {
    let s = hidden('S');
    let shading = dictionary! { "ShadingType" => 2, "ColorSpace" => "DeviceGray",
    "Coords" => numbers(&[0.0, 0.0, 100.0, 0.0]),
    "Function" => dictionary! { "FunctionType" => 2, "Domain" => numbers(&[0.0, 1.0]), "N" => 1 },
    "BBox" => numbers(&[0.0, 0.0, 100.0, 40.0]) };
    for drawing in ["/Fm Do", "BI /W 1 /H 1 /CS /G /BPC 8 ID A EI", "/Sh sh"] {
        let mut l = Layered::new();
        let square = form(&[1.0, 0.0, 0.0, 1.0, 0.0, 0.0], None, "0 0 30 30 re f");
        let square = l.b.doc.add_object(square);
        l.page(
            &format!("q 1 0 0 1 50 500 cm {s} {drawing} 40 0 0 40 8.004 0 cm {s} {SEEN} Q {BODY}"),
            dictionary! { "XObject" => dictionary! { "Fm" => square },
            "Shading" => dictionary! { "Sh" => shading.clone() } },
        );
        let file = l.bytes();
        let new = cleaned(&file, LAYERS);
        same_look(&file, &new);
        let left = content_of(&new, 0);
        assert_eq!(matrices(&left).len(), 2, "{left}");
    }
}

#[test]
fn a_soft_mask_a_clip_and_a_path_keep_their_matrices_apart() {
    let s = hidden('S');
    // The soft mask is placed by the matrix of the moment it is chosen.
    let mut l = Layered::new();
    let mut group = form(&[1.0, 0.0, 0.0, 1.0, 0.0, 0.0], None, "1 g 0 0 60 60 re f");
    group.dict.set(
        "Group",
        dictionary! { "S" => "Transparency", "CS" => "DeviceGray" },
    );
    let group = l.b.doc.add_object(group);
    let state = dictionary! { "SMask" => dictionary! { "S" => "Luminosity", "G" => group } };
    l.page(
        &format!("q 1 0 0 1 100 300 cm {s} /M gs 1 0 0 1 30 10 cm {s} 0 0 200 200 re f Q {BODY}"),
        dictionary! { "ExtGState" => dictionary! { "M" => state } },
    );
    let file = l.bytes();
    let new = cleaned(&file, LAYERS);
    same_look(&file, &new);
    let left = content_of(&new, 0);
    assert_eq!(
        matrices(&left),
        ["1 0 0 1 100 300", "1 0 0 1 30 10"],
        "{left}"
    );
    // A clip path that stays has coordinates, and so has a path that is being made.
    for between in ["0 0 90 90 re W n", "0 0 m 90 0 l 90 90 l"] {
        let after = if between.ends_with('n') { "" } else { "f" };
        let left = copy(
            &format!(
                "q 1 0 0 1 100 300 cm {s} {between} 1 0 0 1 30 10 cm {s} {after} 0 0 200 200 re f Q"
            ),
            LAYERS,
        );
        assert_eq!(matrices(&left).len(), 2, "{between}: {left}");
    }
}

const OUTLINE: &str = "101 202 m 303 404 l 205 606 l h W n";

/// A clip path set outside of the hidden content that only it was painted with.
#[test]
fn a_visible_clip_around_hidden_content_goes() {
    let text = "BT 3 Tr /F1 90 Tf 110 300 Td (SECRET) Tj ET 0 Tr";
    for (content, items) in [
        (
            format!("q {OUTLINE} /OC /Off BDC 0 0 600 800 re f EMC Q"),
            LAYERS,
        ),
        (format!("q {OUTLINE} {text} Q"), TEXT),
        // Inside of another one, and two of them.
        (
            format!("q {OUTLINE} q 404 0 9 9 re W* n /OC /Off BDC 0 0 600 800 re f EMC Q Q"),
            LAYERS,
        ),
    ] {
        let left = copy(&content, items);
        for gone in ["101 202", "303", "404 0", "W"] {
            assert!(!left.contains(gone), "{content}: {left}");
        }
    }
    // A box for every word.
    let word = |x: &str, width: &str, word: &str| {
        format!("q {x} 100 {width} 12 re W n BT 3 Tr /F1 9 Tf {x} 102 Td ({word}) Tj ET Q ")
    };
    let content = word("100", "53.25", "secretive") + &word("160", "31.75", "words");
    let left = copy(&content, TEXT);
    for gone in ["53.25", "31.75", "re", "W"] {
        assert!(!left.contains(gone), "{left}");
    }
}

#[test]
fn a_visible_clip_that_something_visible_needs_stays() {
    let s = hidden('S');
    for content in [
        format!("q {OUTLINE} {s} 0 0 600 800 re f Q"),
        // Painted as well as cut.
        format!("q 101 202 m 303 404 l 205 606 l h W f {s} Q"),
    ] {
        let left = copy(&content, LAYERS);
        assert!(left.contains("101 202") && left.contains('W'), "{left}");
    }
    // Nested: the inner one has only hidden content.
    let left = copy(
        &format!(
            "q {OUTLINE} q 111 222 90 90 re W* n /OC /Off BDC 0 0 600 800 re f EMC Q
             0 0 600 800 re f Q"
        ),
        LAYERS,
    );
    assert!(
        left.contains("101 202") && !left.contains("111 222"),
        "{left}"
    );
}

/// A stream, or a part of one, in which nothing was hidden keeps its bytes.
#[test]
fn what_has_nothing_hidden_keeps_its_bytes() {
    let plain = "q 1 0 0 1 8 0 cm q 101 202 m 303 404 l h W n Q 1 0 0 1 7 0 cm\n\
                 q 9 9 9 9 re W n Q 0 0 5 5 re f 1 0 0 1 6 0 cm Q";
    let mut l = Layered::new();
    l.page(&format!("{plain}\n{}\n{BODY}", hidden('S')), dictionary! {});
    l.page(plain, dictionary! {});
    let file = l.bytes();
    let new = cleaned(&file, LAYERS);
    same_look(&file, &new);
    assert_eq!(content_of(&new, 1), content_of(&file, 1));
    let first = content_of(&new, 0);
    for line in [
        "1 0 0 1 8 0 cm",
        "101 202 m",
        "1 0 0 1 7 0 cm",
        "1 0 0 1 6 0 cm",
    ] {
        assert!(first.contains(line), "{first}");
    }
}

/// Very many matrices and clip paths that no `Q` ends.
#[test]
fn very_many_frames_are_settled_quickly() {
    let s = hidden('S');
    let step = "1 0 0 1 0.001 0 cm ";
    let boxed = "q 0 0 9 9 re W n ";
    for (what, content) in [
        ("steps", step.repeat(100_000)),
        ("steps and letters", format!("{step}{s} ").repeat(30_000)),
        ("painted", format!("{step}0 0 1 1 re f ").repeat(100_000)),
        ("clips", format!("{boxed}Q ").repeat(100_000)),
        ("open clips", "0 0 9 9 re W n ".repeat(100_000)),
    ] {
        let file = page(&format!("{s} {content} {BODY}"), dictionary! {});
        let start = Instant::now();
        try_clean(&file, LAYERS).unwrap();
        let time = start.elapsed();
        println!("{what}: {time:?}");
        assert!(time < Duration::from_secs(30), "{what}: {time:?}");
    }
}

/// Many small steps add up to the same place.
#[test]
fn many_small_steps_do_not_shift_what_is_seen() {
    let s = hidden('S');
    let steps = format!("1.0001 0 0 1.0001 0.3333333 0.0123456 cm {s} ").repeat(1500);
    let left = copy(&format!("q 1 0 0 1 20 300 cm {steps} {SEEN} Q"), LAYERS);
    assert_eq!(matrices(&left).len(), 1, "{left}");
}

/// The step after a single hidden letter goes also when visible content was painted before that
/// letter with the same matrix.
#[test]
fn steps_after_visible_content_and_a_hidden_letter_become_one() {
    let s = hidden('S');
    let left = copy(
        &format!(
            "q 1 0 0 1 60 300 cm 12 0 0 12 0 0 cm 0 0 1 1 re f {s} .5 0 0 .5 0 0 cm
             1 0 0 1 8.004 0 cm 2 0 0 2 0 0 cm 0 0 1 1 re f Q"
        ),
        LAYERS,
    );
    assert_eq!(matrices(&left).len(), 2, "{left}");
    assert!(!left.contains("8.004"), "{left}");
}

/// A text without letters shows nothing, so it does not keep the steps around it.
#[test]
fn empty_texts_do_not_keep_the_steps() {
    let (s, e) = (hidden('S'), hidden('E'));
    let left = copy(
        &format!(
            "q 1 0 0 1 60 300 cm {s} BT /F1 12 Tf () Tj ET 1 0 0 1 8.004 0 cm {e} BT () Tj ET
             1 0 0 1 7.99 0 cm {SEEN} Q"
        ),
        LAYERS,
    );
    assert_eq!(rounded(&left), ["1 0 0 1 75.994 300"], "{left}");
}

/// Readers do not agree on a matrix that is set while a path is made: it stays.
#[test]
fn a_matrix_inside_a_path_stays() {
    let s = hidden('S');
    let left = copy(
        &format!("q 1 0 0 1 60 300 cm {s} 0 0 m q 1 0 0 1 0 50 cm 90 0 l Q 90 90 l f Q"),
        LAYERS,
    );
    assert!(left.contains("1 0 0 1 0 50 cm"), "{left}");
}

/// PDFium moves the edges of rectangles to whole pixels: a product that is rounded in another way
/// than its own would move some of them to the next one (the scale is the one of Chrome).
#[test]
fn rectangles_keep_their_pixels_when_matrices_are_joined() {
    let s = hidden('S');
    let left = copy(
        &format!("q .23999999 0 0 -.23999999 0 792 cm {s} 1 0 0 1 446 450 cm 0 0 200 38 re f Q"),
        LAYERS,
    );
    assert_eq!(matrices(&left).len(), 1, "{left}");
}
