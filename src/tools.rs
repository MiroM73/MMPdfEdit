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
pub mod form_design;
mod hand;
pub mod links;
pub mod measure;
pub mod redact;
mod select_text;
pub mod shapes;
pub mod sign;
pub mod snapshot;
pub mod stamps;
mod typewriter;
pub mod zoom;
use crate::pdf::text::{PageText, TextRect};
use crate::t;
pub use comments::{MarkupTool, NoteTool, markup_tool_id};
pub use hand::HandTool;
pub use select_text::SelectTextTool;
pub use typewriter::TypewriterTool;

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
    /// Ctrl (Command) is held (Edit Form adds to the selection).
    pub ctrl: bool,
    /// Screen points per page point, for things of a fixed size on the screen (handles).
    pub scale: f32,
}

/// The pointer over the pages with no button down (only for a tool that [wants
/// it](Tool::wants_hover)).
#[derive(Clone, Copy, Debug)]
pub struct Hover {
    pub at: PagePos,
    /// Shift is held.
    pub shift: bool,
    /// Alt is held (the measuring tools do not snap for the moment).
    pub alt: bool,
    /// Screen points per page point.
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

/// The page the page menu was opened on (#255), as it was then.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClickedPage {
    pub page: usize,
    /// Its slot and the number of pages: both still so, or the pages changed meanwhile.
    pub slot: crate::pdf::edit::PageId,
    pub count: usize,
}

impl ClickedPage {
    /// The page, if a document of `count` pages still has it where it was clicked.
    pub fn still(self, edit: &DocEdit, count: usize) -> Option<usize> {
        (count == self.count && self.page < count && edit.slot_of(self.page) == self.slot)
            .then_some(self.page)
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
    /// *Delete Page* of the page menu (#255).
    DeletePage(ClickedPage),
    /// *Delete Pages…* of the page menu: the window, filled in with that page.
    DeletePagesWindow(ClickedPage),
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
    /// A line was drawn with the Calibrate tool (#125): its window asks for the real length.
    Calibrate,
    /// A click of the Zoom tool: the next zoom step, in or out, at this point.
    ZoomStep {
        at: PagePos,
        up: bool,
    },
    /// Open the properties window of the selected form fields (#122).
    FieldWindow,
    /// A field was made: the tool is the one that selects and moves fields (Shift keeps the
    /// creation tool).
    FormEdit,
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

    /// Whether the tool wants to know where the pointer is while no button is down (a shape
    /// that is placed point by point shows its next segment).
    fn wants_hover(&self) -> bool {
        false
    }

    /// The pointer is over the pages, no button is down. Called every frame that is drawn while
    /// it is there, so what depends on it follows a scroll or a zoom too.
    fn hover(&mut self, _hover: &Hover, _ctx: &mut ToolContext) {}

    /// The pointer is not over a page any more (only for a tool that wants hover).
    fn hover_gone(&mut self, _ctx: &mut ToolContext) {}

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

    /// Where the open menu of the tool would paste: it then offers Paste when something can be.
    fn paste_place(&self) -> Option<PagePos> {
        None
    }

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
        Box::new(redact::RedactTool::default()),
        Box::new(sign::SignTool::default()),
        Box::new(form_design::FormEditTool::default()),
        Box::new(form_design::FormOrderTool::default()),
    ];
    for kind in crate::editing::NewField::ALL {
        tools.push(Box::new(form_design::FormCreateTool::new(kind)));
    }
    for kind in ShapeKind::ALL {
        if kind.is_placed() {
            // A perimeter or an area is placed point by point (#125).
            tools.push(Box::new(measure::MeasureTool::new(kind)));
        } else {
            tools.push(Box::new(shapes::ShapeTool::new(kind)));
        }
    }
    tools.push(Box::new(measure::CalibrateTool));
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
}
