//! Links of a page (#93): where they are and where they lead, plus the pure rules of following
//! them (which web addresses may be opened, how a file of a link is found, the Back / Forward
//! history of the view).

use std::path::{Path, PathBuf};

use super::text::TextRect;

/// How many links of one page are read at most; a hostile file can hold any number.
pub const MAX_PAGE_LINKS: usize = 5_000;

/// A link on a page: its area in view coordinates (points, top left of the rotated page, y down,
/// like the page text) and its target.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PageLink {
    pub rect: TextRect,
    pub target: LinkTarget,
}

/// Where a link leads.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum LinkTarget {
    /// A page of the same document (0-based); `at` is the point of the destination to put at the
    /// top left of the view (view coordinates of that page), `zoom` the zoom it asks for (1.0 =
    /// 100 %), when the destination names them.
    Page {
        page: usize,
        at: Option<(Option<f32>, Option<f32>)>,
        zoom: Option<f32>,
    },
    /// A web address (`/URI` action).
    Uri(String),
    /// Another file (`/Launch` or `/GoToR`), as written in the link (often relative).
    File { path: String },
    /// Something the program does not do (JavaScript, named actions, a broken destination …).
    Unsupported,
}

/// The link under a point of a page. Links later in `/Annots` are drawn over earlier ones, so on
/// an overlap the last one wins.
pub fn link_at(links: &[PageLink], x: f32, y: f32) -> Option<&PageLink> {
    links.iter().rev().find(|l| {
        !l.rect.is_empty() && x >= l.rect.x0 && x <= l.rect.x1 && y >= l.rect.y0 && y <= l.rect.y1
    })
}

/// What may be done with a web address of a link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UriKind {
    /// `http`, `https`: opened in the default browser.
    Web,
    /// `mailto`: opened in the mail program.
    Mail,
    /// Any other scheme (`file:`, `ms-msdt:`, `javascript:` …) is never handed to the system:
    /// on Windows that would start whatever program registered the scheme.
    Refused,
}

/// Sorts a web address of a link. Leading and trailing whitespace is ignored; an address without
/// a scheme that starts with `www.` counts as a web address (it is opened as `http://…`).
pub fn uri_kind(uri: &str) -> UriKind {
    let uri = uri.trim();
    if uri.chars().any(char::is_control) {
        return UriKind::Refused;
    }
    let lower = uri.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        UriKind::Web
    } else if lower.starts_with("mailto:") {
        UriKind::Mail
    } else if lower.starts_with("www.") && !lower.contains(':') {
        UriKind::Web
    } else {
        UriKind::Refused
    }
}

/// The address to hand to the system for an allowed web address (`www.x` gets `http://`).
/// Characters a shell or a launcher could take as syntax (quotes, spaces, `<`, `>`, `^`, `|`, …)
/// are percent-encoded: a valid address has none of them anyway, and none of them can break out
/// of the argument whatever starts the browser.
pub fn uri_to_open(uri: &str) -> Option<String> {
    let uri = uri.trim();
    let address = match uri_kind(uri) {
        UriKind::Refused => return None,
        _ if uri.to_ascii_lowercase().starts_with("www.") => format!("http://{uri}"),
        _ => uri.to_string(),
    };
    let mut out = String::with_capacity(address.len());
    for c in address.chars() {
        if matches!(
            c,
            '"' | ' ' | '<' | '>' | '^' | '|' | '`' | '{' | '}' | '\\' | '\''
        ) {
            out.push_str(&format!("%{:02X}", c as u32));
        } else {
            out.push(c);
        }
    }
    Some(out)
}

/// The file a link names and whether it stays inside the folder of the document (a relative
/// path without `..`). Anything else (another drive, a network share, a path up the tree) is
/// shown to the user before it is touched: even a look at a file on a share sends the user's
/// credentials to that server.
pub fn link_file(document: &Path, link: &str) -> Option<(PathBuf, bool)> {
    let path = resolve_file(document, link)?;
    let relative = PathBuf::from(normalised(link));
    let inside = !relative.has_root()
        && relative.components().all(|c| {
            matches!(
                c,
                std::path::Component::Normal(_) | std::path::Component::CurDir
            )
        });
    Some((path, inside))
}

