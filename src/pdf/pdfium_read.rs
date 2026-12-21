//! Outline, link and page text reading of the PDFium backend.

use std::sync::Arc;

use super::*;
use crate::pdf::textstyle::{
    CharStyle, StyleRun, font_family, name_is_bold, name_is_italic, push_style,
};

/// The entry of the outline for a bookmark: the page it points to (its own destination, else the
/// destination of a "go to" action) with the place and zoom of the destination (#94); `None` for
/// anything that is not a page of this document, `kept` for an action of another kind.
fn bookmark_item(
    bookmark: &PdfBookmark<'_>,
    document: &PdfDocument<'_>,
    page_count: usize,
    children: Vec<OutlineItem>,
) -> OutlineItem {
    let action = bookmark.action();
    let local = matches!(action, None | Some(PdfAction::LocalDestination(_)));
    let dest = bookmark.destination().or_else(|| {
        action
            .as_ref()
            .and_then(|a| a.as_local_destination_action())
            .and_then(|a| a.destination().ok())
    });
    let mut item = OutlineItem {
        title: bookmark.title().unwrap_or_default(),
        kept: !local,
        children,
        ..OutlineItem::default()
    };
    if local
        && let Some(LinkTarget::Page { page, at, zoom }) =
            dest.and_then(|d| dest_target(&d, document, page_count))
    {
        item.page = Some(page);
        item.top = at.and_then(|(_, y)| y);
        item.zoom = zoom;
    }
    item
}

/// A point of the user space of `page` in view coordinates (points, top left of the rotated page,
/// y down): PDFium's page -> device conversion at 1/64 pt, as for the text.
fn to_view(page: &PdfPage<'_>, x: PdfPoints, y: PdfPoints) -> Option<(f32, f32)> {
    let config = PdfRenderConfig::new().set_target_size(
        (page.width().value * TEXT_SCALE).round() as i32,
        (page.height().value * TEXT_SCALE).round() as i32,
    );
    page.points_to_pixels(x, y, &config)
        .ok()
        .map(|(px, py)| (px as f32 / TEXT_SCALE, py as f32 / TEXT_SCALE))
}

/// Where a link leads (#93): a destination in the document (`/Dest`, named destinations resolved
/// by PDFium, a GoTo action), a web address or another file. Everything else (JavaScript, named
/// actions, a page that does not exist) is `Unsupported`. The action decides first: PDFium also
/// reports the `/D` of a GoToR action as a destination, which is a page of the *other* file.
fn link_target(link: &PdfLink<'_>, document: &PdfDocument<'_>, page_count: usize) -> LinkTarget {
    let action = link.action();
    if matches!(action, None | Some(PdfAction::LocalDestination(_))) {
        let dest = link.destination().or_else(|| {
            action
                .as_ref()
                .and_then(|a| a.as_local_destination_action())
                .and_then(|a| a.destination().ok())
        });
        return dest
            .and_then(|dest| dest_target(&dest, document, page_count))
            .unwrap_or(LinkTarget::Unsupported);
    }
    match action {
        Some(PdfAction::Uri(uri)) => uri.uri().map_or(LinkTarget::Unsupported, LinkTarget::Uri),
        Some(PdfAction::Launch(launch)) => launch
            .file_path()
            .map_or(LinkTarget::Unsupported, |path| LinkTarget::File { path }),
        Some(PdfAction::RemoteDestination(remote)) => remote
            .file_path()
            .map_or(LinkTarget::Unsupported, |path| LinkTarget::File { path }),
        _ => LinkTarget::Unsupported,
    }
}

