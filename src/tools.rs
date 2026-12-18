//! Tools: what the mouse does on the page canvas (Hand, Select Text, later Typewriter, Highlight …).
//!
//! The canvas (`app/canvas.rs`) turns the pointer into [`PointerEvent`]s in page coordinates and
//! passes them to the active tool together with what it may read and change ([`ToolContext`]). The
//! tool says whether a drag scrolls the pages, which cursor it shows, whether it needs the text of
//! the pages, what its right-click menu holds and what it paints over the pages. A new tool is
//! added here (and a command for it); the viewer does not change. The page coordinates are PDF
//! points with the origin at the top left of the page, y down.

use std::collections::HashMap;

use crate::cursors::CursorKind;
use eframe::egui::{self, Color32, CursorIcon, Painter, Pos2, Rect, Stroke, StrokeKind, Vec2};

use crate::editing::{Active, DocEdit, Handle, Phase, Style};
use crate::pdf::PageSize;
use crate::pdf::annot::MarkupKind;
use crate::pdf::edit::AnnotKey;
use crate::pdf::edit::Listing;
use crate::pdf::shape::{ShapeKind, ShapeStyle};

mod comments;
pub mod crop;
pub mod links;
pub mod shapes;
pub mod snapshot;
pub mod stamps;
pub mod zoom;
use crate::pdf::text::{PageText, TextRect};
use crate::t;
pub use comments::{MarkupTool, NoteTool, markup_tool_id};

/// A press this close (points) to a character starts a selection.
const PICK_DISTANCE: f32 = 20.0;

/// A position on a page. It may lie outside the page (a drag that left it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PagePos {
    pub page: usize,
    pub x: f32,
    pub y: f32,
}

/// The events of one frame arrive in this order: `Press`, then one of `DoubleClick`, `Click` or
/// `Drag`, then `Release` when a drag ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerKind {
    /// The button went down.
    Press,
    /// The second click of a double click (no `Click` follows for it).
    DoubleClick,
    /// Pressed and released without a drag.
    Click,
    /// The pointer moved with the button down.
    Drag,
    /// A drag ended.
    Release,
}

#[derive(Clone, Copy, Debug)]
pub struct PointerEvent {
    pub kind: PointerKind,
    /// Where: for `Drag` the page in view nearest to the pointer (the position may lie outside of
    /// it); otherwise the page under the pointer, `None` = no page there (the gap between pages).
    pub at: Option<PagePos>,
    /// Shift is held (extend the selection).
    pub shift: bool,
    /// Alt is held (the Zoom tool zooms out).
    pub alt: bool,
    /// Screen points per page point, for things of a fixed size on the screen (handles).
    pub scale: f32,
}

/// The index that stands for the last character of a page (the length need not be known).
pub const PAGE_END: usize = usize::MAX;

/// A character of the document; ordered by page, then by index.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TextPos {
    pub page: usize,
    pub index: usize,
}

/// A selection of text: characters from `anchor` to `head` (either may be the first), both
/// included, possibly on different pages. It belongs to the document, not to the tool: it stays
/// when the tool or the tab changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub anchor: TextPos,
    pub head: TextPos,
}

impl Selection {
    /// Everything on the pages `first..=last`.
    pub fn pages(first: usize, last: usize) -> Self {
        Self {
            anchor: TextPos {
                page: first,
                index: 0,
            },
            head: TextPos {
                page: last,
                index: PAGE_END,
            },
        }
    }

    /// The first and the last selected character.
    pub fn ordered(&self) -> (TextPos, TextPos) {
        (self.anchor.min(self.head), self.anchor.max(self.head))
    }

    /// The selected characters of `page` (first and last index), `None` if it has none.
    pub fn range_on(&self, page: usize) -> Option<(usize, usize)> {
        let (start, end) = self.ordered();
        (start.page..=end.page).contains(&page).then(|| {
            let from = if page == start.page { start.index } else { 0 };
            let to = if page == end.page {
                end.index
            } else {
                PAGE_END
            };
            (from, to)
        })
    }
}

/// What a tool may read and change of the document.
pub struct ToolContext<'a> {
    /// The text of the pages that is known (asked for while a tool [uses text](Tool::uses_text)).
    pub text: &'a HashMap<usize, PageText>,
    pub selection: &'a mut Option<Selection>,
    /// Where the last plain press was: Shift+click selects from there.
    pub caret: &'a mut Option<TextPos>,
    /// The text annotations of the document (typewriter).
    pub edit: &'a mut DocEdit,
    /// The style of new text boxes, `None` while the fonts are not known yet.
    pub style: Option<&'a Style>,
    pub pages: &'a [PageSize],
    /// Output: what the mouse asked the application to do.
    pub action: Option<ToolAction>,
    /// The colour of new sticky notes.
    pub note_color: [u8; 3],
    /// How the chosen shape tool draws new shapes.
    pub shape_style: ShapeStyle,
    /// The stamp a click of the Stamp tool places (#99).
    pub stamp: Option<&'a stamps::StampChoice>,
    /// The document is being printed: nothing may change.
    pub locked: bool,
    /// The comments the Comments pane read from the file, while the document has no edit session
    /// (#68: the Hand tool picks from them).
    pub listed: Option<&'a Listing>,
    /// The resolution of the Snapshot tool in dpi (#115).
    pub snapshot_dpi: u32,
}