/// A link path with the separators of the system, without a `file:` prefix.
fn normalised(link: &str) -> String {
    let link = link.trim();
    let link = link
        .strip_prefix("file:///")
        .or_else(|| link.strip_prefix("file://"))
        .unwrap_or(link);
    link.replace('\\', "/")
        .replace('/', std::path::MAIN_SEPARATOR_STR)
}

/// The file a link names, found from the folder of the document that holds the link. A `file:`
/// URL form and `/` separators are accepted; an absolute path stays as it is.
pub fn resolve_file(document: &Path, link: &str) -> Option<PathBuf> {
    if link.trim().is_empty() {
        return None;
    }
    let path = PathBuf::from(normalised(link));
    if path.is_absolute() {
        return Some(path);
    }
    let dir = document.parent().unwrap_or(Path::new(""));
    Some(dir.join(path))
}

/// Whether a file of a link is a PDF: only those are opened (as a tab of this program); any other
/// file is never started.
pub fn is_pdf(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
}

/// A place in a document: the page and how far down that page the top of the view is (points).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewPlace {
    pub page: usize,
    /// The highest point of the page in view (upright: the top of the view). A bookmark or a link
    /// made here leads to it.
    pub y: f32,
    /// In a turned view (#113): the point of the page exactly at the top left of the view, so that
    /// Back returns to the same place; `None` upright (`y` says it all then).
    pub exact: Option<(f32, f32)>,
    /// How the view was turned when the place was recorded (#163).
    pub turn: crate::pageview::Turn,
    /// The page in the middle of the view (`page` may be only a strip at its top edge) and the
    /// point of it there (page coordinates of both axes, always on the page). Back at a different
    /// turn than `turn` puts it in the middle again, so the same content is shown; at the same
    /// turn the exact top left (`exact` / `y`) is restored.
    pub centre_page: usize,
    pub centre: (f32, f32),
}

impl ViewPlace {
    /// Practically the same place (the same page, the top of the view within a few points): not
    /// worth a second entry of the history.
    pub fn almost(&self, other: &ViewPlace) -> bool {
        self.page == other.page
            && (self.y - other.y).abs() < SAME_PLACE
            && match (self.exact, other.exact) {
                (Some(a), Some(b)) => {
                    (a.0 - b.0).abs() < SAME_PLACE && (a.1 - b.1).abs() < SAME_PLACE
                }
                (None, None) => true,
                _ => false,
            }
    }
}

/// How close (points) two places must be to count as one.
const SAME_PLACE: f32 = 4.0;

/// The default number of places a document remembers (Preferences, `Config::view_history_max`).
pub const DEFAULT_HISTORY: usize = 20;

/// The places the view jumped away from (Back) and back from (Forward), like a web browser.
#[derive(Clone, Debug, PartialEq)]
pub struct History {
    back: Vec<ViewPlace>,
    forward: Vec<ViewPlace>,
    /// How many places each list keeps; the oldest are dropped first.
    limit: usize,
}

impl Default for History {
    fn default() -> Self {
        Self::new(DEFAULT_HISTORY)
    }
}

