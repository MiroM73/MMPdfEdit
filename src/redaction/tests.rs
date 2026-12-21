//! The whole way from the marks to the checked file, with PDFium where it is there and with an
//! engine that lies where it matters.

use super::*;
use crate::pdf::annot::{Annot, StickyNote};
use crate::pdf::edit::redact_marks_tests::{repeated, reveals, scan, session, text_file, whole};
use crate::pdf::edit::{EditSession, PageOp, Place, RasterReason};
use crate::pdf::pdfium::{PdfiumBackend, lock_engine};
use crate::pdf::redactmark::{RedactMark, text_areas};
use crate::pdf::service::PdfService;
use crate::pdf::text::{SearchOptions, TextChar, TextDir, TextLine, TextRect, find};

/// Runs a test with the real engine on its worker; skipped without PDFium.
fn with_engine(test: impl Fn(&mut EngineEyes)) {
    let _lock = lock_engine();
    if let Err(e) = PdfiumBackend::load() {
        eprintln!("skipped, no PDFium: {e}");
        return;
    }
    let service = PdfService::start(PdfiumBackend::load, || {});
    let engine = service.engine();
    let cancel = CancelToken::default();
    {
        let mut eyes = EngineEyes::new(engine.clone(), None, cancel.clone());
        test(&mut eyes);
    }
    // The worker has closed the files when it answers this: it calls PDFium no more.
    assert!(engine.text(1, 0, &cancel).is_err());
}

fn silent() -> Progress {
    Progress::new(|| {})
}

fn snapshot(s: &mut EditSession) -> Snapshot {
    Snapshot {
        base: s.base(),
        tail: Arc::new(s.tail().unwrap().bytes),
        ..Snapshot::default()
    }
}

/// Marks every `word` on a page as *Mark Selected Text* and *Search and Mark* do.
fn mark(s: &mut EditSession, eyes: &mut impl Eyes, page: usize, word: &str) {
    let text = eyes.text(&Arc::new(whole(s)), page).unwrap();
    let hits = find(&text, word, SearchOptions::default());
    assert!(!hits.is_empty(), "{word}: {}", text.all_text());
    for hit in hits {
        let areas = text_areas(&text, hit.start, hit.start + hit.len - 1);
        let mark = RedactMark::new(page, areas);
        s.apply(None, Some(Annot::Redact(mark))).unwrap();
    }
}

fn planned(s: &mut EditSession, eyes: &mut impl Eyes) -> Plan {
    plan(&snapshot(s), eyes, &silent()).unwrap().expect("marks")
}

fn performed(plan: &Plan, eyes: &mut impl Eyes) -> Done {
    let limits = Limits {
        dpi: 100.0,
        ..Limits::default()
    };
    perform(plan, false, eyes, &silent(), &limits).unwrap()
}

fn words(eyes: &mut impl Eyes, bytes: &[u8], page: usize) -> String {
    let text = eyes.text(&Arc::new(bytes.to_vec()), page).unwrap();
    text.all_text()
}

/// Lines that follow each other as closely as the font is high.
const CLOSE: &str = "BT /F1 10 Tf 10 TL 100 700 Td (line above agjy) Tj T* \
     (public SECRET after) Tj T* (ABCDEFGHIJ below) Tj ET";

#[test]
fn the_word_goes_and_the_lines_around_it_stay() {
    for rotate in [0, 90, 180, 270] {
        with_engine(|eyes| {
            let mut s = session(&text_file(&[(CLOSE, rotate)]));
            // A change that was not saved is in the new file too.
            let note = StickyNote {
                page: 0,
                rect: TextRect {
                    x0: 300.0,
                    y0: 300.0,
                    x1: 320.0,
                    y1: 318.0,
                },
                color: [255, 255, 0],
                comment: "unsaved".into(),
                state: String::new(),
                parent: None,
            };
            s.apply(None, Some(Annot::Note(note))).unwrap();
            mark(&mut s, eyes, 0, "SECRET");
            let plan = planned(&mut s, eyes);
            assert_eq!((plan.marks, plan.marked_pages), (1, 1));
            assert!(plan.survey.rasters.is_empty(), "{:?}", plan.survey);
            assert_eq!(plan.survey.removed.characters, 6, "{rotate}");
            assert_eq!(plan.repeats, Repeats::default());
            let done = performed(&plan, eyes);
            assert!(done.pictures.is_empty());
            let text = words(eyes, &done.bytes, 0);
            for left in ["line above agjy", "public", "after", "ABCDEFGHIJ below"] {
                assert!(text.contains(left), "{rotate}: {left} in {text}");
            }
            assert!(!reveals(&done.bytes, "SECRET"));
            assert!(reveals(&done.bytes, "unsaved"));
            assert!(!edit::has_marks(&done.bytes, None).unwrap());
        });
    }
}

