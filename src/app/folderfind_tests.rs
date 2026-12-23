//! Find in a folder against a real engine whose helper processes hang on purpose (#206).

use super::*;
use crate::pdf::service::Response;

#[test]
fn the_engine_is_looked_at_again_when_it_becomes_slow() {
    let second = Duration::from_secs(1);
    assert_eq!(look_again(Duration::ZERO), SLOW);
    assert_eq!(look_again(SLOW - second), second);
    assert_eq!(look_again(SLOW), second);
    assert_eq!(look_again(SLOW + 5 * second), second);
}

/// A folder of its own with PDF files of `pages` pages, each saying "hello".
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str, files: &[(&str, usize)]) -> Self {
        let dir = format!("mmpdfedit-folderfind-{name}-{}", std::process::id());
        let dir = std::env::temp_dir().join(dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (file, pages) in files {
            std::fs::write(dir.join(file), hello_pdf(*pages)).unwrap();
        }
        Self(dir)
    }

    /// The search of `files` in this order, started.
    fn search(&self, files: &[&str], pdf: &mut PdfService) -> FolderFind {
        let matcher = Matcher::new("hello", Default::default()).unwrap();
        let mut find = FolderFind {
            phase: Phase::Searching,
            root: self.0.clone(),
            matcher: Some(Arc::new(matcher)),
            todo: files.iter().map(|f| self.0.join(f)).collect(),
            total: files.len(),
            ..FolderFind::default()
        };
        find.next_file(pdf);
        find
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn hello_pdf(pages: usize) -> String {
    let kids: String = (0..pages).map(|i| format!("{} 0 R ", i + 5)).collect();
    let content = "BT /F1 12 Tf 20 50 Td (hello) Tj ET";
    let mut pdf = String::from("%PDF-1.4\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n");
    pdf += &format!("2 0 obj<</Type/Pages/Kids[{kids}]/Count {pages}>>endobj\n");
    pdf += "3 0 obj<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>endobj\n";
    pdf += &format!(
        "4 0 obj<</Length {}>>stream\n{content}\nendstream endobj\n",
        content.len()
    );
    for i in 0..pages {
        pdf += &format!(
            "{} 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 4 0 R\
             /Resources<</Font<</F1 3 0 R>>>>>>endobj\n",
            i + 5
        );
    }
    pdf += "trailer<</Root 1 0 R>>\n%%EOF\n";
    pdf
}

/// Passes the answers on until `until` holds, as `App::poll_pdf` does.
fn run(
    find: &mut FolderFind,
    pdf: &mut PdfService,
    until: impl Fn(&FolderFind, &PdfService) -> bool,
) {
    let started = std::time::Instant::now();
    let mut searches = 0;
    while !until(find, pdf) {
        assert!(started.elapsed() < Duration::from_secs(60), "no progress");
        let Some(answer) = pdf.poll() else {
            std::thread::sleep(Duration::from_millis(10));
            continue;
        };
        match answer {
            Response::Opened { doc, result, .. } => {
                find.opened(doc, &result, &mut searches, pdf);
            }
            Response::Found {
                doc,
                page,
                search,
                chars,
                result,
            } => {
                find.found(doc, page, search, chars, &result, pdf);
            }
            _ => {}
        }
    }
}

fn hanging(find: &FolderFind, pdf: &PdfService) -> Option<DocId> {
    let doc = find.current.as_ref()?.doc;
    // Not `SLOW`: the button's threshold is tested above, the test need not wait for it.
    pdf.waiting(doc)
        .filter(|busy| *busy >= Duration::from_secs(1))
        .map(|_| doc)
}

/// The first file hangs as `fault` says, is skipped, and the second one is searched.
fn skips(fault: &'static str, name: &str) {
    let Some(mut pdf) = crate::pdf::faulty_service(fault) else {
        return;
    };
    let folder = Folder::new(name, &[("stuck.pdf", 2), ("good.pdf", 1)]);
    let mut find = folder.search(&["stuck.pdf", "good.pdf"], &mut pdf);
    run(&mut find, &mut pdf, |f, pdf| hanging(f, pdf).is_some());
    let doc = hanging(&find, &pdf).unwrap();
    assert!(find.skip(doc, &mut pdf));
    assert!(!find.skip(doc, &mut pdf), "only once");
    run(&mut find, &mut pdf, |f, _| f.phase == Phase::Done);

    assert_eq!((find.searched, find.skipped()), (2, 1));
    let [stuck, good] = &find.results[..] else {
        panic!("{} results", find.results.len());
    };
    assert_eq!(find.relative(&stuck.path), Path::new("stuck.pdf"));
    assert_eq!(stuck.skipped, Some(skip_reason(&PdfError::Stopped)));
    assert_eq!(stuck.total(), 0, "hits of a skipped file are not counted");
    assert_eq!((good.total(), find.hits()), (1, 1));
}

#[test]
fn a_file_that_hangs_while_opening_is_skipped() {
    skips("hang-open@stuck", "open");
}

/// Page 1 of the file is searched and has a hit, page 2 never answers.
#[test]
fn a_file_that_hangs_on_a_page_is_skipped() {
    skips("hang-text@2", "text");
}

/// An engine ended by something else than the button: the file is listed once.
#[test]
fn a_stopped_page_skips_the_file() {
    let Some(mut pdf) = crate::pdf::faulty_service("hang-text@2") else {
        return;
    };
    let folder = Folder::new("stopped", &[("stuck.pdf", 3)]);
    let mut find = folder.search(&["stuck.pdf"], &mut pdf);
    run(&mut find, &mut pdf, |f, pdf| hanging(f, pdf).is_some());
    let doc = hanging(&find, &pdf).unwrap();
    pdf.stop(doc, Duration::ZERO);
    run(&mut find, &mut pdf, |f, _| f.phase == Phase::Done);
    assert_eq!((find.searched, find.results.len(), find.hits()), (1, 1, 0));
    assert_eq!(
        find.results[0].skipped,
        Some(skip_reason(&PdfError::Stopped))
    );
}
