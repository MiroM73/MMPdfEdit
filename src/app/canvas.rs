//! The bridge between the page canvas and the active mouse tool (`tools.rs`, #32): the egui pointer
//! becomes events in page coordinates, the tool gets the document state it works with, and its
//! menu and overlay are shown.

use crate::app::document::DocView;
use crate::app::search::PageOnScreen;
use crate::app::*;
use crate::editing::{DocEdit, Style};
use crate::tools::{
    self, ClickedPage, Hover, PagePos, PointerEvent, PointerKind, Tool, ToolAction, ToolContext,
};

/// A drag this close (points) to an edge of the view, or beyond it, scrolls the pages.
const EDGE: f32 = 24.0;
/// Scrolling speed (points per second) per point past that line, and its limit.
const EDGE_SPEED: f32 = 15.0;
const EDGE_MAX: f32 = 2500.0;

/// How fast (points per second) a drag at `pos` scrolls a view that spans `min..max` on one axis:
/// negative towards `min`, positive towards `max`, 0 in the middle.
fn edge_speed(pos: f32, min: f32, max: f32) -> f32 {
    let past = (pos - (max - EDGE)).max(0.0) - ((min + EDGE) - pos).max(0.0);
    (past * EDGE_SPEED).clamp(-EDGE_MAX, EDGE_MAX)
}

/// The page under `pos` and the position on it.
fn under(pages: &[PageOnScreen], pos: egui::Pos2) -> Option<PagePos> {
    pages
        .iter()
        .find(|p| p.rect.contains(pos))
        .map(|p| on_page(p, pos))
}

/// The page nearest to `pos` and the position on it.
fn nearest(pages: &[PageOnScreen], pos: egui::Pos2) -> Option<PagePos> {
    pages
        .iter()
        .min_by(|a, b| {
            a.rect
                .distance_sq_to_pos(pos)
                .total_cmp(&b.rect.distance_sq_to_pos(pos))
        })
        .map(|p| on_page(p, pos))
}

/// `pos` in the coordinates of the page `p` (also outside of it).
fn on_page(p: &PageOnScreen, pos: egui::Pos2) -> PagePos {
    let (x, y) = p.to_page(pos);
    PagePos { page: p.page, x, y }
}

/// What the tools get from the settings and the state of the program.
pub(in crate::app) struct ToolSettings<'a> {
    /// The style of new text boxes.
    pub style: Option<&'a Style>,
    /// The colour of new sticky notes.
    pub note_color: [u8; 3],
    /// How the chosen shape tool draws.
    pub shape_style: crate::pdf::shape::ShapeStyle,
    pub stamp: Option<&'a crate::tools::stamps::StampChoice>,
    /// The document is being printed.
    pub locked: bool,
    /// The view is the one that is worked with (#130: another window may show the document too).
    pub live: bool,
    /// What the commands of the registry may look at (for the page menu).
    pub commands: &'a crate::commands::CommandState,
    /// The resolution of the Snapshot tool (#115).
    pub snapshot_dpi: u32,
}

/// Which menu a right click opened (kept until the menu is closed).
#[derive(Clone, Copy, PartialEq)]
enum Menu {
    None,
    /// The menu of the tool for what was clicked (a comment, the selected text …).
    Tool,
    /// The menu of the page (#88).
    Page,
}

/// The commands of the page menu, `None` = a separator; every entry is a command of the registry,
/// so its label, shortcut and state are the ones of the ribbon. Only commands the program has.
const PAGE_MENU: &[Option<Action>] = &[
    Some(Action::Cut),
    Some(Action::Copy),
    Some(Action::Paste),
    Some(Action::Delete),
    None,
    // The entries of `delete_page_entries` go here.
    Some(Action::HandTool),
    Some(Action::SelectTextTool),
    Some(Action::SnapshotTool),
    Some(Action::ZoomTool),
    None,
    Some(Action::SelectAll),
    Some(Action::SelectPage),
    None,
    Some(Action::FirstPage),
    Some(Action::PrevPage),
    Some(Action::NextPage),
    Some(Action::LastPage),
    None,
    Some(Action::Print),
    Some(Action::Find),
    None,
    Some(Action::AddBookmark),
];

