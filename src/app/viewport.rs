//! One view of the document in the central panel (#114: a split document has two): the pages in
//! a scroll area, the keys and the wheel, the tools and the layers over the pages.
//!
//! Only the tiles that touch the visible part (plus a margin for scrolling ahead) are asked for;
//! the viewer (`viewer.rs`) cancels what none of the views wants any more.

use std::collections::HashSet;
use std::ops::Range;

use crate::app::document::MAX_PENDING_TILES;
use crate::app::rotateview::{centre_page, paint_turned, view_place};
use crate::app::viewer::{paint_texture, thumbnail_of};
use crate::app::*;
use crate::pageview::{PageTransform, turned_sizes};
use crate::pdf::service::Priority;
use crate::pdf::{PageSize, RenderSpec, Tile};
use crate::previews;
use crate::tools;
use crate::view::{self, Layout, PAGE_GAP, ZOOM_MAX, ZOOM_MIN, ZoomMode};

/// How far an arrow key scrolls (points) and how much pushing against the end of a page in single
/// page mode turns it.
const KEY_STEP: f32 = 60.0;
const TURN_PUSH: f32 = 40.0;

/// What a view did in a frame, for the viewer to finish once for all views.
#[derive(Default)]
pub(in crate::app) struct ViewFrame {
    /// The tiles the view shows or prepares: the requests of no view are cancelled.
    pub wanted: HashSet<RenderSpec>,
    /// The pages in view (the previews are prepared around them).
    pub in_view: Range<usize>,
    /// What the tool asks the application to do.
    pub action: Option<tools::ToolAction>,
}

/// What all views of a frame did together.
pub(in crate::app) struct FramesDone {
    /// The tiles any view wants: a request is cancelled only when no view wants it (#114: two
    /// views would cancel each other's requests every frame otherwise).
    pub wanted: HashSet<RenderSpec>,
    /// The pages in view of each view.
    pub in_view: Vec<Range<usize>>,
    /// The first action of a tool.
    pub action: Option<tools::ToolAction>,
}

/// Puts the frames of the views together.
pub(in crate::app) fn merge_frames(frames: Vec<ViewFrame>) -> FramesDone {
    let mut done = FramesDone {
        wanted: HashSet::new(),
        in_view: Vec::with_capacity(frames.len()),
        action: None,
    };
    for frame in frames {
        done.wanted.extend(frame.wanted);
        done.in_view.push(frame.in_view);
        done.action = done.action.or(frame.action);
    }
    done
}