impl History {
    pub fn new(limit: usize) -> Self {
        Self {
            back: Vec::new(),
            forward: Vec::new(),
            limit: limit.max(1),
        }
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    /// A history with these places (loaded from the store), cut to `limit`.
    pub fn with_places(limit: usize, back: Vec<ViewPlace>, forward: Vec<ViewPlace>) -> Self {
        let mut h = Self {
            back,
            forward,
            limit: limit.max(1),
        };
        h.trim();
        h
    }

    /// Changes the limit; a lower one drops the oldest places at once.
    pub fn set_limit(&mut self, limit: usize) {
        let limit = limit.max(1);
        if limit != self.limit {
            self.limit = limit;
            self.trim();
        }
    }

    fn trim(&mut self) {
        for list in [&mut self.back, &mut self.forward] {
            if list.len() > self.limit {
                list.drain(..list.len() - self.limit);
            }
        }
    }

    /// The view jumps away from `from`: it can be returned to; a new jump forgets the way forward.
    pub fn jumped(&mut self, from: ViewPlace) {
        self.remember(from);
        self.forward.clear();
    }

    /// Adds `place` to the places Back leads to (not when it is practically the last one), and
    /// leaves the way forward alone.
    pub fn remember(&mut self, place: ViewPlace) {
        if !self.back.last().is_some_and(|last| last.almost(&place)) {
            self.back.push(place);
            self.trim();
        }
    }

    /// Goes back from `here`; returns the place to show.
    pub fn back(&mut self, here: ViewPlace) -> Option<ViewPlace> {
        let to = self.back.pop()?;
        self.forward.push(here);
        self.trim();
        Some(to)
    }

    /// Goes forward from `here` again.
    pub fn forward(&mut self, here: ViewPlace) -> Option<ViewPlace> {
        let to = self.forward.pop()?;
        self.back.push(here);
        self.trim();
        Some(to)
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    /// The places of the two lists, oldest first (for the store).
    pub fn places(&self) -> (&[ViewPlace], &[ViewPlace]) {
        (&self.back, &self.forward)
    }

    /// The pages changed (deleted, moved, inserted): the remembered places mean nothing now.
    pub fn clear(&mut self) {
        self.back.clear();
        self.forward.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(x0: f32, y0: f32, x1: f32, y1: f32, page: usize) -> PageLink {
        PageLink {
            rect: TextRect { x0, y0, x1, y1 },
            target: LinkTarget::Page {
                page,
                at: None,
                zoom: None,
            },
        }
    }

    #[test]
    fn the_last_link_wins_on_an_overlap() {
        let links = [
            link(0.0, 0.0, 100.0, 20.0, 1),
            link(50.0, 0.0, 150.0, 20.0, 2),
        ];
        let target = |x, y| link_at(&links, x, y).map(|l| l.target.clone());
        assert_eq!(
            target(10.0, 10.0),
            Some(LinkTarget::Page {
                page: 1,
                at: None,
                zoom: None
            })
        );
        assert_eq!(
            target(60.0, 10.0),
            Some(LinkTarget::Page {
                page: 2,
                at: None,
                zoom: None
            })
        );
        assert_eq!(target(160.0, 10.0), None);
        assert_eq!(target(60.0, 21.0), None);
        // An empty rectangle is no link.
        assert_eq!(link_at(&[link(5.0, 5.0, 5.0, 9.0, 0)], 5.0, 6.0), None);
    }

    #[test]
    fn only_web_and_mail_addresses_are_opened() {
        assert_eq!(uri_kind("https://example.com/a?b"), UriKind::Web);
        assert_eq!(uri_kind("  HTTP://example.com "), UriKind::Web);
        assert_eq!(uri_kind("www.example.com"), UriKind::Web);
        assert_eq!(uri_kind("mailto:a@b.sk"), UriKind::Mail);
        for bad in [
            "file:///C:/Windows/System32/calc.exe",
            "ms-msdt:/id PCWDiagnostic",
            "javascript:alert(1)",
            "search-ms:query=x",
            "\\\\server\\share\\x.exe",
            "C:\\x.exe",
            "www.example.com:evil",
            "https://example.com/\nx",
            "",
        ] {
            assert_eq!(uri_kind(bad), UriKind::Refused, "{bad}");
        }
        assert_eq!(
            uri_to_open("www.example.com").as_deref(),
            Some("http://www.example.com")
        );
        assert_eq!(
            uri_to_open(" https://x.sk ").as_deref(),
            Some("https://x.sk")
        );
        assert_eq!(uri_to_open("ftp://x.sk"), None);
        // Nothing can leave the argument; a normal query string stays whole.
        assert_eq!(
            uri_to_open("https://x/\"&calc&\"").as_deref(),
            Some("https://x/%22&calc&%22")
        );
        assert_eq!(
            uri_to_open("https://x/a b|c^d<e>`{}\\'").as_deref(),
            Some("https://x/a%20b%7Cc%5Ed%3Ce%3E%60%7B%7D%5C%27")
        );
        assert_eq!(
            uri_to_open("https://x.sk/s?a=1&b=2#top").as_deref(),
            Some("https://x.sk/s?a=1&b=2#top")
        );
    }

    #[test]
    fn a_file_is_found_next_to_the_document() {
        let doc = Path::new("docs").join("book").join("main.pdf");
        assert_eq!(
            resolve_file(&doc, "part 2.pdf"),
            Some(Path::new("docs").join("book").join("part 2.pdf"))
        );
        assert_eq!(
            resolve_file(&doc, "../other/x.pdf"),
            Some(
                Path::new("docs")
                    .join("book")
                    .join("..")
                    .join("other")
                    .join("x.pdf")
            )
        );
        assert_eq!(
            resolve_file(&doc, "sub\\y.pdf"),
            Some(Path::new("docs").join("book").join("sub").join("y.pdf"))
        );
        assert_eq!(resolve_file(&doc, "  "), None);
        #[cfg(windows)]
        assert_eq!(
            resolve_file(&doc, "file:///C:/data/z.pdf"),
            Some(PathBuf::from("C:\\data\\z.pdf"))
        );
        let inside = |link| link_file(&doc, link).map(|(_, inside)| inside);
        assert_eq!(inside("part 2.pdf"), Some(true));
        assert_eq!(inside("./sub/y.pdf"), Some(true));
        assert_eq!(inside("../other/x.pdf"), Some(false));
        assert_eq!(inside("\\\\server\\share\\x.pdf"), Some(false));
        assert_eq!(inside("/x.pdf"), Some(false));
        #[cfg(windows)]
        {
            assert_eq!(inside("C:\\x.pdf"), Some(false));
            assert_eq!(inside("C:x.pdf"), Some(false));
            assert_eq!(inside("file:///C:/data/z.pdf"), Some(false));
        }
        assert!(is_pdf(Path::new("a/b.PDF")));
        assert!(!is_pdf(Path::new("a/b.pdf.exe")));
        assert!(!is_pdf(Path::new("a/b")));
    }

    #[test]
    fn back_and_forward_walk_the_jumps() {
        let p = |page| ViewPlace {
            page,
            y: 0.0,
            exact: None,
            turn: Default::default(),
            centre_page: page,
            centre: (0.0, 0.0),
        };
        let mut h = History::default();
        assert_eq!(h.back(p(0)), None);
        h.jumped(p(1)); // 1 -> 5
        h.jumped(p(5)); // 5 -> 9
        assert_eq!(h.back(p(9)), Some(p(5)));
        assert_eq!(h.back(p(5)), Some(p(1)));
        assert!(!h.can_go_back());
        assert_eq!(h.forward(p(1)), Some(p(5)));
        assert_eq!(h.forward(p(5)), Some(p(9)));
        assert_eq!(h.forward(p(9)), None);
        // A new jump after going back forgets the way forward.
        assert_eq!(h.back(p(9)), Some(p(5)));
        h.jumped(p(5));
        assert!(!h.can_go_forward());
        // The same place twice in a row is kept once; the list is bounded.
        let mut h = History::new(30);
        for i in 0..50 {
            h.jumped(p(i));
            h.jumped(p(i));
        }
        let mut n = 0;
        let mut here = p(999);
        while let Some(to) = h.back(here) {
            here = to;
            n += 1;
        }
        assert_eq!(n, 30);
        assert_eq!(here, p(20));
    }

    #[test]
    fn a_lower_limit_drops_the_oldest_places_at_once() {
        let p = |page| ViewPlace {
            page,
            y: 0.0,
            exact: None,
            turn: Default::default(),
            centre_page: page,
            centre: (0.0, 0.0),
        };
        let mut h = History::new(10);
        for i in 0..10 {
            h.jumped(p(i));
        }
        h.set_limit(3);
        let (back, _) = h.places();
        assert_eq!(back, [p(7), p(8), p(9)]);
        // Places a few points apart are one place; a limit of 0 is 1.
        let mut q = p(7);
        q.y = 2.0;
        assert!(q.almost(&p(7)));
        q.y = 40.0;
        assert!(!q.almost(&p(7)));
        h.jumped(p(9));
        assert_eq!(h.places().0.len(), 3);
        h.set_limit(0);
        assert_eq!(h.places().0, [p(9)]);
    }
}

/// A web address found in the text of a page (#96): the address and the boxes of its lines.
#[derive(Clone, Debug, PartialEq)]
pub struct FoundUrl {
    pub uri: String,
    pub rects: Vec<TextRect>,
}

/// The web addresses of a page text: `http://`, `https://` and `www.` at the start of a word, up
/// to a space; punctuation at the end (`.,;:!?` and quotes) and an unbalanced `)` / `]` are not
/// part of it. An address goes on to the next line only where the engine joined a word divided
/// at the line end (`LINE_HYPHEN`, dropped). `www.x` becomes `http://www.x`.
pub fn find_urls(text: &super::text::PageText) -> Vec<FoundUrl> {
    use super::text::LINE_HYPHEN;
    let chars = &text.chars;
    let lower: Vec<char> = chars.iter().map(|c| c.ch.to_ascii_lowercase()).collect();
    let starts_with = |at: usize, s: &str| {
        s.chars()
            .enumerate()
            .all(|(k, c)| lower.get(at + k) == Some(&c))
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let word_start =
            i == 0 || !(lower[i - 1].is_alphanumeric() || matches!(lower[i - 1], '/' | '.' | '@'));
        let scheme = ["https://", "http://", "www."]
            .into_iter()
            .find(|s| starts_with(i, s));
        let Some(scheme) = scheme.filter(|_| word_start) else {
            i += 1;
            continue;
        };
        // The characters of the address (indexes into the page), the hyphen marker skipped.
        let mut taken: Vec<usize> = Vec::new();
        let mut j = i;
        while j < chars.len() {
            let c = chars[j].ch;
            if c == LINE_HYPHEN {
                j += 1;
                continue;
            }
            if c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | '"' | '{' | '}') {
                break;
            }
            taken.push(j);
            j += 1;
        }
        // Punctuation at the end, and brackets that close nothing of the address.
        while let Some(&last) = taken.last() {
            let c = chars[last].ch;
            let text: String = taken.iter().map(|&k| chars[k].ch).collect();
            let unbalanced = |open: char, close: char| {
                c == close && text.matches(open).count() < text.matches(close).count()
            };
            if matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '’' | '”')
                || unbalanced('(', ')')
                || unbalanced('[', ']')
            {
                taken.pop();
            } else {
                break;
            }
        }
        let uri: String = taken.iter().map(|&k| chars[k].ch).collect();
        // Something after the scheme, with a dot in a www. address.
        if uri.chars().count() > scheme.len() + 2 && (scheme != "www." || uri[4..].contains('.')) {
            let (first, last) = (taken[0], *taken.last().unwrap_or(&taken[0]));
            let rects = text
                .lines(first, last)
                .into_iter()
                .map(|l| l.rect)
                .collect();
            let uri = if scheme == "www." {
                format!("http://{uri}")
            } else {
                uri
            };
            out.push(FoundUrl { uri, rects });
        }
        i = j.max(i + 1);
    }
    out
}

#[cfg(test)]
mod url_tests {
    use super::*;
    use crate::pdf::text::sample;

    fn uris(text: &str) -> Vec<String> {
        find_urls(&sample(text))
            .into_iter()
            .map(|f| f.uri)
            .collect()
    }

    #[test]
    fn web_addresses_in_the_text() {
        assert_eq!(
            uris("See https://example.com/a?b=1, or www.x.sk. (http://y.org/z_(1)) end."),
            vec![
                "https://example.com/a?b=1",
                "http://www.x.sk",
                "http://y.org/z_(1)",
            ]
        );
        assert_eq!(
            uris("mail me: a@www.x.sk, http:// alone, www.nodot"),
            Vec::<String>::new()
        );
        assert_eq!(uris("HTTPS://X.SK!"), vec!["HTTPS://X.SK"]);
        // Divided at the line end.
        let joined = format!("https://exam{}ple.com/x", crate::pdf::text::LINE_HYPHEN);
        assert_eq!(uris(&joined), vec!["https://example.com/x"]);
        let found = find_urls(&sample("go https://a.sk now"));
        assert_eq!(found[0].rects.len(), 1);
        assert_eq!(found[0].rects[0].x0, 30.0);
    }
}