/// What the cursor of a tool may depend on: where the pointer is, the document state and the text
/// of the pages in view.
pub struct CursorContext<'a> {
    /// The position on the page under the pointer.
    pub at: Option<PagePos>,
    /// Screen points per point of the page.
    pub scale: f32,
    pub edit: &'a DocEdit,
    /// The text of the pages that is known.
    pub text: &'a HashMap<usize, PageText>,
    /// The primary button is held down on the pages.
    pub pressed: bool,
    /// The modifier keys held now (the Zoom tool shows *zoom out* with Alt).
    pub modifiers: egui::Modifiers,
}

impl CursorContext<'_> {
    /// Whether the pointer is over selectable text: the same test as the start of a selection.
    pub fn over_text(&self) -> bool {
        self.at.is_some_and(|p| {
            self.text
                .get(&p.page)
                .and_then(|t| t.char_at(p.x, p.y, PICK_DISTANCE))
                .is_some()
        })
    }
}

/// What a tool asks the application to do (chosen in its menu, or done with the mouse).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ToolAction {
    /// Mark the selected text.
    Mark(MarkupKind),
    /// Write the comment of an annotation (in the Comments pane).
    EditComment(AnnotKey),
    /// Pick the comment at this point once the Comments pane's list of the file is read (Hand).
    PickListed(PagePos),
    /// Copy the selection, as Ctrl+C does.
    Copy,
    /// A bookmark from the selected text, placed by where the text is (#140).
    AddBookmark,
    /// An entry of the menu of a comment (#101).
    Clip(AnnotKey, ClipOp),
    /// Paste, chosen in the page menu at this point.
    PasteAt(PagePos),
    /// *Save attachment as…* / *Open* of the menu of an attached file (#100).
    SaveAttachment(AnnotKey),
    OpenAttachment(AnnotKey),
    /// Run a command of the registry (the page menu, #88).
    Command(crate::commands::Action),
    /// Follow the link at this point (#93).
    FollowLink(PagePos),
    /// A rectangle was dragged with the Crop tool (#104): the part of the page to keep.
    CropDrawn {
        page: usize,
        rect: TextRect,
    },
    /// A rectangle was dragged with the Snapshot tool (#115): the area to copy.
    SnapshotDrawn {
        page: usize,
        rect: TextRect,
    },
    /// The resolution chosen in the menu of the Snapshot tool.
    SnapshotDpi(u32),
    /// *Save as PNG…* of the menu of the Snapshot tool: the last snapshot.
    SnapshotSave,
    /// A rectangle was dragged with the Zoom tool (#115): zoom so that it fills the view.
    ZoomToRect {
        page: usize,
        rect: TextRect,
    },
    /// A click of the Zoom tool: the next zoom step, in or out, at this point.
    ZoomStep {
        at: PagePos,
        up: bool,
    },
    /// Open the window of a link (#96): a new one drawn at `rect`, or the link `key`.
    LinkWindow {
        key: Option<AnnotKey>,
        page: usize,
        rect: TextRect,
    },
}

/// What the menu of a comment does with the clipboard and its style.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ClipOp {
    Cut,
    Copy,
    Duplicate,
    SetDefault,
}

/// Converts a position on a page to the screen (`None` = the page is not in view); supplied by the
/// canvas for the overlay.
pub type PageToScreen<'a> = &'a dyn Fn(PagePos) -> Option<Pos2>;

pub trait Tool {
    /// The id kept in the settings (`Config::tool`).
    fn id(&self) -> &'static str;

    /// Whether dragging scrolls the pages. Such a tool gets no pointer events.
    fn drag_scrolls(&self) -> bool {
        false
    }

    /// The cursor over the pages (`None` = leave it as it is).
    fn cursor(&self) -> Option<CursorIcon> {
        None
    }

    /// Whether the tool works with the text: it is then fetched for the pages in view, and Ctrl+C
    /// copies the selection.
    fn uses_text(&self) -> bool {
        false
    }

    /// Whether a click on a link follows it (#93): the pointing hand is shown over links and the
    /// click is not handed to the tool.
    fn follows_links(&self) -> bool {
        false
    }