impl App {
    /// Shows `doc.view` of the active document in `ui`. `focused`: the view the keys, the find
    /// reveal and the text editors belong to (a split document, #114, shows the other one with
    /// `false`); `slot`: where it is on the screen (its scroll area).
    pub(in crate::app) fn show_view(
        &mut self,
        ui: &mut egui::Ui,
        focused: bool,
        slot: usize,
    ) -> ViewFrame {
        let mut frame = ViewFrame::default();
        let avail = ui.available_size();
        let ppp = ui.ctx().pixels_per_point();

        // Ctrl + mouse wheel (and the pinch gesture) zoom the document.
        let zoom_delta = ui.input(|i| i.zoom_delta());
        if zoom_delta != 1.0
            && uizoom::document_is_target(ui.ctx())
            && focused
            && ui.rect_contains_pointer(ui.max_rect())
            && let Some(shown) = self.doc().map(|d| d.view.percent)
        {
            let percent = (shown * zoom_delta).clamp(ZOOM_MIN, ZOOM_MAX);
            self.set_zoom_mode(ZoomMode::Percent(percent));
        }

        let view_mode = self.view_mode();
        // A presentation (#116) reads the keys and the wheel itself and has no tool.
        let presenting = self.presenting();
        let commands = self.command_state();
        let zoom_mode = self.zoom_mode();
        let dark = self.tabs.get(self.active).map_or(Dark::Off, |t| t.dark);
        // What a blank page looks like until its tiles arrive (the inverted white).
        let paper = if dark.is_on() {
            egui::Color32::BLACK
        } else {
            egui::Color32::WHITE
        };
        let stamp = self.stamp_choice();
        let cover = self.cfg.two_page_cover;
        let rtl = self.right_to_left();
        let two_pages = view_mode.two_pages();
        let turn = self.view_turn();
        // Not in a presentation.
        let compare_overlay = if presenting {
            None
        } else {
            self.doc().and_then(|d| self.compare_overlay(d.id))
        };
        let Some(doc) = self.tabs.get_mut(self.active).and_then(|t| t.doc.as_mut()) else {
            return frame;
        };
        // Rotate View (#113): the zoom, the layout and the renders work with the pages as they are
        // seen; `doc.pages` (upright) only with the page <-> screen transform and the previews.
        let sizes = turned_sizes(&doc.pages, turn);
        let percent =
            view::effective_percent(zoom_mode, &sizes, view_mode, doc.view.current, cover, avail);

        // A requested page change, resolved here because the layout is known now.
        let new_layout = |current| {
            Layout::directed(
                &sizes, view_mode, current, cover, rtl, percent, ppp, avail.x,
            )
        };
        let mut layout = new_layout(doc.view.current);
        // The transform of a page in the coordinates of the scrolled content.
        let placed = |size: PageSize, prect: egui::Rect| {
            let scale = prect.width() / turn.turned(size).width.max(1.0);
            PageTransform::new(size, turn, scale, prect.min)
        };
        // A hit to show: its page and position are known once the text of the page is here.
        // The hit of Find is shown by the focused view (#114).
        let reveal = focused
            .then(|| doc.take_reveal())
            .flatten()
            .or_else(|| doc.view.goto_point.take());
        // A link or Back / Forward: a point at the top left of the view (#93).
        let place = if reveal.is_none() {
            doc.view.goto_place.take()
        } else {
            None
        };
        if let Some((page, _, _)) = reveal {
            // A found text a page or more away is a jump: Previous View leads back (#175).
            if !presenting && page.abs_diff(doc.view.top.page) >= 1 {
                doc.record_jump();
            }
            doc.view.goto = Some(page);
        } else if let Some(p) = place {
            doc.view.goto = Some(p.page.min(doc.pages.len().saturating_sub(1)));
        } else if focused && let Some(r) = doc.reveal {
            search::want_text(doc, &self.pdf, r.page);
        }
        let jumped_to = doc.view.goto.take();
        if let Some(target) = jumped_to {
            doc.view.current = target;
            if !view_mode.scrolls() {
                // One page or spread at a time: the one of the target.
                layout = new_layout(target);
            }
            // The top of the row: in a row of two pages a lower page is centred in it.
            let mut y = layout.row_top(target).map_or(0.0, |top| top - PAGE_GAP);
            if std::mem::take(&mut doc.view.to_bottom) {
                // The end of the page (the scroll area clamps the offset).
                y = layout.content.y;
            }
            doc.view.jump = Some(egui::vec2(doc.view.scroll.x, y));
            if let Some((_, rx, ry)) = reveal
                && let Some(prect) = layout.page_rect(target)
            {
                // Put the hit in the upper third of the view (and in view sideways).
                let hit = placed(doc.pages[target], prect).to_screen(rx, ry);
                let x = if hit.x < doc.view.scroll.x + 20.0
                    || hit.x > doc.view.scroll.x + avail.x - 60.0
                {
                    (hit.x - avail.x / 3.0).max(0.0)
                } else {
                    doc.view.scroll.x
                };
                doc.view.jump = Some(egui::vec2(x, (hit.y - avail.y / 3.0).max(0.0)));
            }
            if let Some(p) = place
                && let Some(prect) = layout.page_rect(target)
            {
                let (x, y) = placed(doc.pages[target], prect).scroll_to(p.x, p.y, p.upright, avail);
                // Centred: the point is in the middle of the view, not at its top left.
                let (half_x, half_y) = if p.centred {
                    (avail.x / 2.0, avail.y / 2.0)
                } else {
                    (0.0, 0.0)
                };
                let x = x.map_or(doc.view.scroll.x, |x| (x - half_x).max(0.0));
                let y = y.map_or(prect.min.y - PAGE_GAP, |y| y - half_y);
                doc.view.jump = Some(egui::vec2(x, y.max(0.0)));
            }
        } else if doc.view.percent > 0.0 && (doc.view.percent - percent).abs() > 0.01 {
            // Zoom changed (or the window, which moves a fit zoom): keep the point in the middle
            // of the view in the middle (the middle of the old view, not of the new one).
            doc.view.jump = Some(view::keep_middle(
                doc.view.middle,
                (doc.view.scroll, doc.view.content, doc.view.size),
                &layout,
                avail,
            ));
        }
        doc.view.percent = percent;
        doc.view.content = layout.content;

        // Keys and the wheel at the edge of the page. In single page mode pushing on past the end
        // of the page turns it (like PDF-XChange); the keys also scroll when nothing is typed.
        let typing = ui.ctx().text_edit_focused();
        // Space toggles the check box or radio button that has the focus; it does not scroll then.
        let space_free = !forms::button_has_focus(ui.ctx());
        let over = ui.rect_contains_pointer(ui.max_rect());
        let (key_dx, key_dy, wheel, edge) = ui.input(|i| {
            if presenting {
                return (0.0, 0.0, 0.0, 0);
            }
            let mut edge = 0i32;
            let mut dx = 0.0;
            let mut dy = 0.0;
            // The keys scroll the focused view only (#114).
            if !typing && focused {
                if i.key_pressed(egui::Key::ArrowDown) {
                    dy += KEY_STEP;
                }
                if i.key_pressed(egui::Key::ArrowUp) {
                    dy -= KEY_STEP;
                }
                if i.key_pressed(egui::Key::ArrowRight) {
                    dx += KEY_STEP;
                }
                if i.key_pressed(egui::Key::ArrowLeft) {
                    dx -= KEY_STEP;
                }
                // Home / End: the start / the very end of the document (Ctrl+Home / Ctrl+End jump
                // to the first / last page through the command registry).
                if i.key_pressed(egui::Key::Home) && i.modifiers.is_none() {
                    edge = -1;
                }
                if i.key_pressed(egui::Key::End) && i.modifiers.is_none() {
                    edge = 1;
                }
                if space_free && i.key_pressed(egui::Key::Space) {
                    let screen = avail.y * 0.9;
                    dy += if i.modifiers.shift { -screen } else { screen };
                }
            }
            let wheel = if over && !i.modifiers.command {
                -i.smooth_scroll_delta.y
            } else {
                0.0
            };
            (dx, dy, wheel, edge)
        });
        if edge != 0 && doc.view.goto.is_none() && !doc.pages.is_empty() {
            doc.view.to_bottom = edge > 0;
            doc.view.goto = Some(if edge > 0 { doc.pages.len() - 1 } else { 0 });
            ui.ctx().request_repaint();
        }
        let mut flip = 0i32;
        let push = if key_dy != 0.0 { key_dy } else { wheel };
        if !view_mode.scrolls() && push != 0.0 && jumped_to.is_none() {
            let at_top = doc.view.scroll.y <= 0.5;
            let at_bottom = doc.view.scroll.y + avail.y >= layout.content.y - 0.5;
            if (push > 0.0 && at_bottom) || (push < 0.0 && at_top) {
                if doc.view.overscroll.signum() != push.signum() {
                    doc.view.overscroll = 0.0;
                }
                doc.view.overscroll += push;
                if doc.view.overscroll.abs() >= TURN_PUSH {
                    flip = if push > 0.0 { 1 } else { -1 };
                    doc.view.overscroll = 0.0;
                }
            } else {
                doc.view.overscroll = 0.0;
            }
        }
        if flip == 0
            && (key_dx != 0.0 || key_dy != 0.0)
            && doc.view.jump.is_none()
            && jumped_to.is_none()
        {
            doc.view.jump = Some(egui::vec2(
                (doc.view.scroll.x + key_dx).max(0.0),
                (doc.view.scroll.y + key_dy).max(0.0),
            ));
        }

        // The mouse tool says whether a drag scrolls the pages or is its own.
        let tool = tools::find(&mut self.tools, &self.cfg.tool);
        let drag = if tool.drag_scrolls() {
            egui::scroll_area::DragScroll::Always
        } else {
            egui::scroll_area::DragScroll::Never
        };
        let mut area = egui::ScrollArea::both()
            .auto_shrink([false, false])
            .scroll_source(egui::scroll_area::ScrollSource {
                drag,
                ..Default::default()
            })
            .id_salt(("document", doc.id, slot));
        let jump = doc.view.jump.take();

        let mut wanted: HashSet<RenderSpec> = HashSet::new();
        let mut shown_page = doc.view.current;
        let mut in_view = 0..0;
        let pdf = &self.pdf;
        let mut action = None;
        let style = self.typing.style.as_ref();
        let locked = presenting || self.print_job.as_ref().is_some_and(|j| j.doc() == doc.id);
        let note_color = self.cfg.note_color;
        let shape_style = ShapeKind::from_id(&self.cfg.tool)
            .map(|kind| self.cfg.shapes.of(kind))
            .unwrap_or_default();
        let link_borders = self.cfg.link_borders;
        let crop_open = self.crop_win.is_open();
        let snapshot_dpi = self.cfg.snapshot_dpi;
        let editor = &mut self.typing.editor;
        let form_look = forms::FormLook {
            highlight: self.cfg.highlight_fields,
            required: self.cfg.highlight_required,
            font: self.cfg.type_font.clone(),
            paper,
            // The fields work with the Hand tool and with Select Text, like in PDF-XChange (#75).
            // Typed into in the focused view only (#114): one editor of a field at a time; the other
            // view holds passive widgets (#170).
            enabled: (tool.drag_scrolls() || tool.id() == "select_text") && !locked,
            focused,
            slot,
        };
        // A press on the track beside the handle turns a page (#174): the bar must look the same
        // hovered or not, because the areas over the track take the hover from it.
        let scroll_style = ui.spacing().scroll;
        let outer = ui.available_rect_before_wrap();
        if !presenting {
            scrolltrack::track_style(&mut ui.spacing_mut().scroll);
        }
        if let Some(offset) = jump {
            area = jump_to(ui, area, offset);
        }
        let out = area.show_viewport(ui, |ui, viewport| {
            // A drag scrolls the view (the scroll area takes it); a click is the tool's.
            let sense = if tool.drag_scrolls() {
                egui::Sense::click()
            } else {
                egui::Sense::click_and_drag()
            };
            let (rect, content_response) = ui.allocate_exact_size(layout.content, sense);
            let mut on_screen_pages: Vec<search::PageOnScreen> = Vec::new();
            let origin = rect.min.to_vec2();
            // Pages and tiles start on whole physical pixels, so the text stays sharp and tiles
            // do not show seams (the scroll offset may be fractional).
            let snap = |v: f32| (v * ppp).round() / ppp;
            let margin = viewport.height() * 0.5;
            let ahead = viewport.expand(margin);
            for page in layout.visible(ahead.min.y, ahead.max.y) {
                let Some(prect) = layout.page_rect(page) else {
                    continue;
                };
                // The page as it is seen (turned, #113): its tiles are of the turned page.
                let (pw, ph) = view::page_pixels(sizes[page], percent, ppp);
                let moved = prect.translate(origin);
                let on_screen = egui::Rect::from_min_size(
                    egui::pos2(snap(moved.min.x), snap(moved.min.y)),
                    prect.size(),
                );
                on_screen_pages.push(search::PageOnScreen::new(
                    page,
                    on_screen,
                    doc.pages[page],
                    turn,
                ));
                ui.painter().rect_filled(on_screen, 0.0, paper);
                ui.painter().rect_stroke(
                    on_screen,
                    0.0,
                    egui::Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color),
                    egui::StrokeKind::Outside,
                );
                if let Some(message) = doc.failed_pages.get(&page) {
                    paint_message(ui, on_screen, paper, message);
                    continue;
                }
                // The part of the page to show now and the part to prepare, in page pixels.
                let area_px = |r: egui::Rect| {
                    let r = r.intersect(prect);
                    let (min, max) = ((r.min - prect.min) * ppp, (r.max - prect.min) * ppp);
                    view::tiles_in(pw, ph, min.x, min.y, max.x, max.y)
                };
                let visible: Vec<Tile> = area_px(viewport);
                let revision = doc.revision(page);
                let spec_of = |tile: Tile| RenderSpec {
                    doc: doc.id,
                    page,
                    width: pw,
                    height: ph,
                    tile,
                    dark,
                    revision,
                    turn,
                };
                // Tiles of the page are still missing (after a zoom step, or scrolled to): the
                // preview of the page and over it the cached tiles of other zooms stand in,
                // scaled, so there is no blank page.
                if visible.iter().any(|t| !doc.tiles.contains(&spec_of(*t))) {
                    let preview = previews::spec(doc.id, page, doc.pages[page], dark, revision);
                    let thumb = thumbnail_of(&doc.pane, page, dark);
                    let texture = match doc.previews.get(&preview) {
                        Some(texture) => Some(texture),
                        None => thumb.and_then(|s| doc.pane.thumbs.get(&s)),
                    };
                    // The previews and thumbnails are of the upright page: drawn turned.
                    if let Some(texture) = texture {
                        paint_turned(ui.painter(), texture.id(), on_screen, turn);
                    }
                    let stand_ins = view::placeholders(
                        doc.tiles.keys(),
                        doc.id,
                        page,
                        dark,
                        (pw, ph),
                        revision,
                        turn,
                    );
                    for old in stand_ins {
                        let frac = view::tile_fractions(old.tile, old.width, old.height);
                        let size = on_screen.size();
                        let dest = egui::Rect::from_min_max(
                            on_screen.min + egui::vec2(frac.min.x * size.x, frac.min.y * size.y),
                            on_screen.min + egui::vec2(frac.max.x * size.x, frac.max.y * size.y),
                        );
                        if !dest.intersects(ui.clip_rect()) {
                            continue;
                        }
                        if let Some(texture) = doc.tiles.get(&old) {
                            paint_texture(ui, texture, dest);
                        }
                    }
                }
                for tile in area_px(ahead) {
                    let spec = spec_of(tile);
                    wanted.insert(spec);
                    if let Some(texture) = doc.tiles.get(&spec) {
                        let min = on_screen.min + egui::vec2(tile.x as f32, tile.y as f32) / ppp;
                        let size = egui::vec2(tile.w as f32, tile.h as f32) / ppp;
                        paint_texture(ui, texture, egui::Rect::from_min_size(min, size));
                    } else if !doc.pending.contains_key(&spec)
                        && doc.pending.len() < MAX_PENDING_TILES
                    {
                        let priority = if visible.contains(&tile) {
                            Priority::High
                        } else {
                            Priority::Normal
                        };
                        doc.pending.insert(spec, pdf.render(spec, priority));
                    }
                }
            }
            // The tool handles the pointer, then the hits and the selection are drawn over the
            // pages (the tiles are drawn already).
            // No tool acts in a presentation: a click turns the page.
            if !presenting {
                action = canvas::tool_layer(
                    tool,
                    doc,
                    ui,
                    &content_response,
                    &on_screen_pages,
                    &canvas::ToolSettings {
                        style,
                        note_color,
                        shape_style,
                        stamp: stamp.as_ref(),
                        locked,
                        commands: &commands,
                        snapshot_dpi,
                    },
                );
            }
            search::text_layer(doc, ui, &on_screen_pages, tool.uses_text(), pdf);
            // Review → Compare Documents (#124): the differences, in the views of both documents.
            if let Some(overlay) = &compare_overlay {
                overlay.paint(ui, &on_screen_pages);
            }
            if tool.follows_links() || link_borders {
                for p in &on_screen_pages {
                    links::want_links(doc, pdf, p.page);
                }
            }
            // View → Show Link Borders (#96).
            if link_borders {
                let stroke = egui::Stroke::new(1.0, egui::Color32::from_rgb(40, 110, 230));
                for p in &on_screen_pages {
                    for link in doc.links.on_page(p.page) {
                        let r = p.to_screen(&link.rect);
                        ui.painter()
                            .rect_stroke(r, 0.0, stroke, egui::StrokeKind::Inside);
                    }
                }
            }
            forms::layer(ui, doc, &on_screen_pages, &form_look);
            let listed = match &doc.pane.comments {
                crate::panes::CommentList::Loaded(listing)
                    if doc.edit.phase != crate::editing::Phase::Ready =>
                {
                    Some(listing)
                }
                _ => None,
            };
            canvas::tool_overlay(tool, ui, &on_screen_pages, &doc.edit, listed);
            // What Crop Pages would cut off (#104).
            if crop_open {
                self.crop_dlg.paint(ui, &on_screen_pages, doc);
            }
            // The text box being typed is edited in the focused view only (#114).
            if tool.edits_text_boxes() && focused {
                editor.show(ui, &mut doc.edit, &on_screen_pages, dark);
            }
            doc.view.view_centre =
                canvas::centre_of(&on_screen_pages, ui.clip_rect(), doc.view.current);
            shown_page = layout.most_visible(viewport.min.y, viewport.max.y);
            in_view = layout.visible(viewport.min.y, viewport.max.y);
        });
        ui.spacing_mut().scroll = scroll_style;
        doc.view.scroll = out.state.clamped_offset();
        doc.view.size = avail;
        doc.view.middle = layout.anchor_at(doc.view.scroll.y + avail.y / 2.0);
        if !presenting
            && let Some(bar) = scrolltrack::vertical_bar(
                outer,
                ui.clip_rect().max.x,
                out.inner_rect,
                out.content_size.y,
                doc.view.scroll.y,
                &scrolltrack::Metrics::of(&scroll_style),
            )
        {
            // The corner of the horizontal bar stays its own.
            let corner = if out.content_size.x > out.inner_rect.width() {
                scroll_style.bar_width + 2.0 * scroll_style.bar_outer_margin
            } else {
                0.0
            };
            let id = ui.scope_id().with(("document-track", doc.id, slot));
            // The place the button went down at (a drag of the handle or a click into the track),
            // for the record of a long move when it is released (#175).
            let pressed = ui.input(|i| i.pointer.primary_pressed());
            if pressed
                && ui
                    .input(|i| i.pointer.interact_pos())
                    .is_some_and(|p| bar.track.contains(p))
            {
                doc.view.bar_press = Some(doc.view.top);
            }
            if let Some(side) = scrolltrack::page_press(ui, id, &bar, corner)
                && doc.view.jump.is_none()
                && !doc.pages.is_empty()
            {
                // The same step as Next / Previous Page (`go_relative`).
                let from = doc.view.goto.unwrap_or(doc.view.current);
                let target =
                    view::step_spread(from, side.delta(), doc.pages.len(), two_pages, cover);
                // On the first / last page the rest of it: the start / the end of the document.
                doc.view.to_bottom = target == from && side == scrolltrack::Side::Below;
                doc.view.goto = Some(target);
                ui.ctx().request_repaint();
            }
        }
        // Where the top of the view is, for Back (#93).
        let top_page = layout.page_at(doc.view.scroll.y);
        if let Some(prect) = layout.page_rect(top_page) {
            // Negative in the gap above the page, so Back returns to exactly this offset; in a
            // turned view also the point at the top left (#113).
            let view = egui::Rect::from_min_size(doc.view.scroll.to_pos2(), avail);
            let mut top = view_place(top_page, doc.pages[top_page], turn, prect, view);
            let boxes = in_view
                .clone()
                .filter_map(|n| layout.page_rect(n).map(|r| (n, r)));
            if let Some((middle, prect)) = centre_page(boxes, view.center()) {
                let centre = view_place(middle, doc.pages[middle], turn, prect, view);
                (top.centre_page, top.centre) = (middle, centre.centre);
            }
            doc.view.top = top;
        }
        // The places reached by reading, a long move with the scroll bar and the arrival of a jump
        // (#175).
        {
            let released = ui.input(|i| i.pointer.primary_released());
            let sig = Some((
                (percent * 10.0).round() as i32,
                avail.x.round() as i32,
                avail.y.round() as i32,
                view_mode,
                turn,
            ));
            // Zoom, the size of the view, the view mode and Rotate View move the place seen
            // without the reader moving: no record.
            let rebased = doc.view.layout_sig != sig;
            doc.view.layout_sig = sig;
            let top = doc.view.top;
            let from_bar = if released {
                doc.view.bar_press.take()
            } else {
                None
            };
            let pages = &doc.pages;
            let height = |p: usize| pages.get(p).map_or(800.0, |s| s.height);
            let far =
                |a: &_, b: &_| crate::reading::distance_pages(a, b, height) >= crate::reading::FAR;
            let long_bar_move = from_bar.filter(|from| !presenting && !rebased && far(from, &top));
            if let Some(from) = long_bar_move {
                doc.record_jump_from(from);
            }
            if rebased || (doc.view.arriving && (jumped_to.is_some() || long_bar_move.is_some())) {
                doc.view.arriving = false;
                doc.view.settled.arrived(top);
            } else if !presenting {
                let pages = &doc.pages;
                let height = |p: usize| pages.get(p).map_or(800.0, |s| s.height);
                let far = |a: &_, b: &_| {
                    crate::reading::distance_pages(a, b, height) >= crate::reading::FAR
                };
                let seen = doc.view.settled.observe(ui.input(|i| i.time), top, far);
                if let Some(left) = seen.push {
                    doc.view.history.jumped(left);
                }
                if let Some(wait) = seen.wait {
                    ui.ctx()
                        .request_repaint_after(Duration::from_secs_f64(wait + 0.05));
                }
            }
        }
        if let Some(target) = jumped_to {
            // A restored place (Back / Forward) shows the page that fills the view, as after
            // scrolling; the page of a link, a bookmark ... stays the target (#167).
            if place.is_some_and(|p| p.restored) && view_mode.scrolls() {
                shown_page = view::page_after_jump(
                    &layout,
                    target,
                    true,
                    doc.view.scroll.y,
                    doc.view.scroll.y + avail.y,
                );
            } else {
                doc.view.sticky = Some((target, doc.view.scroll.y));
            }
        }
        if view_mode.scrolls() {
            match doc.view.sticky {
                Some((page, y)) if (doc.view.scroll.y - y).abs() < 1.0 => doc.view.current = page,
                _ => {
                    doc.view.sticky = None;
                    doc.view.current = shown_page;
                }
            }
        }
        if flip != 0 {
            // By a spread in Two Pages (from either page of it).
            let target = view::step_spread(
                doc.view.current,
                flip as isize,
                doc.pages.len(),
                two_pages,
                cover,
            );
            if target != doc.view.current {
                doc.view.to_bottom = flip < 0;
                doc.view.goto = Some(target);
            }
        }
        frame.wanted = wanted;
        frame.in_view = in_view;
        frame.action = action;
        frame
    }
}

