//! The preview in the Print window (#254), in the program that is drawn without a screen.

use super::*;
use crate::app::dialogs::print::Kind;
use crate::pdf::inmemory::InMemory;
use crate::pdf::service::CancelToken;
use crate::pdf::{Bitmap, RenderSpec};
use crate::print::RangeKind;
use egui::accesskit::Role;

impl Harness {
    /// The command for the active document, drawn, with a printer that is not asked for anything.
    fn open_print(&mut self) {
        self.ctx.enable_accesskit();
        self.app.open_print_dialog();
        self.app.print_dlg.printer = "none".into();
        self.frames(2);
    }

    fn open_summary(&mut self, doc: DocId, pages: usize) {
        self.ctx.enable_accesskit();
        let file = InMemory::pretend(self.app.pdf.engine(), doc, pages);
        self.app.open_summary_print(file, "a.pdf".into());
        self.app.print_dlg.printer = "none".into();
        self.frames(2);
    }

    fn choose_range(&mut self, range: RangeKind, text: &str) {
        self.app.print_dlg.range = range;
        self.app.print_dlg.range_text = text.into();
        self.frames(2);
    }

    fn preview_listed(&self) -> Option<Vec<usize>> {
        self.app.print_dlg.preview.listed().map(<[_]>::to_vec)
    }

    fn preview_page(&self) -> Option<usize> {
        self.app.print_dlg.preview.view.page()
    }

    fn preview_asked(&self) -> Option<(RenderSpec, CancelToken)> {
        self.app.print_dlg.preview.view.waiting().cloned()
    }

    fn window_says(&self, text: &str) -> bool {
        self.node(text, Role::Label).is_some()
    }

    fn preview_answer(&mut self) -> RenderSpec {
        let (spec, _) = self.preview_asked().expect("a request");
        let bitmap = Bitmap {
            width: 2,
            height: 2,
            rgba: vec![0; 16],
        };
        let ctx = self.ctx.clone();
        self.app.thumb_rendered(&ctx, spec, Ok(bitmap));
        self.frames(2);
        spec
    }

    fn printed_pages(&self) -> Vec<usize> {
        self.app.print_job.as_ref().expect("a job").pages().to_vec()
    }
}

#[test]
fn the_preview_and_print_take_the_same_pages_in_print_order() {
    let cases: [(RangeKind, &str, &[usize]); 3] = [
        (RangeKind::All, "2", &[0, 1, 2]),
        (RangeKind::Current, "2", &[1]),
        (RangeKind::Custom, "3, 1-2, 3", &[2, 0, 1, 2]),
    ];
    for (range, text, pages) in cases {
        let mut h = Harness::new(&["a"]);
        h.doc("a").view.current = 1;
        h.open_print();
        h.app.print_dlg.copies = 3;
        h.choose_range(range, text);
        assert_eq!(
            h.preview_listed().as_deref(),
            Some(pages),
            "copies not repeated"
        );
        assert_eq!(h.preview_page(), Some(pages[0]));
        // A neighbour that was on its way is finished first.
        if h.preview_asked().expect("asked").0.page != pages[0] {
            h.preview_answer();
        }
        assert_eq!(h.preview_asked().expect("asked").0.page, pages[0]);
        h.click("print.print");
        assert_eq!(h.printed_pages(), pages);
    }
}

#[test]
fn a_wrong_range_is_said_at_once_and_prints_nothing() {
    let mut h = Harness::new(&["a"]);
    h.open_print();
    h.choose_range(RangeKind::Custom, "9");
    let reason = t!("print.err.out_of_range", page = 9, count = 3);
    assert!(h.window_says(&reason) && h.preview_listed().is_none());
    assert!(h.preview_page().is_none() && h.preview_asked().is_none());
    h.click("print.print");
    assert!(h.app.print_job.is_none() && h.app.print_win.is_open());
    h.choose_range(RangeKind::Custom, "2");
    assert!(!h.window_says(&reason));
    assert_eq!(h.preview_page(), Some(1));
}