#[test]
fn pages_moved_and_deleted_in_the_session() {
    with_engine(|eyes| {
        let pages = [
            ("BT /F1 10 Tf 50 500 Td (first GONE) Tj ET", 0),
            ("BT /F1 10 Tf 50 500 Td (second secret) Tj ET", 90),
            ("BT /F1 10 Tf 50 500 Td (third Secret word) Tj ET", 0),
        ];
        let mut s = session(&text_file(&pages));
        mark(&mut s, eyes, 2, "Secret");
        let to_front = PageOp::Move {
            pages: vec![2],
            to: 0,
        };
        s.apply_pages(&to_front).unwrap();
        s.apply_pages(&PageOp::Delete { pages: vec![1] }).unwrap();
        let plan = planned(&mut s, eyes);
        // The same word on the other page stays, and the user is told.
        assert_eq!(plan.repeats.pages, [(1, 1)]);
        let done = performed(&plan, eyes);
        let text = words(eyes, &done.bytes, 0);
        assert!(text.contains("third") && text.contains("word") && !text.contains("Secret"));
        assert!(words(eyes, &done.bytes, 1).contains("second secret"));
        assert!(!reveals(&done.bytes, "GONE"), "the deleted page is there");
    });
}

/// A page the core cannot cut: a curve runs through the marked word. Squares of different shades
/// in three corners show which way up it is.
const CURVE: &str = "0.2 g 40 720 60 40 re f 0.6 g 480 720 80 40 re f 0.8 g 40 40 90 60 re f 0 g \
     BT /F1 10 Tf 100 400 Td (public SECRET after) Tj ET \
     1 w 130 390 m 150 420 170 380 190 410 c S";

#[test]
fn a_page_that_becomes_a_picture_looks_as_before() {
    for rotate in [0, 90, 180, 270] {
        with_engine(|eyes| {
            let mut s = session(&text_file(&[(CURVE, rotate)]));
            mark(&mut s, eyes, 0, "SECRET");
            let plan = planned(&mut s, eyes);
            let reasons: Vec<_> = plan.survey.rasters[&0].iter().copied().collect();
            assert_eq!(reasons, [RasterReason::Path]);
            let done = performed(&plan, eyes);
            assert_eq!(done.pictures, BTreeSet::from([0]));
            assert!(!reveals(&done.bytes, "SECRET") && !reveals(&done.bytes, "public"));
            let size = if rotate % 180 == 0 {
                (600, 800)
            } else {
                (800, 600)
            };
            let seen = eyes.picture(&Arc::new(done.bytes), 0, size).unwrap().rgb;
            let geometry = plan.pages[&0];
            // Points of the page as it is in the file, and the shade there.
            for (x, y, shade) in [
                (70.0, 740.0, 51),
                (520.0, 740.0, 153),
                (80.0, 70.0, 204),
                (300.0, 600.0, 255),
                (160.0, 402.0, 0),
                (144.0, 406.0, 0),
                (176.0, 399.0, 0),
            ] {
                let (vx, vy) = geometry.to_view(x, y);
                let at = (vy as usize * size.0 as usize + vx as usize) * 3;
                let is = seen[at];
                assert!(
                    is.abs_diff(shade) < 6,
                    "{rotate}: {x} {y}: {is}, not {shade}"
                );
            }
        });
    }
}

#[test]
fn nothing_of_scanned_letters_stays_above_the_mark() {
    with_engine(|eyes| {
        let mut s = session(&scan("public SECRET after"));
        mark(&mut s, eyes, 0, "SECRET");
        let plan = planned(&mut s, eyes);
        assert!(plan.survey.rasters.is_empty());
        let done = performed(&plan, eyes);
        let text = words(eyes, &done.bytes, 0);
        assert!(text.contains("public") && text.contains("after") && !text.contains("SEC"));
        let seen = eyes.picture(&Arc::new(done.bytes), 0, (600, 800)).unwrap();
        let at = |x: usize, y: usize| seen.rgb[(y * 600 + x) * 3];
        for y in 800 - 706..800 - 698 {
            assert_eq!((at(146, y), at(174, y)), (0, 0), "row {y}");
            assert_eq!((at(120, y), at(200, y)), (30, 30), "beside it, row {y}");
        }
    });
}

