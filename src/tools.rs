//! Tools: what the mouse does on the page canvas (Hand, Select Text, later Typewriter, Highlight …).
//!
//! The canvas (`app/canvas.rs`) turns the pointer into [`PointerEvent`]s in page coordinates and
//! passes them to the active tool together with what it may read and change ([`ToolContext`]). The
//! tool says whether a drag scrolls the pages, which cursor it shows, whether it needs the text of
//! the pages, what its right-click menu holds and what it paints over the pages. A new tool is
//! added here (and a command for it); the viewer does not change. The page coordinates are PDF
//! points with the origin at the top left of the page, y down.

use std::collections::HashMap;

use eframe::egui::{self, CursorIcon, Painter, Pos2};

use crate::pdf::text::PageText;
use crate::t;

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
/// `Drag`.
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
}

#[derive(Clone, Copy, Debug)]
pub struct PointerEvent {
    pub kind: PointerKind,
    /// Where: for `Drag` on the page the button was pressed on, also outside of it; otherwise the
    /// page under the pointer. `None` = no page there (the gap between pages), or the page of the
    /// press is not in view any more.
    pub at: Option<PagePos>,
}

/// A selection of text on one page: characters from `anchor` to `head` (either may be the first).
/// It belongs to the document, not to the tool: it stays when the tool or the tab changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub page: usize,
    pub anchor: usize,
    pub head: usize,
}

/// What a tool may read and change of the document.
pub struct ToolContext<'a> {
    /// The text of the pages that is known (asked for while a tool [uses text](Tool::uses_text)).
    pub text: &'a HashMap<usize, PageText>,
    pub selection: &'a mut Option<Selection>,
}

impl ToolContext<'_> {
    /// The selected text, if any.
    pub fn selected_text(&self) -> Option<String> {
        selected_text(self.text, *self.selection)
    }
}

pub fn selected_text(
    text: &HashMap<usize, PageText>,
    selection: Option<Selection>,
) -> Option<String> {
    let sel = selection?;
    let found = text.get(&sel.page)?.text_between(sel.anchor, sel.head);
    (!found.is_empty()).then_some(found)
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

    fn pointer(&mut self, _event: &PointerEvent, _ctx: &mut ToolContext) {}

    /// Whether there still is something to show in the menu (asked every frame it is open).
    fn has_menu(&self, _ctx: &ToolContext) -> bool {
        false
    }

    /// Whether a right click at `at` opens the menu of the tool.
    fn menu_at(&self, _at: PagePos, _ctx: &ToolContext) -> bool {
        false
    }

    /// The entries of that menu. Returns the number of characters copied, if any.
    fn menu(&mut self, _ui: &mut egui::Ui, _ctx: &mut ToolContext) -> Option<usize> {
        None
    }

    /// Paints what the tool shows over the pages while it works (e.g. a rubber band).
    fn paint_overlay(&self, _painter: &Painter, _to_screen: PageToScreen<'_>) {}
}

/// Drags the page (the canvas scrolls, the tool itself does nothing).
#[derive(Default)]
pub struct HandTool;

impl Tool for HandTool {
    fn id(&self) -> &'static str {
        "hand"
    }
    fn drag_scrolls(&self) -> bool {
        true
    }
}

/// Selects text: drag over it, double click = the word, right click on the selection = Copy.
#[derive(Default)]
pub struct SelectTextTool;