    /// Whether the tool works on the text annotations: the editor on the page and the style bar
    /// are shown for it.
    fn edits_text_boxes(&self) -> bool {
        false
    }

    /// Whether the pointer of the tool changes the document: it gets no events while the document
    /// is printed.
    fn changes_document(&self) -> bool {
        self.edits_text_boxes()
    }

    /// The cursor over a point of a page.
    fn cursor_at(&self, _cx: &CursorContext) -> Option<CursorIcon> {
        self.cursor()
    }

    /// A pointer drawn in code (#141) for the point, shown instead of the system one where the
    /// window can; `cursor_at` still gives the system pointer that is the fallback.
    fn cursor_picture(&self, _cx: &CursorContext) -> Option<CursorKind> {
        None
    }

    fn pointer(&mut self, _event: &PointerEvent, _ctx: &mut ToolContext) {}

    /// Whether there still is something to show in the menu (asked every frame it is open).
    fn has_menu(&self, _ctx: &ToolContext) -> bool {
        false
    }

    /// Whether a right click at `at` opens the menu of the tool.
    fn menu_at(&mut self, _at: PagePos, _ctx: &ToolContext) -> bool {
        false
    }

    /// A right click at `at` opened no menu.
    fn menu_missed(&mut self, _at: PagePos, _ctx: &mut ToolContext) {}

    /// The entries of that menu. Returns what was chosen, if the application has to do it.
    fn menu(&mut self, _ui: &mut egui::Ui, _ctx: &mut ToolContext) -> Option<ToolAction> {
        None
    }

    /// Paints what the tool shows over the pages while it works (e.g. a rubber band).
    fn paint_overlay(&self, _painter: &Painter, _to_screen: PageToScreen<'_>, _edit: &DocEdit) {}
}

/// Half the size of a resize handle on the screen (points).
const HANDLE: f32 = 4.0;
/// How close (screen points) the pointer must be to a handle.
const HANDLE_REACH: f32 = 6.0;

/// The tools that write text boxes.
pub fn is_text_tool(id: &str) -> bool {
    matches!(id, "typewriter" | "callout")
}

/// Writes text boxes: click on an empty place and type; click a box to select, move or resize it;
/// double click to change its text. As the Callout tool (#100) the click is the point the new box
/// speaks of.
#[derive(Default)]
pub struct TypewriterTool {
    pub callout: bool,
}

impl Tool for TypewriterTool {
    fn id(&self) -> &'static str {
        if self.callout {
            "callout"
        } else {
            "typewriter"
        }
    }
    fn edits_text_boxes(&self) -> bool {
        true
    }
    fn cursor(&self) -> Option<CursorIcon> {
        Some(CursorIcon::Text)
    }

    fn cursor_at(&self, cx: &CursorContext) -> Option<CursorIcon> {
        let (p, scale, edit) = (cx.at?, cx.scale, cx.edit);
        if edit
            .leader_at(p.page, p.x, p.y, HANDLE_REACH / scale)
            .is_some()
        {
            return Some(CursorIcon::Grab);
        }
        if let Some(handle) = edit.handle_at(p.page, p.x, p.y, HANDLE_REACH / scale) {
            return Some(match (handle.x, handle.y) {
                (0, _) => CursorIcon::ResizeVertical,
                (_, 0) => CursorIcon::ResizeHorizontal,
                (x, y) if x == y => CursorIcon::ResizeNwSe,
                _ => CursorIcon::ResizeNeSw,
            });
        }
        match edit.hit(p.page, p.x, p.y) {
            Some(_) => Some(CursorIcon::Move),
            None if self.callout => Some(CursorIcon::Crosshair),
            None => Some(CursorIcon::Text),
        }
    }

    fn pointer(&mut self, event: &PointerEvent, ctx: &mut ToolContext) {
        ctx.edit.callout_next = self.callout;
        if event.kind == PointerKind::Release {
            ctx.edit.release();
            return;
        }
        let Some(p) = event.at else {
            // A press beside the pages ends what was going on.
            if event.kind == PointerKind::Press {
                ctx.edit.finish_typing();
                ctx.edit.deselect();
            }
            return;
        };
        // The file is read on the first use; the click is done when that is finished.
        if ctx.edit.phase != Phase::Ready {
            if matches!(event.kind, PointerKind::Click | PointerKind::DoubleClick) {
                ctx.edit.queue(p.page, p.x, p.y);
            }
            return;
        }
        let Some(&size) = ctx.pages.get(p.page) else {
            return;
        };
        match event.kind {
            PointerKind::Press => ctx.edit.press(p.page, p.x, p.y, HANDLE_REACH / event.scale),
            PointerKind::Drag => ctx.edit.drag(p.page, p.x, p.y, size),
            PointerKind::Click => {
                if let Some(style) = ctx.style {
                    ctx.edit.click(p.page, p.x, p.y, style, size);
                }
            }
            PointerKind::DoubleClick => ctx.edit.double_click(p.page, p.x, p.y),
            PointerKind::Release => {}
        }
    }