/// The context menu of a page: tools, copy, select, go to, print, find. Returns the command
/// chosen. Commands that do not apply are grayed, not hidden. `delete` is the clicked page, `None`
/// when it cannot be deleted.
fn page_menu(
    ui: &mut egui::Ui,
    state: &crate::commands::CommandState,
    delete: Option<ClickedPage>,
) -> Option<ToolAction> {
    let mut chosen = None;
    for item in PAGE_MENU {
        if *item == Some(Action::HandTool) {
            chosen = delete_page_entries(ui, delete).or(chosen);
            ui.separator();
        }
        match item {
            Some(action) => {
                if crate::app::splitbutton::command_entry(ui, *action, state) {
                    chosen = Some(ToolAction::Command(*action));
                }
            }
            None => {
                ui.separator();
            }
        }
    }
    chosen
}

/// *Delete Page* and *Delete Pages…* (#255): about the clicked page, not the current or picked ones,
/// so they are not the entries of the registry's command.
fn delete_page_entries(ui: &mut egui::Ui, page: Option<ClickedPage>) -> Option<ToolAction> {
    let mut entry = |label: String| {
        let clicked = ui
            .add_enabled(page.is_some(), egui::Button::new(label))
            .clicked();
        if clicked {
            ui.close();
        }
        page.filter(|_| clicked)
    };
    let one = entry(t!("organize.delete_page")).map(ToolAction::DeletePage);
    let window = entry(t!("organize.delete")).map(ToolAction::DeletePagesWindow);
    one.or(window)
}

/// The point of a page in the middle of the view: of the page `current` if it is in view, else of
/// the first one that is.
pub(in crate::app) fn centre_of(
    pages: &[PageOnScreen],
    view: egui::Rect,
    current: usize,
) -> Option<PagePos> {
    let page = pages
        .iter()
        .find(|p| p.page == current && p.rect.intersects(view))
        .or_else(|| pages.iter().find(|p| p.rect.intersects(view)))?;
    Some(on_page(page, page.rect.intersect(view).center()))
}