#[test]
fn a_thread_with_nothing_to_do_says_so() {
    let mut s = session(&text_file(&[(WORD, 0)]));
    let none = plan(&snapshot(&mut s), &mut liar(0), &silent()).unwrap();
    assert!(none.is_none());
}

#[test]
fn only_pages_with_pictures_get_larger_areas() {
    with_engine(|eyes| {
        // A scan, and a page of text inserted behind it.
        let mut s = session(&scan("public SECRET after"));
        let text = text_file(&[(CLOSE, 0)]);
        let source = edit::Source::open(&text, None).unwrap();
        let set = Arc::new(source.take(&[0]).unwrap());
        s.apply_pages(&PageOp::Insert { set, at: 1 }).unwrap();
        mark(&mut s, eyes, 0, "SECRET");
        mark(&mut s, eyes, 1, "SECRET");
        let plan = planned(&mut s, eyes);
        assert!(plan.areas[&0].len() > 1);
        assert_eq!(plan.areas[&1].len(), 1);
        let done = performed(&plan, eyes);
        let text = words(eyes, &done.bytes, 1);
        assert!(text.contains("line above agjy") && text.contains("ABCDEFGHIJ below"));
    });
}

#[test]
fn where_the_words_occur_elsewhere_and_clearing_the_properties() {
    with_engine(|eyes| {
        let mut s = session(&repeated(WORD, "Secret"));
        mark(&mut s, eyes, 0, "SECRET");
        let plan = planned(&mut s, eyes);
        assert_eq!(plan.repeats.pages, [(1, 1)]);
        let places: BTreeSet<Place> = plan.repeats.places.iter().map(|p| p.0).collect();
        assert_eq!(places.len(), 5, "{:?}", plan.repeats);
        assert!(plan.properties);
        let cleared = perform(&plan, true, eyes, &silent(), &Limits::default()).unwrap();
        assert!(!edit::has_properties(&cleared.bytes, None).unwrap());
        let kept = performed(&plan, eyes);
        assert!(edit::has_properties(&kept.bytes, None).unwrap());
    });
}

#[test]
fn many_pictures_are_made_in_rounds() {
    with_engine(|eyes| {
        let pages = [(CURVE, 0), (CLOSE, 0), (CURVE, 90), (CURVE, 0)];
        let mut s = session(&text_file(&pages));
        for page in 0..4 {
            mark(&mut s, eyes, page, "SECRET");
        }
        let plan = planned(&mut s, eyes);
        // Room for one picture at a time.
        let limits = Limits {
            dpi: 72.0,
            held: 600 * 800 * 3,
            ..Limits::default()
        };
        let done = perform(&plan, false, eyes, &silent(), &limits).unwrap();
        assert_eq!(done.pictures, BTreeSet::from([0, 2, 3]));
        assert_eq!(done.removed, plan.survey.removed);
        assert!(!reveals(&done.bytes, "SECRET"));
        assert!(words(eyes, &done.bytes, 1).contains("line above"));
    });
}

#[test]
fn a_protected_file_stays_protected() {
    use lopdf::{Object, Permissions, dictionary};
    let file = crate::pdf::edit::tests::encrypted_with(true, "user", Permissions::all(), |doc| {
        let font = dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier" };
        let content = b"BT /F1 10 Tf 100 100 Td (a SECRET b) Tj ET".to_vec();
        let content = doc.add_object(lopdf::Stream::new(Default::default(), content));
        let page = doc.get_pages()[&1];
        let page = doc.get_dictionary_mut(page).unwrap();
        page.set("Contents", Object::Reference(content));
        let fonts = dictionary! { "Font" => dictionary! { "F1" => font } };
        page.set("Resources", fonts);
    });
    with_engine(|eyes| {
        eyes.password = Some(Secret("user".into()));
        let mut s = EditSession::load(file.clone(), Some("user")).unwrap();
        let text = eyes.text(&Arc::new(file.clone()), 0).unwrap();
        let hit = find(&text, "SECRET", SearchOptions::default())[0];
        let areas = text_areas(&text, hit.start, hit.start + hit.len - 1);
        s.apply(None, Some(Annot::Redact(RedactMark::new(0, areas))))
            .unwrap();
        let snapshot = Snapshot {
            password: Some(Secret("user".into())),
            ..snapshot(&mut s)
        };
        let plan = plan(&snapshot, eyes, &silent()).unwrap().unwrap();
        let done = performed(&plan, eyes);
        assert!(edit::marks_of(&done.bytes, None).is_err(), "no password");
        assert!(edit::marks_of(&done.bytes, Some("owner")).is_ok());
        let text = words(eyes, &done.bytes, 0);
        assert!(text.contains('b') && !text.contains("SECRET"));
    });
}

