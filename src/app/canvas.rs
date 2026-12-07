//! The bridge between the page canvas and the active mouse tool (`tools.rs`, #32): the egui pointer
//! becomes events in page coordinates, the tool gets the document state it works with, and its
//! menu and overlay are shown.

use crate::app::document::DocView;
use crate::app::search::PageOnScreen;
use crate::app::*;
use crate::tools::{PagePos, PointerEvent, PointerKind, Tool, ToolContext};

/// The page under `pos` and the position on it.
fn under(pages: &[PageOnScreen], pos: egui::Pos2) -> Option<PagePos> {
    pages
        .iter()
        .find(|p| p.rect.contains(pos))
        .map(|p| on_page(p, pos))
}

/// `pos` in the coordinates of the page `p` (also outside of it).
fn on_page(p: &PageOnScreen, pos: egui::Pos2) -> PagePos {
    let (x, y) = p.to_page(pos);
    PagePos { page: p.page, x, y }
}

/// Feeds the tool with what the pointer did on the canvas this frame and shows its menu and cursor.
/// `pages` are the pages in view. Returns the number of characters copied.
pub(in crate::app) fn tool_layer(
    tool: &mut dyn Tool,
    doc: &mut DocView,
    ui: &egui::Ui,
    response: &egui::Response,
    pages: &[PageOnScreen],
) -> Option<usize> {
    let (text, selection) = doc.tool_state();
    let mut ctx = ToolContext { text, selection };
    if !tool.drag_scrolls() {
        for event in events(ui, response, pages) {
            tool.pointer(&event, &mut ctx);
        }
    }
    if response.hovered()
        && let Some(cursor) = tool.cursor()
    {
        ui.ctx().set_cursor_icon(cursor);
    }
    // egui closes a context menu that is not shown every frame, so whether the right click was on
    // something is remembered.
    let flag = response.id.with("tool_menu");
    if response.secondary_clicked() {
        let on = response
            .interact_pointer_pos()
            .and_then(|pos| under(pages, pos))
            .is_some_and(|at| tool.menu_at(at, &ctx));
        ui.data_mut(|d| d.insert_temp(flag, on));
    }
    let mut copied = None;
    if ui.data(|d| d.get_temp::<bool>(flag)).unwrap_or(false) && tool.has_menu(&ctx) {
        response.context_menu(|ui| copied = tool.menu(ui, &mut ctx));
    }
    copied
}

/// What the tool paints itself; called after the highlights, so it lies on top of them.
pub(in crate::app) fn tool_overlay(tool: &dyn Tool, ui: &egui::Ui, pages: &[PageOnScreen]) {
    tool.paint_overlay(ui.painter(), &|at| {
        pages
            .iter()
            .find(|p| p.page == at.page)
            .map(|p| p.rect.min + egui::vec2(at.x, at.y) * p.scale)
    });
}

/// The pointer events of this frame, in the order of [`PointerKind`].
fn events(ui: &egui::Ui, response: &egui::Response, pages: &[PageOnScreen]) -> Vec<PointerEvent> {
    let mut events = Vec::new();
    // The page a drag is measured on.
    let origin = response.id.with("press_page");
    if ui.input(|i| i.pointer.primary_pressed())
        && let Some(pos) = response.hover_pos()
    {
        let at = under(pages, pos);
        ui.data_mut(|d| d.insert_temp(origin, at.map(|a| a.page)));
        events.push(PointerEvent {
            kind: PointerKind::Press,
            at,
        });
    }
    let here = response
        .interact_pointer_pos()
        .and_then(|pos| under(pages, pos));
    if response.double_clicked() {
        events.push(PointerEvent {
            kind: PointerKind::DoubleClick,
            at: here,
        });
    } else if response.clicked() {
        events.push(PointerEvent {
            kind: PointerKind::Click,
            at: here,
        });
    } else if response.dragged() {
        let page = ui.data(|d| d.get_temp::<Option<usize>>(origin)).flatten();
        let at = ui.input(|i| i.pointer.interact_pos()).and_then(|pos| {
            let p = pages.iter().find(|p| Some(p.page) == page)?;
            Some(on_page(p, pos))
        });
        events.push(PointerEvent {
            kind: PointerKind::Drag,
            at,
        });
    }
    events
}