/// Shows `area` at `offset` in this frame. egui compares the offset with the bounds of the **last**
/// frame: when the content has just grown (a larger zoom), an offset beyond the old end counts as
/// pulled over the edge and springs back, which ended many pages away (#180). So the spring is off
/// in the frame of a jump (the caller restores the scroll style); egui then clamps the offset to the
/// bounds of this frame.
fn jump_to(ui: &mut egui::Ui, area: egui::ScrollArea, offset: egui::Vec2) -> egui::ScrollArea {
    ui.spacing_mut().scroll.kinetic.rubber_band = false;
    area.scroll_offset(offset)
}

/// Writes `message` on a page that cannot be drawn, in the middle of its part in view.
fn paint_message(ui: &egui::Ui, page: egui::Rect, paper: egui::Color32, message: &str) {
    let seen = page.intersect(ui.clip_rect());
    if !seen.is_positive() {
        return;
    }
    let ink = if paper.intensity() > 0.5 {
        egui::Color32::from_rgb(150, 40, 20)
    } else {
        egui::Color32::from_rgb(255, 160, 130)
    };
    let font = egui::TextStyle::Body.resolve(ui.style());
    let width = (seen.width() - 24.0).max(40.0);
    let text = ui.painter().layout(message.to_owned(), font, ink, width);
    let at = seen.center() - text.size() / 2.0;
    ui.painter().with_clip_rect(seen).galley(at, text, ink);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::dark::Dark;

    /// The offset of a scroll area after the content changed its height in the frame of a jump, and
    /// some frames later.
    fn offsets_after_jump(heights: (f32, f32), from: f32, to: f32) -> (f32, f32) {
        let ctx = egui::Context::default();
        let mut offset = 0.0;
        let mut seen = Vec::new();
        for frame in 0..40 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                time: Some(f64::from(frame) / 60.0),
                ..Default::default()
            };
            let (height, jump) = match frame {
                0..=4 => (heights.0, None),
                5 => (heights.0, Some(from)),
                6..=9 => (heights.0, None),
                10 => (heights.1, Some(to)),
                _ => (heights.1, None),
            };
            let mut output = ctx.run_ui(input, |ui| {
                let style = ui.spacing().scroll;
                let mut area = egui::ScrollArea::both().auto_shrink([false, false]);
                if let Some(y) = jump {
                    area = jump_to(ui, area, egui::vec2(0.0, y));
                }
                let out = area.show_viewport(ui, |ui, _| {
                    ui.allocate_exact_size(egui::vec2(400.0, height), egui::Sense::click());
                });
                ui.spacing_mut().scroll = style;
                offset = out.state.clamped_offset().y;
            });
            output.textures_delta.clear();
            seen.push(offset);
        }
        (seen[10], seen[39])
    }

    /// A jump beyond the end of the content of the last frame arrives and stays: a larger zoom near
    /// the end of a long document (#180).
    #[test]
    fn a_jump_into_grown_content_does_not_spring_back() {
        assert_eq!(
            offsets_after_jump((100_000.0, 300_000.0), 95_000.0, 285_000.0),
            (285_000.0, 285_000.0)
        );
        // Smaller content: as before.
        assert_eq!(
            offsets_after_jump((300_000.0, 100_000.0), 285_000.0, 95_000.0),
            (95_000.0, 95_000.0)
        );
        // Beyond the new end: the end.
        let (_, end) = offsets_after_jump((100_000.0, 300_000.0), 95_000.0, 400_000.0);
        assert!((299_000.0..=300_000.0).contains(&end), "{end}");
    }

    fn spec(page: usize) -> RenderSpec {
        let size = PageSize {
            width: 100.0,
            height: 200.0,
        };
        previews::spec(1, page, size, Dark::Off, 0)
    }

    #[test]
    fn a_tile_wanted_by_either_view_is_kept() {
        let first = ViewFrame {
            wanted: [spec(0), spec(1)].into(),
            in_view: 0..2,
            action: None,
        };
        let second = ViewFrame {
            wanted: [spec(1), spec(40)].into(),
            in_view: 40..41,
            action: Some(tools::ToolAction::SnapshotSave),
        };
        let done = merge_frames(vec![first, second]);
        // The tile of the second view only survives the cancelling of the first.
        assert_eq!(done.wanted, [spec(0), spec(1), spec(40)].into());
        assert_eq!(done.in_view, vec![0..2, 40..41]);
        assert!(matches!(done.action, Some(tools::ToolAction::SnapshotSave)));
        assert!(merge_frames(Vec::new()).wanted.is_empty());
    }
}
