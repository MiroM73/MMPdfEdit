//! Comment → Link Web Addresses (#96): the text of every page is searched for web addresses on
//! the worker (a window of jobs at the lowest priority, like a search), and a link is added over
//! each one that has none yet – all of them as one Undo step.

use std::collections::VecDeque;

use crate::app::*;
use crate::pdf::annot::{LinkAnnot, LinkDest};
use crate::pdf::links::FoundUrl;
use crate::pdf::service::CancelToken;
use crate::pdf::text::TextRect;

const URL_WINDOW: usize = 16;

pub(in crate::app) struct UrlJob {
    doc: DocId,
    pages: usize,
    next: usize,
    answered: usize,
    tokens: VecDeque<CancelToken>,
    found: Vec<LinkAnnot>,
}

impl UrlJob {
    fn fill(&mut self, pdf: &PdfService) {
        while self.tokens.len() < URL_WINDOW && self.next < self.pages {
            self.tokens.push_back(pdf.page_urls(self.doc, self.next));
            self.next += 1;
        }
    }

    fn cancel(&mut self) {
        for token in self.tokens.drain(..) {
            token.cancel();
        }
    }
}

fn overlaps(a: &TextRect, b: &TextRect) -> bool {
    a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1
}

impl App {
    pub(in crate::app) fn start_link_urls(&mut self) {
        if self.printing_active() {
            self.info(t!("edit.error.printing"));
            return;
        }
        if let Some(job) = self.url_job.as_mut() {
            job.cancel();
        }
        let Some(doc) = self.doc() else { return };
        let (id, pages) = (doc.id, doc.pages.len());
        // The links already there are known from the edit session.
        self.prepare_session(id);
        let mut job = UrlJob {
            doc: id,
            pages,
            next: 0,
            answered: 0,
            tokens: VecDeque::new(),
            found: Vec::new(),
        };
        job.fill(&self.pdf);
        self.url_job = Some(job);
        self.info(t!("link.urls_running"));
    }

    pub(in crate::app) fn urls_received(
        &mut self,
        doc: DocId,
        page: usize,
        result: Result<Vec<FoundUrl>, PdfError>,
    ) {
        let Some(job) = self.url_job.as_mut().filter(|j| j.doc == doc) else {
            return;
        };
        job.tokens.pop_front();
        job.answered += 1;
        for url in result.unwrap_or_default() {
            for rect in url.rects {
                job.found.push(LinkAnnot {
                    page,
                    rect,
                    target: LinkDest::Uri(url.uri.clone()),
                });
            }
        }
        job.fill(&self.pdf);
        self.link_urls_frame();
    }

    /// Every frame (and after every answer): a finished search adds its links once the edit
    /// session is ready – only then are the links of the file known.
    pub(in crate::app) fn link_urls_frame(&mut self) {
        let Some(job) = self.url_job.as_ref() else {
            return;
        };
        if job.answered < job.pages {
            return;
        }
        let doc = job.doc;
        let Some(view) = self.doc_by_id(doc) else {
            self.url_job = None;
            return;
        };
        if let Some(error) = view.edit.failure.as_ref() {
            let text = edits::message(error);
            self.url_job = None;
            self.info(text);
            return;
        }
        if view.edit.phase != crate::editing::Phase::Ready {
            return;
        }
        let found = self.url_job.take().map(|j| j.found).unwrap_or_default();
        self.finish_link_urls(doc, found);
    }

    /// Adds the links found where no link is (from the file or made before): a second run adds
    /// nothing.
    fn finish_link_urls(&mut self, doc: DocId, found: Vec<LinkAnnot>) {
        let Some(view) = self.doc_by_id(doc) else {
            return;
        };
        let mut new: Vec<LinkAnnot> = Vec::new();
        for link in found {
            let taken = view
                .edit
                .links_on(link.page)
                .iter()
                .any(|(_, l, _)| overlaps(&l.rect, &link.rect))
                || new
                    .iter()
                    .any(|l| l.page == link.page && overlaps(&l.rect, &link.rect));
            if !taken {
                new.push(link);
            }
        }
        let count = new.len();
        if count > 0 {
            view.edit.add_links(new);
        }
        self.info(t!("link.urls_done", count = count));
    }

    /// The pages of a document changed: a search of its addresses names pages that moved.
    pub(in crate::app) fn link_urls_pages_changed(&mut self, doc: DocId) {
        if self.url_job.as_ref().is_some_and(|j| j.doc == doc) {
            if let Some(mut job) = self.url_job.take() {
                job.cancel();
            }
            self.info(t!("link.urls_stopped"));
        }
    }
}