#[test]
fn pictures_follow_the_document() {
    let mut h = Harness::new(&["a", "b"]);
    h.open_print();
    h.preview_answer();
    assert_eq!(h.app.print_dlg.preview.view.pictures(), 1);
    let token = h.preview_asked().expect("the neighbour").1;
    // Changed pages: the old pictures are gone and asked for anew.
    let id = h.doc("a").id;
    h.app.pages_answered(id, None);
    h.frames(2);
    assert!(token.is_cancelled());
    assert_eq!(h.app.print_dlg.preview.view.pictures(), 0);
    let token = h.preview_asked().expect("asked again").1;
    // Another tab: nothing of it, and nothing of the other document.
    let index = h.index("b");
    h.app.show_tab(index);
    h.frames(2);
    assert!(token.is_cancelled() && h.preview_asked().is_none());
    assert!(h.window_says(&t!("dialog.err.other_document")));
    // Closed with the window open.
    let index = h.index("a");
    h.app.close_tab(index);
    h.frames(2);
    assert!(h.preview_asked().is_none());
}

#[test]
fn a_range_retyped_under_another_tab_is_labelled_right() {
    let mut h = Harness::new(&["a", "b"]);
    h.open_print();
    h.choose_range(RangeKind::Custom, "3, 1-2");
    assert_eq!(h.preview_page(), Some(2));
    let (a, b) = (h.index("a"), h.index("b"));
    h.app.show_tab(b);
    h.choose_range(RangeKind::Custom, "3, 1");
    h.choose_range(RangeKind::Custom, "3, 1-2");
    h.app.show_tab(a);
    h.frames(2);
    assert_eq!(h.preview_page(), Some(2));
}

#[test]
fn a_closed_window_asks_for_nothing() {
    for way in ["print", "cancel", "cross", "again"] {
        let mut h = Harness::new(&["a"]);
        h.open_print();
        h.preview_answer();
        let token = h.preview_asked().expect("a request").1;
        match way {
            "print" => h.click("print.print"),
            "cancel" => h.click("print.cancel"),
            "cross" => {
                h.app.print_win.close();
                h.frame();
            }
            _ => h.open_summary(7, 2),
        }
        assert!(token.is_cancelled(), "{way}");
        if way != "again" {
            assert!(h.preview_asked().is_none(), "{way}");
            assert_eq!(h.app.print_dlg.preview.view.pictures(), 0, "{way}");
        }
    }
}

#[test]
fn the_comment_summary_is_previewed() {
    let mut h = Harness::new(&["a"]);
    h.open_summary(7, 2);
    assert_eq!(h.preview_listed(), Some(vec![0, 1]));
    let spec = h.preview_answer();
    assert_eq!((spec.doc, spec.page, spec.revision), (7, 0, 0));
    // A4, upright.
    assert!(spec.height > spec.width);
    let token = h.preview_asked().expect("the next page").1;
    // Another summary: nothing of the old one stays.
    h.open_summary(8, 1);
    assert!(token.is_cancelled());
    assert_eq!(h.app.print_dlg.preview.view.pictures(), 0);
    assert_eq!(h.preview_asked().expect("asked").0.doc, 8);
    // Printing keeps the file open for the job, without a request of the preview.
    let token = h.preview_asked().expect("asked").1;
    h.click("print.print");
    assert!(token.is_cancelled() && h.preview_asked().is_none());
    assert!(h.app.print_summary.is_some());
    assert_eq!(h.printed_pages(), [0]);
}

#[test]
fn thousands_of_pages_are_listed_once_and_one_picture_is_asked_for() {
    let mut h = Harness::new(&["a"]);
    let doc = h.doc("a");
    let (zoom, page) = (ZoomMode::FitWidth, doc.pages[0]);
    *doc = DocView::new(1000, vec![page; 5000], zoom, 1 << 20, 1 << 20);
    h.open_print();
    let list = |h: &Harness| h.app.print_dlg.preview.listed().map(<[_]>::as_ptr);
    let first = list(&h).expect("all pages");
    let (spec, token) = h.preview_asked().expect("one picture");
    h.frames(5);
    assert_eq!(list(&h), Some(first));
    assert_eq!(h.preview_asked().map(|a| a.0), Some(spec));
    assert!(!token.is_cancelled());
    assert_eq!(h.preview_listed().map(|l| l.len()), Some(5000));
}