/// An engine that sees one character in the area of every file but the first, `lies` times.
struct Liar {
    original: Option<Arc<Vec<u8>>>,
    lies: usize,
    pictures: usize,
    /// Cancelled when the first picture is asked for.
    cancel: Option<CancelToken>,
}

/// The area of the tests with [`Liar`], in view coordinates of a page of 600 x 800.
const AREA: TextRect = TextRect {
    x0: 142.0,
    y0: 92.0,
    x1: 178.0,
    y1: 103.0,
};

impl Eyes for Liar {
    fn text(&mut self, file: &Arc<Vec<u8>>, _page: usize) -> Result<PageText, Failure> {
        let original = self.original.get_or_insert_with(|| file.clone());
        let first = **original == **file;
        let shown = first || self.lies > 0;
        if !first {
            self.lies = self.lies.saturating_sub(1);
        }
        let seen = TextChar {
            ch: 'S',
            rect: TextRect {
                x0: 150.0,
                x1: 156.0,
                ..AREA
            },
            dir: TextDir::Right,
        };
        Ok(PageText {
            chars: if shown { vec![seen] } else { Vec::new() },
            ..PageText::default()
        })
    }

    fn picture(
        &mut self,
        _file: &Arc<Vec<u8>>,
        _page: usize,
        (width, height): (u32, u32),
    ) -> Result<Raster, Failure> {
        self.pictures += 1;
        if let Some(cancel) = &self.cancel {
            cancel.cancel();
        }
        Ok(Raster {
            width,
            height,
            rgb: vec![255; (width * height * 3) as usize],
        })
    }
}

fn liar(lies: usize) -> Liar {
    Liar {
        original: None,
        lies,
        pictures: 0,
        cancel: None,
    }
}