    fn paint_overlay(&self, painter: &Painter, to_screen: PageToScreen<'_>, edit: &DocEdit) {
        let (key, rect, handles) = match edit.active {
            Active::Selected(key) => (key, None, edit.editable(key)),
            Active::Dragging { key, now, .. } => (key, Some(now), false),
            Active::Leader { key, .. } => (key, None, false),
            Active::Idle | Active::Typing(_) => return,
        };
        let Some(note) = edit.note(key) else {
            return;
        };
        let rect = rect.unwrap_or(note.rect);
        let corner = |x, y| {
            to_screen(PagePos {
                page: note.page,
                x,
                y,
            })
        };
        let (Some(min), Some(max)) = (corner(rect.x0, rect.y0), corner(rect.x1, rect.y1)) else {
            return;
        };
        let accent = Color32::from_rgb(0, 120, 215);
        // Corners of the page: other corners of the screen in a turned view (#113).
        painter.rect_stroke(
            Rect::from_two_pos(min, max),
            0.0,
            Stroke::new(1.0, accent),
            StrokeKind::Middle,
        );
        // The points of a callout's line, where they are being dragged to.
        let leader = match edit.active {
            Active::Leader { now, .. } => Some(now),
            _ => note.callout,
        };
        if let Some(leader) = leader
            && (handles || matches!(edit.active, Active::Leader { .. }))
        {
            let points = [leader.start(rect), leader.knee, leader.end];
            let shown: Vec<_> = points.iter().filter_map(|&(x, y)| corner(x, y)).collect();
            if matches!(edit.active, Active::Leader { .. }) {
                painter.add(egui::Shape::line(shown.clone(), Stroke::new(1.0, accent)));
            }
            for &at in shown.iter().skip(1) {
                painter.circle(at, HANDLE, Color32::WHITE, Stroke::new(1.0, accent));
            }
        }
        if !handles {
            return;
        }
        for handle in Handle::RESIZE {
            let (x, y) = handle.at(rect);
            if let Some(at) = corner(x, y) {
                let square = Rect::from_center_size(at, Vec2::splat(2.0 * HANDLE));
                painter.rect_filled(square, 0.0, Color32::WHITE);
                painter.rect_stroke(square, 0.0, Stroke::new(1.0, accent), StrokeKind::Middle);
            }
        }
    }
}

/// Drags the page (the canvas scrolls); a click picks the comment there (#68), from the list of the
/// Comments pane while the file is not prepared for editing, so a click does not read it.
#[derive(Default)]
pub struct HandTool {
    /// The comment whose menu is open.
    menu_key: Option<AnnotKey>,
}

impl Tool for HandTool {
    fn id(&self) -> &'static str {
        "hand"
    }
    fn drag_scrolls(&self) -> bool {
        true
    }
    fn follows_links(&self) -> bool {
        true
    }
    fn cursor_at(&self, cx: &CursorContext) -> Option<CursorIcon> {
        Some(if cx.pressed {
            CursorIcon::Grabbing
        } else {
            CursorIcon::Grab
        })
    }
    fn cursor_picture(&self, cx: &CursorContext) -> Option<CursorKind> {
        Some(if cx.pressed {
            CursorKind::ClosedHand
        } else {
            CursorKind::OpenHand
        })
    }

    /// Gets only clicks: a press may start a scroll.
    fn pointer(&mut self, event: &PointerEvent, ctx: &mut ToolContext) {
        let (PointerKind::Click, Some(p)) = (event.kind, event.at) else {
            return;
        };
        match ctx.edit.phase {
            Phase::Ready => ctx.edit.pick(ctx.edit.hit_comment(p.page, p.x, p.y)),
            // The file is being read for editing anyway: picked then.
            Phase::Preparing => ctx.edit.pick_at(p.page, p.x, p.y),
            Phase::Off => match ctx.listed {
                Some(_) => ctx
                    .edit
                    .pick(ctx.edit.hit_listed(ctx.listed, p.page, p.x, p.y)),
                None => ctx.action = Some(ToolAction::PickListed(p)),
            },
        }
    }

    fn has_menu(&self, _ctx: &ToolContext) -> bool {
        self.menu_key.is_some()
    }

    fn menu_at(&mut self, at: PagePos, ctx: &ToolContext) -> bool {
        self.menu_key = ctx.edit.hit_listed(ctx.listed, at.page, at.x, at.y);
        self.menu_key.is_some()
    }

    /// The comments are not known yet: the list is asked for and the comment there is picked, so
    /// the next right click opens its menu.
    fn menu_missed(&mut self, at: PagePos, ctx: &mut ToolContext) {
        if ctx.edit.phase == Phase::Off && ctx.listed.is_none() {
            ctx.action = Some(ToolAction::PickListed(at));
        }
    }

    fn menu(&mut self, ui: &mut egui::Ui, ctx: &mut ToolContext) -> Option<ToolAction> {
        let key = self.menu_key?;
        ctx.edit.pick(Some(key));
        comments::comment_menu(ui, ctx, key)
    }
}