impl Tool for SelectTextTool {
    fn id(&self) -> &'static str {
        "select_text"
    }
    fn cursor(&self) -> Option<CursorIcon> {
        Some(CursorIcon::Text)
    }
    fn uses_text(&self) -> bool {
        true
    }

    fn pointer(&mut self, event: &PointerEvent, ctx: &mut ToolContext) {
        match event.kind {
            PointerKind::Press => {
                *ctx.selection = event.at.and_then(|p| {
                    let at = ctx.text.get(&p.page)?.char_at(p.x, p.y, PICK_DISTANCE)?;
                    Some(Selection {
                        page: p.page,
                        anchor: at,
                        head: at,
                    })
                });
            }
            PointerKind::DoubleClick => {
                *ctx.selection = ctx.selection.and_then(|sel| {
                    let (anchor, head) = word_around(ctx.text.get(&sel.page)?, sel.anchor);
                    Some(Selection {
                        anchor,
                        head,
                        ..sel
                    })
                });
            }
            // A click without a drag only places the cursor: nothing stays selected.
            PointerKind::Click => *ctx.selection = None,
            PointerKind::Drag => {
                if let Some(p) = event.at
                    && let Some(sel) = *ctx.selection
                    && sel.page == p.page
                    && let Some(head) = ctx
                        .text
                        .get(&p.page)
                        .and_then(|t| t.char_at(p.x, p.y, f32::INFINITY))
                {
                    *ctx.selection = Some(Selection { head, ..sel });
                }
            }
        }
    }

    fn has_menu(&self, ctx: &ToolContext) -> bool {
        ctx.selected_text().is_some()
    }

    fn menu_at(&self, at: PagePos, ctx: &ToolContext) -> bool {
        let Some(sel) = ctx.selection.filter(|s| s.page == at.page) else {
            return false;
        };
        ctx.text.get(&sel.page).is_some_and(|text| {
            text.line_rects(sel.anchor, sel.head)
                .iter()
                .any(|r| (r.x0..=r.x1).contains(&at.x) && (r.y0..=r.y1).contains(&at.y))
        })
    }

    fn menu(&mut self, ui: &mut egui::Ui, ctx: &mut ToolContext) -> Option<usize> {
        let text = ctx.selected_text()?;
        if !ui.button(t!("menu.copy")).clicked() {
            return None;
        }
        let count = text.chars().count();
        ui.ctx().copy_text(text);
        ui.close();
        Some(count)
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
    vec![Box::new(HandTool), Box::new(SelectTextTool)]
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
        assert!(HandTool.drag_scrolls() && !SelectTextTool.drag_scrolls());
        assert!(HandTool.cursor().is_none() && !HandTool.uses_text());
    }

    /// Page and position of an event.
    type At = Option<(usize, f32, f32)>;

    /// "Hello world" on page 0: the characters are 10 points wide, one line at the top.
    fn run(events: &[(PointerKind, At)]) -> Option<Selection> {
        let text = HashMap::from([(0, sample("Hello world"))]);
        let mut selection = None;
        let mut tool = SelectTextTool;
        for &(kind, at) in events {
            let at = at.map(|(page, x, y)| PagePos { page, x, y });
            let mut ctx = ToolContext {
                text: &text,
                selection: &mut selection,
            };
            tool.pointer(&PointerEvent { kind, at }, &mut ctx);
        }
        selection
    }

    fn sel(anchor: usize, head: usize) -> Option<Selection> {
        Some(Selection {
            page: 0,
            anchor,
            head,
        })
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
        // The page of the press left the view: the selection stays as it was.
        assert_eq!(run(&[press, (Drag, None)]), sel(6, 6));
        // A drag that did not start on a character selects nothing.
        assert_eq!(run(&[(Press, None), (Drag, Some((0, 85.0, 5.0)))]), None);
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
    fn the_menu_opens_only_on_the_selection() {
        let text = HashMap::from([(0, sample("Hello world"))]);
        let mut selection = sel(6, 10);
        let ctx = ToolContext {
            text: &text,
            selection: &mut selection,
        };
        let at = |page, x| PagePos { page, x, y: 5.0 };
        assert!(SelectTextTool.menu_at(at(0, 75.0), &ctx));
        assert!(!SelectTextTool.menu_at(at(0, 15.0), &ctx));
        assert!(!SelectTextTool.menu_at(at(1, 75.0), &ctx));
        assert_eq!(ctx.selected_text().as_deref(), Some("world"));
    }

    #[test]
    fn word_selection_stops_at_spaces() {
        let t = sample("ab cde f");
        assert_eq!(word_around(&t, 4), (3, 5));
        assert_eq!(word_around(&t, 0), (0, 1));
        assert_eq!(word_around(&t, 7), (7, 7));
    }
}