/// The page of a destination and, for `/XYZ`, `/FitH`, `/FitV`, the point to show at the top left
/// (converted on the target page; a coordinate the destination leaves out stays `None`).
fn dest_target(
    dest: &PdfDestination<'_>,
    document: &PdfDocument<'_>,
    page_count: usize,
) -> Option<LinkTarget> {
    let index = usize::try_from(dest.page_index().ok()?).ok()?;
    if index >= page_count {
        return None;
    }
    let (ux, uy, zoom) = match dest.view_settings().ok() {
        Some(PdfDestinationViewSettings::SpecificCoordinatesAndZoom(x, y, z)) => {
            (x, y, z.filter(|z| z.is_finite() && *z > 0.0))
        }
        Some(PdfDestinationViewSettings::FitPageHorizontallyToWindow(y)) => (None, y, None),
        Some(PdfDestinationViewSettings::FitPageVerticallyToWindow(x)) => (x, None, None),
        _ => (None, None, None),
    };
    let mut at = None;
    if ux.is_some() || uy.is_some() {
        let page = document.pages().get(i32::try_from(index).ok()?).ok()?;
        let (vx, vy) = to_view(
            &page,
            ux.unwrap_or(PdfPoints::ZERO),
            uy.unwrap_or(page.height()),
        )?;
        // On a page turned by a quarter the user x runs down the view.
        let sideways = matches!(
            page.rotation(),
            Ok(PdfPageRenderRotation::Degrees90 | PdfPageRenderRotation::Degrees270)
        );
        let (x_known, y_known) = if sideways {
            (uy.is_some(), ux.is_some())
        } else {
            (ux.is_some(), uy.is_some())
        };
        at = Some((x_known.then_some(vx), y_known.then_some(vy)));
    }
    Some(LinkTarget::Page {
        page: index,
        at,
        zoom,
    })
}

/// Reads one level of the outline and, below each entry, its children. The tree is walked with
/// explicit `first_child` / `next_sibling` steps and one shared `budget`, so a cycle in a damaged
/// file ends after `MAX_OUTLINE_ITEMS` entries instead of running for ever.
pub(super) fn read_outline_level(
    first: Option<PdfBookmark<'_>>,
    document: &PdfDocument<'_>,
    page_count: usize,
    depth: usize,
    budget: &mut usize,
) -> Vec<OutlineItem> {
    let mut items = Vec::new();
    let mut node = first;
    while let Some(bookmark) = node {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        let children = if depth + 1 < MAX_OUTLINE_DEPTH {
            read_outline_level(
                bookmark.first_child(),
                document,
                page_count,
                depth + 1,
                budget,
            )
        } else {
            Vec::new()
        };
        items.push(bookmark_item(&bookmark, document, page_count, children));
        node = bookmark.next_sibling();
    }
    items
}

/// The weight of a font as a number (400 normal, 700 bold).
fn weight_value(weight: PdfFontWeight) -> u32 {
    match weight {
        PdfFontWeight::Weight100 => 100,
        PdfFontWeight::Weight200 => 200,
        PdfFontWeight::Weight300 => 300,
        PdfFontWeight::Weight400Normal => 400,
        PdfFontWeight::Weight500 => 500,
        PdfFontWeight::Weight600 => 600,
        PdfFontWeight::Weight700Bold => 700,
        PdfFontWeight::Weight800 => 800,
        PdfFontWeight::Weight900 => 900,
        PdfFontWeight::Custom(w) => w,
    }
}

/// How a character looks (#194): bold by its weight or by the name of the font, italic by the
/// flag or the name, the family from the name, the fill colour. `last` remembers the family of
/// the previous font name, so the name is converted once per font and not once per character.
fn char_style(c: &PdfPageTextChar<'_>, last: &mut Option<(String, Option<Arc<str>>)>) -> CharStyle {
    let name = c.font_name();
    let bold = c.font_weight().is_some_and(|w| weight_value(w) >= 600) || name_is_bold(&name);
    let italic = c.font_is_italic() || name_is_italic(&name);
    let family = match last {
        Some((n, family)) if *n == name => family.clone(),
        _ => {
            let family = font_family(&name).map(Arc::<str>::from);
            *last = Some((name, family.clone()));
            family
        }
    };
    let color = c
        .fill_color()
        .map_or([0, 0, 0], |c| [c.red(), c.green(), c.blue()]);
    CharStyle {
        bold,
        italic,
        family,
        color,
    }
}