/// Selects text: drag over it (also across pages), double click = the word, Shift+click = up to
/// there, right click on the selection = Copy.
#[derive(Default)]
pub struct SelectTextTool;

impl Tool for SelectTextTool {
    fn id(&self) -> &'static str {
        "select_text"
    }
    fn cursor(&self) -> Option<CursorIcon> {
        Some(CursorIcon::Text)
    }
    /// The I-beam over text, a cross with a small I-beam elsewhere (#141; the system fallback of
    /// that is the cross).
    fn cursor_at(&self, cx: &CursorContext) -> Option<CursorIcon> {
        Some(if cx.over_text() {
            CursorIcon::Text
        } else {
            CursorIcon::Crosshair
        })
    }
    fn cursor_picture(&self, cx: &CursorContext) -> Option<CursorKind> {
        (!cx.over_text()).then_some(CursorKind::CrossIBeam)
    }
    fn uses_text(&self) -> bool {
        true
    }
    fn follows_links(&self) -> bool {
        true
    }

    fn pointer(&mut self, event: &PointerEvent, ctx: &mut ToolContext) {
        // The character of `at` within `distance` points of it.
        let pick = |distance: f32| {
            let p = event.at?;
            let index = ctx.text.get(&p.page)?.char_at(p.x, p.y, distance)?;
            Some(TextPos {
                page: p.page,
                index,
            })
        };
        match event.kind {
            PointerKind::Press => {
                let at = pick(PICK_DISTANCE);
                let from = ctx.selection.map(|s| s.anchor).or(*ctx.caret);
                match from {
                    // Shift: from where the selection (or the last click) began to here; a miss
                    // changes nothing.
                    Some(anchor) if event.shift => {
                        if let Some(head) = at {
                            *ctx.selection = Some(Selection { anchor, head });
                        }
                    }
                    _ => {
                        *ctx.selection = at.map(|p| Selection { anchor: p, head: p });
                        *ctx.caret = at;
                    }
                }
            }
            PointerKind::DoubleClick if !event.shift => {
                *ctx.selection = ctx.selection.and_then(|sel| {
                    let page = sel.anchor.page;
                    let (a, b) = word_around(ctx.text.get(&page)?, sel.anchor.index);
                    Some(Selection {
                        anchor: TextPos { page, index: a },
                        head: TextPos { page, index: b },
                    })
                });
            }
            // A click without a drag only places the cursor: nothing stays selected.
            PointerKind::Click if !event.shift => *ctx.selection = None,
            PointerKind::DoubleClick | PointerKind::Click | PointerKind::Release => {}
            PointerKind::Drag => {
                if let Some(sel) = *ctx.selection
                    && let Some(head) = pick(f32::INFINITY)
                {
                    *ctx.selection = Some(Selection { head, ..sel });
                }
            }
        }
    }

    fn has_menu(&self, ctx: &ToolContext) -> bool {
        ctx.selection.is_some()
    }

    fn menu_at(&mut self, at: PagePos, ctx: &ToolContext) -> bool {
        let Some((from, to)) = ctx.selection.and_then(|s| s.range_on(at.page)) else {
            return false;
        };
        ctx.text.get(&at.page).is_some_and(|text| {
            text.line_rects(from, to)
                .iter()
                .any(|r| (r.x0..=r.x1).contains(&at.x) && (r.y0..=r.y1).contains(&at.y))
        })
    }

    fn menu(&mut self, ui: &mut egui::Ui, ctx: &mut ToolContext) -> Option<ToolAction> {
        let mut chosen = None;
        if ui.button(t!("menu.copy")).clicked() {
            chosen = Some(ToolAction::Copy);
        }
        // The same conditions as Bookmarks → Add Bookmark: not while printing, not in a document
        // whose pages may not be changed or that cannot be edited.
        let bookmarks = !ctx.locked && ctx.edit.pages_allowed && ctx.edit.failure.is_none();
        if ui
            .add_enabled(bookmarks, egui::Button::new(t!("bookmarks.add")))
            .clicked()
        {
            chosen = Some(ToolAction::AddBookmark);
        }
        if chosen.is_some() {
            ui.close();
        }
        chosen
    }
}