/// Feeds the tool with what the pointer did on the canvas this frame and shows its menu and cursor.
/// `pages` are the pages in view. Returns what the application has to do for the tool.
pub(in crate::app) fn tool_layer(
    tool: &mut dyn Tool,
    doc: &mut DocView,
    ui: &egui::Ui,
    response: &egui::Response,
    pages: &[PageOnScreen],
    settings: &ToolSettings<'_>,
) -> Option<ToolAction> {
    let mut events = events(ui, response, pages);
    // A link wins over the tool (#93): the click follows it and is not the tool's (a press and a
    // drag still are, so a drag from a link pans or selects). Following a link changes nothing,
    // so it works while the document is printed.
    let mut link_click = None;
    let mut over_link = None;
    if tool.follows_links() {
        events.retain(|e| match (e.kind, e.at) {
            (PointerKind::Click, Some(at)) if doc.links.at(at).is_some() => {
                link_click = Some(at);
                false
            }
            _ => true,
        });
        over_link = response
            .hover_pos()
            .and_then(|pos| under(pages, pos))
            .and_then(|at| doc.links.at(at))
            .map(|link| crate::app::links::describe(&link.target));
    }
    // The view and the page under the pointer: where the Zoom tool zooms, what the loupe shows
    // (#115). The last page the pointer was over stays while it is elsewhere.
    doc.view.view_rect = ui.clip_rect();
    let hover = response.hover_pos().and_then(|pos| under(pages, pos));
    if hover.is_some() {
        doc.view.hover = hover;
        doc.view.hover_pass = ui.ctx().cumulative_pass_nr();
    }
    let (text, selection, caret, edit, sizes, listed) = doc.tool_state();
    let locked = settings.locked;
    let mut ctx = ToolContext {
        text,
        selection,
        caret,
        edit,
        style: settings.style,
        pages: sizes,
        action: None,
        note_color: settings.note_color,
        shape_style: settings.shape_style,
        stamp: settings.stamp,
        locked,
        listed,
        snapshot_dpi: settings.snapshot_dpi,
    };
    // A document being printed must not change.
    let blocked = locked && tool.changes_document();
    if tool.wants_hover() && !blocked {
        match hover_of(ui, response, pages) {
            Some(hover) => tool.hover(&hover, &mut ctx),
            None if settings.live && !ui.input(|i| i.pointer.any_down()) => {
                tool.hover_gone(&mut ctx)
            }
            None => {}
        }
    }
    if !tool.drag_scrolls() && !blocked {
        for event in events {
            tool.pointer(&event, &mut ctx);
        }
        if response.dragged_by(egui::PointerButton::Primary) {
            scroll_at_edge(ui);
        }
    } else if tool.drag_scrolls() && !blocked {
        // A tool whose drag scrolls gets only the clicks (the press may start a scroll).
        for event in events {
            if event.kind == PointerKind::Click {
                tool.pointer(&event, &mut ctx);
            }
        }
    }
    let scale = pages.first().map_or(1.0, |p| p.scale);
    // A drag that scrolls the pages is taken by the scroll area, and `response` is then no longer
    // hovered or pressed: the gesture is read from the input. The press began on the pages (not on
    // a window or a pane over them) and the button is still down.
    let held = tool.drag_scrolls()
        && ui.input(|i| i.pointer.primary_down())
        && ui
            .input(|i| i.pointer.press_origin())
            .is_some_and(|origin| {
                ui.clip_rect().contains(origin)
                    && ui.ctx().layer_id_at(origin) == Some(ui.layer_id())
            });
    if response.hovered()
        && let Some(target) = &over_link
    {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        response.clone().on_hover_text_at_pointer(target);
    } else if response.hovered() || held {
        let cx = tools::CursorContext {
            at: hover,
            scale,
            edit: ctx.edit,
            text: ctx.text,
            pressed: held,
            modifiers: ui.input(|i| i.modifiers),
        };
        // A picture drawn in code, or a system pointer.
        if let Some(kind) = tool.cursor_picture(&cx) {
            crate::cursors::request(ui.ctx(), kind);
        } else if let Some(cursor) = tool.cursor_at(&cx) {
            // The tools name the direction on the page; the screen shows it turned (#163).
            let turn = pages.first().map_or(Default::default(), |p| p.turn());
            ui.ctx()
                .set_cursor_icon(crate::pageview::turned_cursor(cursor, turn));
        }
    }
    // egui closes a context menu that is not shown every frame, so whether the right click was on
    // something is remembered.
    let flag = response.id.with("tool_menu");
    if response.secondary_clicked() {
        let at = response
            .interact_pointer_pos()
            .and_then(|pos| under(pages, pos));
        let on = at.is_some_and(|at| tool.menu_at(at, &ctx));
        if let Some(at) = at {
            let clicked = ClickedPage {
                page: at.page,
                slot: ctx.edit.slot_of(at.page),
                count: ctx.pages.len(),
            };
            ui.data_mut(|d| {
                d.insert_temp(flag, at);
                d.insert_temp(flag, clicked);
            });
        }
        if !on && let Some(at) = at {
            tool.menu_missed(at, &mut ctx);
        }
        // The menu of the tool wins; a click on a page that hit nothing opens the page menu.
        let menu = if on {
            Menu::Tool
        } else if at.is_some() {
            Menu::Page
        } else {
            Menu::None
        };
        ui.data_mut(|d| d.insert_temp(flag, menu));
    }
    let mut action = link_click.map(ToolAction::FollowLink).or(ctx.action.take());
    match ui.data(|d| d.get_temp::<Menu>(flag)).unwrap_or(Menu::None) {
        Menu::Tool if tool.has_menu(&ctx) => {
            response.context_menu(|ui| {
                action = tool.menu(ui, &mut ctx);
                // Copied fields can be pasted from the menu of the Tab Order tool too.
                if let Some(at) = tool.paste_place()
                    && settings.commands.can_paste
                {
                    ui.separator();
                    if ui.button(t!("menu.paste")).clicked() {
                        action = Some(ToolAction::PasteAt(at));
                        ui.close();
                    }
                }
            });
        }
        Menu::Page => {
            let at = ui.data(|d| d.get_temp::<PagePos>(flag));
            // `locked`: printed (no tool acts in a presentation).
            let may = !locked && settings.commands.pages_allowed && !settings.commands.read_only;
            let count = ctx.pages.len();
            let delete = ui
                .data(|d| d.get_temp::<ClickedPage>(flag))
                .filter(|c| may && count > 1 && c.still(ctx.edit, count).is_some());
            response.context_menu(|ui| {
                action = match page_menu(ui, settings.commands, delete) {
                    // Paste goes where the menu was opened.
                    Some(ToolAction::Command(Action::Paste)) => match at {
                        Some(at) => Some(ToolAction::PasteAt(at)),
                        None => Some(ToolAction::Command(Action::Paste)),
                    },
                    chosen => chosen,
                };
            });
        }
        _ => {}
    }
    action
}

/// Scrolls the pages while a drag of the tool is at the edge of the view, so a selection can go on
/// to the pages that are not shown. Repaints only while it scrolls.
fn scroll_at_edge(ui: &egui::Ui) {
    let Some(pos) = ui.input(|i| i.pointer.interact_pos()) else {
        return;
    };
    let view = ui.clip_rect();
    let speed = egui::vec2(
        edge_speed(pos.x, view.min.x, view.max.x),
        edge_speed(pos.y, view.min.y, view.max.y),
    );
    if speed != egui::Vec2::ZERO {
        let dt = ui.input(|i| i.stable_dt).min(0.05);
        // The delta moves the content, so it points against the direction of the scrolling.
        ui.scroll_with_delta_animation(-speed * dt, egui::style::ScrollAnimation::none());
        ui.ctx().request_repaint();
    }
}

