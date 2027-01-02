//! The pages chosen under *Pages* in the Print window and their preview (#254). The preview and the
//! Print button ask the same function, so they cannot differ.

use super::sheets::{self, Look};
use crate::app::document::DocView;
use crate::app::page_preview::{PagePreview, PreviewSource};
use crate::app::*;
use crate::pdf::PageSize;
use crate::print::{RangeError, RangeKind, parse_range};
use crate::summary_pdf;

/// The pages (0-based, in print order) of a document of `count` pages that `range` chooses.
/// `current = None`: there is no current page (the comment summary), all pages stand for it.
fn chosen_pages(
    (range, text): (RangeKind, &str),
    count: usize,
    current: Option<usize>,
) -> Result<Vec<usize>, RangeError> {
    match (range, current) {
        (RangeKind::Custom, _) => parse_range(text, count),
        (RangeKind::Current, Some(current)) => Ok(vec![current]),
        _ => Ok((0..count).collect()),
    }
}

/// The last answer of `chosen_pages` and what it was asked: a list of thousands of pages is not
/// made in every frame.
struct Chosen {
    range: RangeKind,
    text: String,
    count: usize,
    current: Option<usize>,
    pages: Result<Vec<usize>, RangeError>,
}

/// What is previewed.
pub(super) enum Paper<'a> {
    Doc(&'a DocView),
    /// The comment summary, a file in memory: all its pages have one size and never change.
    Summary(DocId),
}

#[derive(Default)]
pub(in crate::app) struct Preview {
    pub view: PagePreview,
    /// The side of the sheets shown (#260).
    pub sheet: usize,
    chosen: Option<Chosen>,
}

impl Preview {
    /// The pages chosen, made anew only when something they come from changed. Another choice of
    /// the user that gives other pages is shown from its first page.
    pub(super) fn pages(
        &mut self,
        (range, text): (RangeKind, &str),
        count: usize,
        current: Option<usize>,
    ) -> Result<&[usize], &RangeError> {
        let chosen = match self.chosen.take() {
            Some(c)
                if (c.range, c.count, c.current) == (range, count, current) && c.text == text =>
            {
                c
            }
            old => {
                let pages = chosen_pages((range, text), count, current);
                if old.is_some_and(|c| (c.range != range || c.text != text) && c.pages != pages) {
                    self.view.rewind();
                    self.sheet = 0;
                }
                Chosen {
                    range,
                    text: text.to_owned(),
                    count,
                    current,
                    pages,
                }
            }
        };
        self.chosen.insert(chosen).pages.as_deref()
    }

    /// Fills the rest of `ui` with the pages of the last `pages`, or with the sheets they make
    /// (`look`); `view.ask` comes afterwards.
    pub(super) fn ui(&mut self, ui: &mut egui::Ui, paper: &Paper, look: Option<Look>) {
        let pages = match &self.chosen {
            Some(Chosen {
                pages: Ok(pages), ..
            }) => pages.as_slice(),
            _ => &[],
        };
        let (width, height) = summary_pdf::PAGE;
        let size = |page: usize| match paper {
            Paper::Doc(doc) => doc.pages.get(page).copied().unwrap_or(PageSize {
                width: 1.0,
                height: 1.0,
            }),
            Paper::Summary(_) => PageSize { width, height },
        };
        let revision = |page| match paper {
            Paper::Doc(doc) => doc.revision(page),
            Paper::Summary(_) => 0,
        };
        let source = PreviewSource {
            doc: match paper {
                Paper::Doc(doc) => doc.id,
                Paper::Summary(id) => *id,
            },
            pages,
            size: &size,
            revision: &revision,
        };
        match look {
            Some(look) => sheets::ui(ui, &mut self.view, &mut self.sheet, &look, &source),
            None => self.view.ui(ui, &source),
        }
    }

    #[cfg(test)]
    pub fn listed(&self) -> Option<&[usize]> {
        self.chosen.as_ref()?.pages.as_deref().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_of_range() {
        let chosen = |range, text, current| chosen_pages((range, text), 5, current);
        assert_eq!(
            chosen(RangeKind::All, "x", Some(2)),
            Ok(vec![0, 1, 2, 3, 4])
        );
        assert_eq!(chosen(RangeKind::Current, "x", Some(2)), Ok(vec![2]));
        assert_eq!(
            chosen(RangeKind::Current, "", None),
            Ok(vec![0, 1, 2, 3, 4])
        );
        // In print order, with the duplicates.
        let custom = chosen(RangeKind::Custom, "5, 1-2, 5", Some(2));
        assert_eq!(custom, Ok(vec![4, 0, 1, 4]));
        assert_eq!(chosen(RangeKind::Custom, "", None), Err(RangeError::Empty));
    }

    #[test]
    fn the_list_is_made_only_when_its_inputs_change() {
        let mut preview = Preview::default();
        let range = (RangeKind::Custom, "1-4000");
        let list = preview.pages(range, 5000, Some(0)).expect("pages").as_ptr();
        let again = preview.pages(range, 5000, Some(0)).expect("pages");
        assert_eq!((again.as_ptr(), again.len()), (list, 4000));
        assert!(preview.pages(range, 3000, Some(0)).is_err());
    }
}