/// The first and the last character of the word the character `at` is in.
fn word_around(text: &PageText, at: usize) -> (usize, usize) {
    let is_word = |i: usize| text.chars.get(i).is_some_and(|c| !c.ch.is_whitespace());
    let (mut a, mut b) = (at, at);
    while a > 0 && is_word(a - 1) {
        a -= 1;
    }
    while is_word(b + 1) {
        b += 1;
    }
    (a, b)
}

/// All tools, in the order of the toolbar. The first one is used for an unknown id.
pub fn all() -> Vec<Box<dyn Tool>> {
    let mut tools: Vec<Box<dyn Tool>> = vec![
        Box::new(HandTool::default()),
        Box::new(SelectTextTool),
        Box::new(TypewriterTool { callout: false }),
        Box::new(TypewriterTool { callout: true }),
        Box::new(NoteTool::attach_file()),
        Box::new(MarkupTool::new(MarkupKind::Highlight)),
        Box::new(MarkupTool::new(MarkupKind::Underline)),
        Box::new(MarkupTool::new(MarkupKind::StrikeOut)),
        Box::new(NoteTool::default()),
        Box::new(links::LinkTool::default()),
        Box::new(crop::CropTool::default()),
        Box::new(snapshot::SnapshotTool::default()),
        Box::new(zoom::ZoomTool::default()),
        Box::new(shapes::EraserTool::default()),
        Box::new(stamps::StampTool::default()),
    ];
    for kind in ShapeKind::ALL {
        tools.push(Box::new(shapes::ShapeTool::new(kind)));
    }
    tools
}