/// What the tool paints itself; called after the highlights, so it lies on top of them. `listed`:
/// the comments the Comments pane read from the file (a comment picked from them is outlined too).
pub(in crate::app) fn tool_overlay(
    tool: &dyn Tool,
    ui: &egui::Ui,
    pages: &[PageOnScreen],
    edit: &DocEdit,
    listed: Option<&crate::pdf::edit::Listing>,
) {
    let to_screen = |at: PagePos| {
        pages
            .iter()
            .find(|p| p.page == at.page)
            .map(|p| p.point_to_screen(at.x, at.y))
    };
    tool.paint_overlay(ui.painter(), &to_screen, edit);
    comment_overlay(ui.painter(), &to_screen, edit, listed);
}

/// The comment picked in the Comments pane or on the page is outlined; a sticky note being dragged
/// is shown where it would go.
fn comment_overlay(
    painter: &egui::Painter,
    to_screen: tools::PageToScreen<'_>,
    edit: &DocEdit,
    listed: Option<&crate::pdf::edit::Listing>,
) {
    let accent = egui::Color32::from_rgb(0, 120, 215);
    let outline = |page: usize, r: crate::pdf::text::TextRect, dashed: bool| {
        let corner = |x, y| to_screen(PagePos { page, x, y });
        let (Some(min), Some(max)) = (corner(r.x0, r.y0), corner(r.x1, r.y1)) else {
            return;
        };
        // Corners of the page: under a turned view (#113) they are other corners on the screen.
        let rect = egui::Rect::from_two_pos(min, max).expand(2.0);
        if dashed {
            let points = [
                rect.left_top(),
                rect.right_top(),
                rect.right_bottom(),
                rect.left_bottom(),
                rect.left_top(),
            ];
            let stroke = egui::Stroke::new(1.5, accent);
            painter.extend(egui::Shape::dashed_line(&points, stroke, 4.0, 3.0));
        } else {
            let stroke = egui::Stroke::new(1.5, accent);
            painter.rect_stroke(rect, 2.0, stroke, egui::StrokeKind::Outside);
        }
    };
    // Marks for redaction that the file gives no look: the engine shows nothing of them (#108).
    let hidden = |annot: &crate::pdf::annot::Annot| {
        if let crate::pdf::annot::Annot::Redact(mark) = annot
            && !mark.drawn
        {
            tools::redact::paint_mark(painter, to_screen, mark);
        }
    };
    edit.comments().for_each(|c| hidden(c.annot));
    let list = listed.filter(|_| edit.phase != crate::editing::Phase::Ready);
    list.into_iter()
        .flat_map(|l| &l.annots)
        .for_each(|l| hidden(&l.annot));
    // Without a session the comment picked by the Hand tool comes from the pane's list (#68).
    let bounds = |key| {
        edit.bounds_of(key).or_else(|| {
            let l = listed?.annots.iter().find(|l| l.key == key)?;
            Some((l.annot.page(), l.annot.bounds()))
        })
    };
    if let Some(key) = edit.picked()
        && let Some((page, bounds)) = bounds(key)
    {
        outline(page, bounds, false);
    }
    if let Some((key, now)) = edit.moving()
        && let Some((page, _)) = edit.bounds_of(key)
    {
        outline(page, now, true);
    }
}

/// The pointer over the pages with no button down, for a tool that [wants it](Tool::wants_hover).
fn hover_of(ui: &egui::Ui, response: &egui::Response, pages: &[PageOnScreen]) -> Option<Hover> {
    if ui.input(|i| i.pointer.any_down()) || !response.hovered() {
        return None;
    }
    let at = under(pages, response.hover_pos()?)?;
    Some(Hover {
        at,
        shift: ui.input(|i| i.modifiers.shift),
        alt: ui.input(|i| i.modifiers.alt),
        scale: pages.first().map_or(1.0, |p| p.scale),
    })
}