impl PdfiumBackend {
    /// The characters of a page; with `styles` also the look of the letters (a few more calls to
    /// PDFium for every letter: the viewer and the search do not need them).
    pub(super) fn read_page_text(
        &self,
        doc: DocId,
        page: usize,
        styles: bool,
    ) -> Result<PageText, PdfError> {
        let document = self.docs.get(&doc).ok_or(PdfError::NoSuchTarget)?;
        let page = document
            .pages()
            .get(i32::try_from(page).map_err(|_| PdfError::NoSuchTarget)?)
            .map_err(|_| PdfError::NoSuchTarget)?;
        let text = page.text().map_err(|e| PdfError::Failed(e.to_string()))?;
        // The boxes are in the (unrotated) user space of the page; PDFium's own page -> device
        // conversion applies the rotation and the page box, and gives the top-left, y-down space.
        let config = PdfRenderConfig::new().set_target_size(
            (page.width().value * TEXT_SCALE).round() as i32,
            (page.height().value * TEXT_SCALE).round() as i32,
        );
        let device = |x: PdfPoints, y: PdfPoints| {
            page.points_to_pixels(x, y, &config)
                .ok()
                .map(|(px, py)| (px as f32 / TEXT_SCALE, py as f32 / TEXT_SCALE))
        };
        // How far the page is shown turned clockwise: a glyph's angle is in its user space.
        let rotate = match page.rotation() {
            Ok(PdfPageRenderRotation::Degrees90) => 90,
            Ok(PdfPageRenderRotation::Degrees180) => 180,
            Ok(PdfPageRenderRotation::Degrees270) => 270,
            _ => 0,
        };
        let mut chars = Vec::new();
        let mut runs: Vec<StyleRun> = Vec::new();
        let mut family_of: Option<(String, Option<Arc<str>>)> = None;
        for (i, c) in text.chars().iter().take(MAX_PAGE_CHARS).enumerate() {
            let ch = c.unicode_char().unwrap_or(char::REPLACEMENT_CHARACTER);
            let rect = c
                .loose_bounds()
                .ok()
                .and_then(|b| {
                    let (ax, ay) = device(b.left(), b.bottom())?;
                    let (bx, by) = device(b.right(), b.top())?;
                    Some(TextRect {
                        x0: ax.min(bx),
                        y0: ay.min(by),
                        x1: ax.max(bx),
                        y1: ay.max(by),
                    })
                })
                .unwrap_or_default();
            let dir = c
                .angle_degrees()
                .map_or(TextDir::Right, |a| TextDir::from_angle(a, rotate));
            // A space or a generated break has no look of its own: it goes on with the run before.
            if styles && !ch.is_whitespace() && !rect.is_empty() {
                push_style(&mut runs, i, char_style(&c, &mut family_of));
            }
            chars.push(TextChar { ch, rect, dir });
        }
        Ok(PageText {
            chars,
            styles: runs,
        })
    }

    /// The links of a page (#93): their areas through the same page -> device conversion as the
    /// text, so rotation and the page box are handled alike; a destination point is converted on
    /// its own page.
    pub(super) fn read_page_links(
        &self,
        doc: DocId,
        page: usize,
    ) -> Result<Vec<PageLink>, PdfError> {
        let document = self.docs.get(&doc).ok_or(PdfError::NoSuchTarget)?;
        let pages = document.pages();
        let page_count = usize::try_from(pages.len()).unwrap_or(0);
        let page = pages
            .get(i32::try_from(page).map_err(|_| PdfError::NoSuchTarget)?)
            .map_err(|_| PdfError::NoSuchTarget)?;
        let mut out = Vec::new();
        for link in page.links().iter().take(MAX_PAGE_LINKS) {
            let Some(rect) = link.rect().ok().and_then(|b| {
                let (ax, ay) = to_view(&page, b.left(), b.bottom())?;
                let (bx, by) = to_view(&page, b.right(), b.top())?;
                Some(TextRect {
                    x0: ax.min(bx),
                    y0: ay.min(by),
                    x1: ax.max(bx),
                    y1: ay.max(by),
                })
            }) else {
                continue;
            };
            let target = link_target(&link, document, page_count);
            out.push(PageLink { rect, target });
        }
        Ok(out)
    }
}