/// A folder of its own for a test, gone at its end.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("mmpdfedit-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn target(&self) -> Target {
        Target {
            path: self.0.join("new.pdf"),
            original: self.0.join("old.pdf"),
        }
    }

    fn files(&self) -> usize {
        std::fs::read_dir(&self.0).unwrap().count()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A document with the word marked, and its plan.
fn lied_to(content: &str, eyes: &mut Liar) -> Plan {
    let mut s = session(&text_file(&[(content, 0)]));
    let mark = RedactMark::new(0, vec![TextLine::from(AREA)]);
    s.apply(None, Some(Annot::Redact(mark))).unwrap();
    planned(&mut s, eyes)
}

const WORD: &str = "BT /F1 10 Tf 100 700 Td (public SECRET after) Tj ET";
/// A page that is a picture from the start: its content has no end.
const UNREADABLE: &str = "BT /F1 10 Tf 100 700 Td (public SECRET after) Tj ET (";

fn small() -> Limits {
    Limits {
        dpi: 36.0,
        ..Limits::default()
    }
}

#[test]
fn something_left_makes_a_picture_and_then_no_file() {
    let folder = Folder::new("redact-left");
    let target = folder.target();
    let mut eyes = liar(1);
    let plan = lied_to(WORD, &mut eyes);
    assert!(plan.survey.rasters.is_empty());
    let done = redact_to(&target, &plan, false, &mut eyes, &silent(), &small()).unwrap();
    assert_eq!(done.pictures, BTreeSet::from([0]));
    assert_eq!(eyes.pictures, 1);
    let written = std::fs::read(&target.path).unwrap();
    assert!(!reveals(&written, "SECRET") && !reveals(&written, "public"));
    std::fs::remove_file(&target.path).unwrap();

    for content in [WORD, UNREADABLE] {
        let mut eyes = liar(9);
        let plan = lied_to(content, &mut eyes);
        let failed = redact_to(&target, &plan, false, &mut eyes, &silent(), &small());
        assert!(matches!(failed, Err(Failure::Left(pages)) if pages == [0]));
        assert_eq!((eyes.pictures, folder.files()), (1, 0));
    }
}

#[test]
fn the_original_is_never_written_to() {
    let folder = Folder::new("redact-original");
    let original = folder.target().original;
    std::fs::write(&original, b"original").unwrap();
    std::fs::create_dir_all(folder.0.join("sub")).unwrap();
    let mut eyes = liar(0);
    let plan = lied_to(WORD, &mut eyes);
    let other = folder.0.join("sub").join("..").join("old.pdf");
    for path in [original.clone(), other] {
        let target = Target {
            path,
            original: original.clone(),
        };
        let refused = redact_to(&target, &plan, false, &mut eyes, &silent(), &small());
        assert!(matches!(refused, Err(Failure::SameFile)));
    }
    assert_eq!(std::fs::read(&original).unwrap(), b"original");
}

#[test]
fn cancelled_in_the_middle_nothing_is_written() {
    let folder = Folder::new("redact-cancel");
    let mut eyes = liar(0);
    let plan = lied_to(UNREADABLE, &mut eyes);
    assert_eq!(plan.survey.rasters.len(), 1);
    let progress = silent();
    eyes.cancel = Some(progress.cancel.clone());
    let target = folder.target();
    let failed = redact_to(&target, &plan, false, &mut eyes, &progress, &small());
    assert!(matches!(failed, Err(Failure::Cancelled)));
    assert_eq!((eyes.pictures, folder.files()), (1, 0));
}

#[test]
fn the_picture_of_a_huge_page_has_a_limit() {
    let page = |w: f32, h: f32| PageGeometry {
        visible: UserRect::new(0.0, 0.0, w, h),
        rotate: Default::default(),
    };
    let limits = Limits::default();
    assert_eq!(picture_size(&page(612.0, 792.0), &limits), (2550, 3300));
    let (w, h) = picture_size(&page(14_400.0, 7_200.0), &limits);
    assert!(u64::from(w) * u64::from(h) < 40_100_000 && w.abs_diff(2 * h) <= 2);
    let (w, h) = picture_size(&page(1.0, 14_400.0), &limits);
    assert!(w >= 1 && h <= 65_000);
}

#[test]
fn the_texts_under_the_marks() {
    let mut s = session(&text_file(&[("", 0)]));
    for (x0, x1) in [(0.0, 110.0), (120.0, 130.0)] {
        let line = TextLine::from(TextRect {
            x0,
            y0: 2.0,
            x1,
            y1: 8.0,
        });
        let mark = RedactMark::new(0, vec![line]);
        s.apply(None, Some(Annot::Redact(mark))).unwrap();
    }
    let marks = edit::marks_of(&whole(&mut s), None).unwrap();
    let texts = BTreeMap::from([(0, crate::pdf::text::sample("Jana  Nová, 7 tel"))]);
    let found = repeats::needles(&marks, &texts);
    // The second one has too few letters to say anything.
    assert_eq!(found.into_iter().collect::<Vec<_>>(), ["jana nová,"]);
}

#[test]
fn the_box_over_two_words_has_no_gap() {
    let c = |ch: char, x: f32| TextChar {
        ch,
        rect: if ch == ' ' {
            TextRect::default()
        } else {
            TextRect {
                x0: x,
                y0: 100.0,
                x1: x + 10.0,
                y1: 112.0,
            }
        },
        dir: TextDir::default(),
    };
    let text = PageText {
        chars: vec![c('a', 0.0), c('b', 10.0), c(' ', 20.0), c('d', 24.0)],
        ..PageText::default()
    };
    let geometry = PageGeometry {
        visible: UserRect {
            x0: 0.0,
            y0: 0.0,
            x1: 200.0,
            y1: 200.0,
        },
        rotate: Default::default(),
    };
    // A mark lower than the line, over both words.
    let mark = geometry.rect_to_user(TextRect {
        x0: 10.0,
        y0: 104.0,
        x1: 34.0,
        y1: 108.0,
    });
    let areas = covering(&geometry, &text, &[mark]);
    assert_eq!(areas.len(), 2, "{areas:?}");
    let all = areas[1];
    assert!(all.x0 < 10.2 && all.x1 > 33.8, "{all:?}");
    assert!(all.y1 > 99.8 && all.y0 < 88.2, "{all:?}");
}