/// The pointer events of this frame, in the order of [`PointerKind`].
fn events(ui: &egui::Ui, response: &egui::Response, pages: &[PageOnScreen]) -> Vec<PointerEvent> {
    let mut events = Vec::new();
    let (shift, alt, ctrl) =
        ui.input(|i| (i.modifiers.shift, i.modifiers.alt, i.modifiers.command));
    let scale = pages.first().map_or(1.0, |p| p.scale);
    // Where the button went down, not where the pointer is when the frame is handled: a quick
    // drag has moved on by then, and a drag from the first character of a line would start at the
    // second (#67).
    let pressed_at = ui
        .input(|i| i.pointer.press_origin())
        .filter(|pos| response.rect.contains(*pos) && response.hover_pos().is_some())
        .or_else(|| response.hover_pos());
    if ui.input(|i| i.pointer.primary_pressed())
        && let Some(pos) = pressed_at
    {
        events.push(PointerEvent {
            kind: PointerKind::Press,
            at: under(pages, pos),
            shift,
            alt,
            ctrl,
            scale,
        });
    }
    let here = response
        .interact_pointer_pos()
        .and_then(|pos| under(pages, pos));
    if response.double_clicked() {
        events.push(PointerEvent {
            kind: PointerKind::DoubleClick,
            at: here,
            shift,
            alt,
            ctrl,
            scale,
        });
    } else if response.clicked() {
        events.push(PointerEvent {
            kind: PointerKind::Click,
            at: here,
            shift,
            alt,
            ctrl,
            scale,
        });
    } else if response.dragged() {
        // The pointer may be in the gap between pages or outside of the view.
        let at = ui.input(|i| i.pointer.interact_pos()).and_then(|pos| {
            let pos = ui.clip_rect().clamp(pos);
            nearest(pages, pos)
        });
        events.push(PointerEvent {
            kind: PointerKind::Drag,
            at,
            shift,
            alt,
            ctrl,
            scale,
        });
    }
    if response.drag_stopped() {
        events.push(PointerEvent {
            kind: PointerKind::Release,
            at: here,
            shift,
            alt,
            ctrl,
            scale,
        });
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_scrolls_only_at_the_edges() {
        assert_eq!(edge_speed(300.0, 100.0, 500.0), 0.0);
        assert!(edge_speed(490.0, 100.0, 500.0) > 0.0);
        assert!(edge_speed(110.0, 100.0, 500.0) < 0.0);
        assert_eq!(edge_speed(5000.0, 100.0, 500.0), EDGE_MAX);
        assert_eq!(edge_speed(-5000.0, 100.0, 500.0), -EDGE_MAX);
    }

    #[test]
    fn the_nearest_page_takes_the_drag() {
        let page = |page, top: f32| {
            PageOnScreen::new(
                page,
                egui::Rect::from_min_size(egui::pos2(0.0, top), egui::vec2(100.0, 200.0)),
                crate::pdf::PageSize {
                    width: 100.0,
                    height: 200.0,
                },
                crate::pageview::Turn::R0,
            )
        };
        let pages = [page(0, 0.0), page(1, 220.0)];
        let at = |y| nearest(&pages, egui::pos2(50.0, y)).map(|p| p.page);
        assert_eq!(at(100.0), Some(0));
        assert_eq!(at(205.0), Some(0));
        assert_eq!(at(215.0), Some(1));
        assert_eq!(at(900.0), Some(1));
        assert_eq!(nearest(&[], egui::pos2(0.0, 0.0)), None);
    }

    #[test]
    fn a_click_on_a_turned_page_hits_what_is_drawn_there() {
        // A 100 x 200 page turned clockwise (#113) is a 400 x 200 box at 2 screen points per point.
        let page = PageOnScreen::new(
            0,
            egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(400.0, 200.0)),
            crate::pdf::PageSize {
                width: 100.0,
                height: 200.0,
            },
            crate::pageview::Turn::R90,
        );
        assert_eq!(page.scale, 2.0);
        // The top left corner of the page is at the top right of the box.
        let at = under(std::slice::from_ref(&page), egui::pos2(409.0, 21.0)).unwrap();
        assert!(
            (at.x - 0.5).abs() < 0.01 && (at.y - 0.5).abs() < 0.01,
            "{at:?}"
        );
        // What is drawn for a point is where a click finds that point again.
        let drawn = page.point_to_screen(30.0, 150.0);
        let back = under(std::slice::from_ref(&page), drawn).unwrap();
        assert!((back.x - 30.0).abs() < 0.01 && (back.y - 150.0).abs() < 0.01);
    }
}

#[cfg(test)]
mod menu_tests {
    use super::*;

    #[test]
    fn every_entry_of_the_page_menu_is_a_command() {
        for action in PAGE_MENU.iter().flatten() {
            assert!(
                crate::commands::COMMANDS
                    .iter()
                    .any(|c| c.action == *action),
                "{action:?} has no command"
            );
        }
    }
}