/// Answers requests until the preview asks for nothing more.
fn answer_all(h: &mut Harness) -> Vec<usize> {
    let mut pages = Vec::new();
    while h.preview_asked().is_some() {
        pages.push(h.preview_answer().page);
        assert!(pages.len() < 40, "asked without end: {pages:?}");
    }
    pages.sort_unstable();
    pages
}

#[test]
fn the_sheets_ask_for_their_pictures_once() {
    let mut h = Harness::new(&["a"]);
    h.open_print();
    h.app.print_dlg.kind = Kind::Grid(4);
    h.frames(2);
    // The three pages of the one side, and then nothing.
    answer_all(&mut h);
    assert!(h.app.print_dlg.preview.view.pictures() >= 3);
    assert_eq!(h.app.print_dlg.preview.view.wanted().len(), 3);
    assert!(h.window_says(&t!("preview.sheet", sheet = 1, at = 1, count = 1)));
    h.frames(3);
    assert!(h.preview_asked().is_none());
    // A booklet of three pages: two sides; the arrows go to the back.
    h.app.print_dlg.kind = Kind::Booklet;
    h.frames(2);
    let front = t!("preview.sheet.front", sheet = 1, at = 1, count = 2);
    assert!(h.window_says(&front));
    answer_all(&mut h);
    // The front: an empty place and page 1; the back: pages 2 and 3.
    assert_eq!(h.app.print_dlg.preview.view.wanted().len(), 1);
    h.click("preview.next_sheet");
    let back = t!("preview.sheet.back", sheet = 1, at = 2, count = 2);
    assert!(h.window_says(&back));
    assert_eq!(h.app.print_dlg.preview.view.wanted().len(), 2);
    // Back to one page per sheet: the preview of pages as before.
    h.app.print_dlg.kind = Kind::Single;
    h.frames(2);
    answer_all(&mut h);
    assert_eq!(h.preview_page(), Some(0));
}

#[test]
fn a_request_no_longer_wanted_is_cancelled_with_the_layout() {
    let mut h = Harness::new(&["a"]);
    h.open_print();
    let single = h.preview_asked().expect("the page").1;
    h.app.print_dlg.kind = Kind::Grid(16);
    h.frames(2);
    assert!(single.is_cancelled());
    assert!(h.preview_asked().is_some());
}

#[test]
fn a_booklet_job_has_sheets_and_leaves_the_settings_alone() {
    use crate::app::printing::Device;
    use crate::print::devmode::{self, Sides, tests::sample};
    use crate::print::layout::{Layout, Part};
    for (part, sides, total) in [
        (Part::Both, Sides::ShortEdge, 2),
        (Part::Front, Sides::One, 1),
        (Part::Back, Sides::One, 1),
    ] {
        let mut h = Harness::new(&["a"]);
        h.open_print();
        let mut defaults = sample();
        devmode::set_sides(&mut defaults, Sides::LongEdge);
        let support = crate::pdf::PrinterSupport {
            duplex: Some(true),
            color: Some(true),
            defaults,
        };
        h.app.print_dlg.device = Device::pretend("none", support);
        h.app.print_dlg.kind = Kind::Booklet;
        h.app.print_dlg.part = part;
        h.frames(2);
        h.click("print.print");
        let job = h.app.print_job.as_ref().expect("a job");
        let sent = &job.settings;
        assert_eq!(devmode::sides(&sent.devmode), Some(sides), "{part:?}");
        assert!(sent.ask_sides && !sent.grey);
        assert_eq!(sent.sheet.layout, Layout::Booklet { part });
        assert!(sent.sheet.reference.0 > 0.0);
        assert!(h.app.print_dlg.devmode.is_empty(), "{part:?}");
        assert!(job.counts_sides());
        assert_eq!(job.progress(), (1, total), "{part:?}");
    }
    // While the driver has not answered, a booklet cannot be started.
    let mut h = Harness::new(&["a"]);
    h.open_print();
    h.app.print_dlg.kind = Kind::Booklet;
    h.app.print_dlg.device = Device::asking("none");
    h.frames(2);
    assert!(h.node(&t!("print.print"), Role::Button).is_none());
    assert!(h.app.print_job.is_none());
}