/// The tool with `id` among `tools` (not empty).
pub fn find<'a>(tools: &'a mut [Box<dyn Tool>], id: &str) -> &'a mut dyn Tool {
    let index = tools.iter().position(|t| t.id() == id).unwrap_or(0);
    tools[index].as_mut()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::text::sample;
    use std::collections::HashSet;

    #[test]
    fn ids_are_unique_and_an_unknown_one_is_the_hand() {
        let mut tools = all();
        let ids: HashSet<&str> = tools.iter().map(|t| t.id()).collect();
        assert_eq!(ids.len(), tools.len());
        assert_eq!(find(&mut tools, "select_text").id(), "select_text");
        assert_eq!(find(&mut tools, "nonsense").id(), "hand");
        let hand = HandTool::default();
        assert!(hand.drag_scrolls() && !SelectTextTool.drag_scrolls());
        assert!(hand.cursor().is_none() && !hand.uses_text());
    }

    #[test]
    fn the_pointer_follows_the_tool_and_the_place() {
        let text = HashMap::from([(0, sample("Hello world"))]);
        let edit = DocEdit::default();
        let cx = |x: f32, y: f32, pressed: bool| CursorContext {
            at: Some(PagePos { page: 0, x, y }),
            scale: 1.0,
            edit: &edit,
            text: &text,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        // Select Text: the I-beam over text, the cross with an I-beam beside it (the same
        // distance as the start of a selection), also off the pages.
        let select = SelectTextTool;
        let on = cx(15.0, 5.0, false);
        assert!(on.over_text());
        assert_eq!(select.cursor_at(&on), Some(CursorIcon::Text));
        assert_eq!(select.cursor_picture(&on), None);
        let off = cx(400.0, 600.0, false);
        assert!(!off.over_text());
        assert_eq!(select.cursor_at(&off), Some(CursorIcon::Crosshair));
        assert_eq!(select.cursor_picture(&off), Some(CursorKind::CrossIBeam));
        let outside = CursorContext {
            at: None,
            ..cx(0.0, 0.0, false)
        };
        assert_eq!(
            select.cursor_picture(&outside),
            Some(CursorKind::CrossIBeam)
        );
        // The Hand: open, closed while the button is down.
        let hand = HandTool::default();
        assert_eq!(hand.cursor_picture(&on), Some(CursorKind::OpenHand));
        assert_eq!(hand.cursor_at(&on), Some(CursorIcon::Grab));
        let held = cx(15.0, 5.0, true);
        assert_eq!(hand.cursor_picture(&held), Some(CursorKind::ClosedHand));
        assert_eq!(hand.cursor_at(&held), Some(CursorIcon::Grabbing));
    }

    /// Page and position of an event.
    type At = Option<(usize, f32, f32)>;

    /// "Hello world" on page 0, "second" on page 1: the characters are 10 points wide, one line
    /// at the top. An event is (kind, where, Shift held).
    fn run_shift(events: &[(PointerKind, At, bool)]) -> Option<Selection> {
        let text = HashMap::from([(0, sample("Hello world")), (1, sample("second"))]);
        let (mut selection, mut caret) = (None, None);
        let mut edit = DocEdit::default();
        let mut tool = SelectTextTool;
        for &(kind, at, shift) in events {
            let at = at.map(|(page, x, y)| PagePos { page, x, y });
            let mut ctx = ToolContext {
                text: &text,
                selection: &mut selection,
                caret: &mut caret,
                edit: &mut edit,
                style: None,
                pages: &[],
                action: None,
                note_color: [0; 3],
                shape_style: ShapeStyle::default(),
                stamp: None,
                locked: false,
                listed: None,
                snapshot_dpi: 150,
            };
            let event = PointerEvent {
                kind,
                at,
                shift,
                alt: false,
                scale: 1.0,
            };
            tool.pointer(&event, &mut ctx);
        }
        selection
    }

    fn run(events: &[(PointerKind, At)]) -> Option<Selection> {
        let events: Vec<_> = events.iter().map(|&(k, at)| (k, at, false)).collect();
        run_shift(&events)
    }

    fn pos(page: usize, index: usize) -> TextPos {
        TextPos { page, index }
    }

    fn sel(anchor: usize, head: usize) -> Option<Selection> {
        Some(Selection {
            anchor: pos(0, anchor),
            head: pos(0, head),
        })
    }

    /// #68: a click of the Hand tool on a document without a session and without the list of its
    /// comments asks for the list (the file is not prepared for editing); a press does nothing.
    #[test]
    fn a_hand_click_waits_for_the_list_of_comments() {
        let text = HashMap::new();
        let (mut selection, mut caret) = (None, None);
        let mut edit = DocEdit::default();
        let mut tool = HandTool::default();
        let at = PagePos {
            page: 0,
            x: 5.0,
            y: 5.0,
        };
        let mut actions = Vec::new();
        for kind in [PointerKind::Press, PointerKind::Click] {
            let mut ctx = ToolContext {
                text: &text,
                selection: &mut selection,
                caret: &mut caret,
                edit: &mut edit,
                style: None,
                pages: &[],
                action: None,
                note_color: [0; 3],
                shape_style: ShapeStyle::default(),
                stamp: None,
                locked: false,
                listed: None,
                snapshot_dpi: 150,
            };
            let event = PointerEvent {
                kind,
                at: Some(at),
                shift: false,
                alt: false,
                scale: 1.0,
            };
            tool.pointer(&event, &mut ctx);
            actions.push(ctx.action);
        }
        assert_eq!(actions, [None, Some(ToolAction::PickListed(at))]);
        assert!(!edit.has_queued(), "the file is not read for editing");
    }

    /// #67: a drag of a markup tool that starts inside the first character of a line marks that
    /// character too (the selection starts at it and the mark is asked for on release).
    #[test]
    fn a_markup_drag_from_the_first_character_includes_it() {
        let text = HashMap::from([(0, sample("Hello world"))]);
        let (mut selection, mut caret) = (None, None);
        let mut edit = DocEdit::default();
        let mut tool = MarkupTool::new(MarkupKind::Highlight);
        let mut action = None;
        for (kind, x) in [
            (PointerKind::Press, 3.0),
            (PointerKind::Drag, 45.0),
            (PointerKind::Release, 75.0),
        ] {
            let mut ctx = ToolContext {
                text: &text,
                selection: &mut selection,
                caret: &mut caret,
                edit: &mut edit,
                style: None,
                pages: &[],
                action: None,
                note_color: [0; 3],
                shape_style: ShapeStyle::default(),
                stamp: None,
                locked: false,
                listed: None,
                snapshot_dpi: 150,
            };
            let event = PointerEvent {
                kind,
                at: Some(PagePos { page: 0, x, y: 5.0 }),
                shift: false,
                alt: false,
                scale: 1.0,
            };
            tool.pointer(&event, &mut ctx);
            action = ctx.action.take().or(action);
        }
        assert_eq!(selection, sel(0, 4));
        assert!(matches!(
            action,
            Some(ToolAction::Mark(MarkupKind::Highlight))
        ));
    }

    #[test]
    fn a_press_near_a_character_starts_a_selection() {
        use PointerKind::*;
        assert_eq!(run(&[(Press, Some((0, 65.0, 5.0)))]), sel(6, 6));
        // Far from the text, between the pages, or on a page without text: nothing.
        let started = (Press, Some((0, 65.0, 5.0)));
        assert_eq!(run(&[started, (Press, Some((0, 65.0, 500.0)))]), None);
        assert_eq!(run(&[started, (Press, None)]), None);
        assert_eq!(run(&[started, (Press, Some((3, 65.0, 5.0)))]), None);
    }

    #[test]
    fn a_drag_moves_the_end_also_outside_the_page() {
        use PointerKind::*;
        let press = (Press, Some((0, 65.0, 5.0)));
        assert_eq!(run(&[press, (Drag, Some((0, 85.0, 5.0)))]), sel(6, 8));
        assert_eq!(run(&[press, (Drag, Some((0, 5000.0, 900.0)))]), sel(6, 10));
        assert_eq!(run(&[press, (Drag, None)]), sel(6, 6));
        // A drag that did not start on a character selects nothing.
        assert_eq!(run(&[(Press, None), (Drag, Some((0, 85.0, 5.0)))]), None);
    }

    #[test]
    fn a_drag_crosses_pages() {
        use PointerKind::*;
        let press = (Press, Some((0, 65.0, 5.0)));
        let to_next = run(&[press, (Drag, Some((1, 25.0, 5.0)))]).unwrap();
        assert_eq!((to_next.anchor, to_next.head), (pos(0, 6), pos(1, 2)));
        // A page whose text is not known (yet) leaves the end where it was.
        let unknown = run(&[
            press,
            (Drag, Some((1, 25.0, 5.0))),
            (Drag, Some((2, 0.0, 0.0))),
        ]);
        assert_eq!(unknown, Some(to_next));
        // Backwards: from the second page up to the first.
        let back = run(&[(Press, Some((1, 25.0, 5.0))), (Drag, Some((0, 65.0, 5.0)))]).unwrap();
        assert_eq!(back.ordered(), (pos(0, 6), pos(1, 2)));
    }

    #[test]
    fn a_shift_click_extends_the_selection() {
        use PointerKind::*;
        let first = Some((0, 65.0, 5.0));
        let other = Some((1, 25.0, 5.0));
        let expected = Some(Selection {
            anchor: pos(0, 6),
            head: pos(1, 2),
        });
        // From the place of a plain click ...
        let events = [
            (Press, first, false),
            (Click, first, false),
            (Press, other, true),
            (Click, other, true),
        ];
        assert_eq!(run_shift(&events), expected);
        // ... or from the start of the selection; a miss and a double click change nothing.
        let events = [
            (Press, first, false),
            (Drag, Some((0, 85.0, 5.0)), false),
            (Press, other, true),
            (Press, None, true),
            (Click, None, true),
            (DoubleClick, other, true),
        ];
        assert_eq!(run_shift(&events), expected);
        // With nothing to start from it is an ordinary press.
        assert_eq!(run_shift(&[(Press, first, true)]), sel(6, 6));
    }

    #[test]
    fn a_click_clears_and_a_double_click_selects_the_word() {
        use PointerKind::*;
        let press = (Press, Some((0, 65.0, 5.0)));
        let at = press.1;
        assert_eq!(run(&[press, (Click, at)]), None);
        assert_eq!(
            run(&[press, (Click, at), press, (DoubleClick, at)]),
            sel(6, 10)
        );
        assert_eq!(run(&[(Press, None), (DoubleClick, None)]), None);
    }

    #[test]
    fn the_range_of_a_page() {
        let s = Selection {
            anchor: pos(3, 4),
            head: pos(1, 7),
        };
        assert_eq!(s.range_on(0), None);
        assert_eq!(s.range_on(1), Some((7, PAGE_END)));
        assert_eq!(s.range_on(2), Some((0, PAGE_END)));
        assert_eq!(s.range_on(3), Some((0, 4)));
        assert_eq!(s.range_on(4), None);
        assert_eq!(Selection::pages(2, 2).range_on(2), Some((0, PAGE_END)));
    }

    #[test]
    fn the_menu_opens_only_on_the_selection() {
        let text = HashMap::from([(0, sample("Hello world"))]);
        let (mut selection, mut caret) = (sel(6, 10), None);
        let mut edit = DocEdit::default();
        let ctx = ToolContext {
            text: &text,
            selection: &mut selection,
            caret: &mut caret,
            edit: &mut edit,
            style: None,
            pages: &[],
            action: None,
            note_color: [0; 3],
            shape_style: ShapeStyle::default(),
            stamp: None,
            locked: false,
            listed: None,
            snapshot_dpi: 150,
        };
        let at = |page, x| PagePos { page, x, y: 5.0 };
        assert!(SelectTextTool.menu_at(at(0, 75.0), &ctx));
        assert!(!SelectTextTool.menu_at(at(0, 15.0), &ctx));
        assert!(!SelectTextTool.menu_at(at(1, 75.0), &ctx));
        assert!(SelectTextTool.has_menu(&ctx));
    }

    #[test]
    fn word_selection_stops_at_spaces() {
        let t = sample("ab cde f");
        assert_eq!(word_around(&t, 4), (3, 5));
        assert_eq!(word_around(&t, 0), (0, 1));
        assert_eq!(word_around(&t, 7), (7, 7));
    }
}
