//! The central panel: the pages of the open document in a scroll area.
//!
//! Only the tiles that touch the visible part (plus a margin for scrolling ahead) are asked for;
//! requests that are no longer wanted are cancelled, rendered tiles are cached as textures with a
//! memory limit. The whole document is never rendered.

use std::collections::HashSet;

use crate::app::document::MAX_PENDING_TILES;
use crate::app::rotateview::{paint_turned, view_place};
use crate::app::*;
use crate::pageview::{PageTransform, turned_sizes};
use crate::panes::PaneState;
use crate::pdf::service::Priority;
use crate::pdf::{PageSize, RenderSpec, Tile};
use crate::previews;
use crate::tools;
use crate::view::{self, Layout, PAGE_GAP, ZOOM_MAX, ZOOM_MIN, ZoomMode};

/// How far an arrow key scrolls (points) and how much pushing against the end of a page in single
/// page mode turns it.
const KEY_STEP: f32 = 60.0;
const TURN_PUSH: f32 = 40.0;

impl App {
    /// What the central panel shows while the active tab has no document: nothing open, the file
    /// is being opened, or it failed (with a button to try again).
    fn no_document_view(&mut self, ui: &mut egui::Ui) {
        let Some(tab) = self.tabs.get(self.active) else {
            ui.centered_and_justified(|ui| {
                ui.weak(t!("viewer.empty"));
            });
            return;
        };
        let mut reopen = false;
        let name = tab.name();
        if tab.opening.is_none() && tab.password.is_some() {
            self.password_form(ui);
            return;
        }
        let tab = &self.tabs[self.active];
        match (&tab.error, tab.opening) {
            (Some(error), _) => {
                ui.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() * 0.35);
                    ui.colored_label(ui.visuals().warn_fg_color, error);
                    ui.add_space(8.0);
                    reopen = ui.button(t!("tab.reopen")).clicked();
                });
            }
            _ => {
                ui.centered_and_justified(|ui| {
                    ui.weak(t!("tab.opening", file = name));
                });
            }
        }
        if reopen {
            self.start_opening(self.active);
        }
    }

    /// The form of a document that needs a password; Enter or the button sends it.
    fn password_form(&mut self, ui: &mut egui::Ui) {
        let index = self.active;
        let name = self.tabs[index].name();
        let Some(prompt) = self.tabs[index].password.as_mut() else {
            return;
        };
        let mut send = false;
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.3);
            ui.label(t!("password.prompt", file = name));
            ui.add_space(8.0);
            if prompt.wrong {
                ui.colored_label(ui.visuals().warn_fg_color, t!("password.wrong"));
                ui.add_space(4.0);
            }
            let edit = ui.add(
                egui::TextEdit::singleline(&mut prompt.input)
                    .password(true)
                    .hint_text(t!("password.label"))
                    .desired_width(240.0),
            );
            if std::mem::take(&mut prompt.focus) {
                edit.request_focus();
            }
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.add_space(8.0);
            let button = ui.add_enabled(
                !prompt.input.is_empty(),
                egui::Button::new(t!("password.open")),
            );
            send = button.clicked() || (enter && !prompt.input.is_empty());
            if enter && !send {
                edit.request_focus();
            }
        });
        if send {
            let password = self.tabs[index].take_password();
            self.start_opening_with(index, password);
        }
    }

    pub(in crate::app) fn central_panel(&mut self, ui: &mut egui::Ui) {
        if self.doc().is_none() {
            self.no_document_view(ui);
            return;
        }
        self.want_form_fields();
        let avail = ui.available_size();
        let ppp = ui.ctx().pixels_per_point();

        // Ctrl + mouse wheel (and the pinch gesture) zoom the document.
        let zoom_delta = ui.input(|i| i.zoom_delta());
        if zoom_delta != 1.0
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
        let two_pages = view_mode.two_pages();
        let turn = self.view_turn();
        let Some(doc) = self.tabs.get_mut(self.active).and_then(|t| t.doc.as_mut()) else {
            return;
        };
        // Rotate View (#113): the zoom, the layout and the renders work with the pages as they are
        // seen; `doc.pages` (upright) only with the page <-> screen transform and the previews.
        let sizes = turned_sizes(&doc.pages, turn);
        let percent =
            view::effective_percent(zoom_mode, &sizes, view_mode, doc.view.current, cover, avail);

        // A requested page change, resolved here because the layout is known now.
        let new_layout =
            |current| Layout::new(&sizes, view_mode, current, cover, percent, ppp, avail.x);
        let mut layout = new_layout(doc.view.current);
        // The transform of a page in the coordinates of the scrolled content.
        let placed = |size: PageSize, prect: egui::Rect| {
            let scale = prect.width() / turn.turned(size).width.max(1.0);
            PageTransform::new(size, turn, scale, prect.min)
        };
        // A hit to show: its page and position are known once the text of the page is here.
        let reveal = doc.take_reveal().or_else(|| doc.view.goto_point.take());
        // A link or Back / Forward: a point at the top left of the view (#93).
        let place = if reveal.is_none() {
            doc.view.goto_place.take()
        } else {
            None
        };
        if let Some((page, _, _)) = reveal {
            doc.view.goto = Some(page);
        } else if let Some(p) = place {
            doc.view.goto = Some(p.page.min(doc.pages.len().saturating_sub(1)));
        } else if let Some(r) = doc.reveal {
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
                let x = x.map_or(doc.view.scroll.x, |x| x.max(0.0));
                let y = y.unwrap_or(prect.min.y - PAGE_GAP);
                doc.view.jump = Some(egui::vec2(x, y.max(0.0)));
            }
        } else if doc.view.percent > 0.0 && (doc.view.percent - percent).abs() > 0.01 {
            // Zoom changed: keep the point in the middle of the view in the middle.
            let ratio = egui::vec2(
                (doc.view.scroll.x + avail.x / 2.0) / doc.view.content.x.max(1.0),
                (doc.view.scroll.y + avail.y / 2.0) / doc.view.content.y.max(1.0),
            );
            doc.view.jump = Some(egui::vec2(
                (ratio.x * layout.content.x - avail.x / 2.0).max(0.0),
                (ratio.y * layout.content.y - avail.y / 2.0).max(0.0),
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
            if !typing {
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
            .id_salt(("document", doc.id));
        if let Some(offset) = doc.view.jump.take() {
            area = area.scroll_offset(offset);
        }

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
            font: self.cfg.type_font.clone(),
            paper,
            // The fields work with the Hand tool and with Select Text, like in PDF-XChange (#75).
            enabled: (tool.drag_scrolls() || tool.id() == "select_text") && !locked,
        };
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
            if tool.edits_text_boxes() {
                editor.show(ui, &mut doc.edit, &on_screen_pages, dark);
            }
            doc.view.view_centre =
                canvas::centre_of(&on_screen_pages, ui.clip_rect(), doc.view.current);
            shown_page = layout.most_visible(viewport.min.y, viewport.max.y);
            in_view = layout.visible(viewport.min.y, viewport.max.y);
        });
        doc.view.scroll = out.state.clamped_offset();
        // Where the top of the view is, for Back (#93).
        let top_page = layout.page_at(doc.view.scroll.y);
        if let Some(prect) = layout.page_rect(top_page) {
            // Negative in the gap above the page, so Back returns to exactly this offset; in a
            // turned view also the point at the top left (#113).
            let view = egui::Rect::from_min_size(doc.view.scroll.to_pos2(), avail);
            doc.view.top = view_place(top_page, doc.pages[top_page], turn, prect, view);
        }
        if let Some(target) = jumped_to {
            doc.view.sticky = Some((target, doc.view.scroll.y));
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
        // What is no longer in view is not rendered any more.
        doc.pending.retain(|spec, token| {
            let keep = wanted.contains(spec);
            if !keep {
                token.cancel();
            }
            keep
        });
        // With no tile waiting, prepare the previews of the pages around the view.
        let around = previews::order(in_view, doc.pages.len());
        doc.previews.cancel_unwanted(&around, dark);
        if doc.pending.is_empty() {
            let (id, pages, pane) = (doc.id, &doc.pages, &doc.pane);
            let revisions = &doc.revisions;
            let revision = |page| revisions.get(&page).copied().unwrap_or(0);
            let next = doc.previews.next(
                &around,
                |page| previews::spec(id, page, pages[page], dark, revision(page)),
                // A thumbnail from before a change does not count.
                |page| thumbnail_of(pane, page, dark).is_some_and(|s| s.revision == revision(page)),
            );
            if let Some(spec) = next {
                doc.previews.asked(spec, pdf.thumbnail(spec));
            }
        }
        match action {
            Some(tools::ToolAction::Copy) => self.start_copy(ui.ctx()),
            Some(tools::ToolAction::Clip(key, op)) => self.clip_op(ui.ctx(), key, op),
            Some(tools::ToolAction::PasteAt(at)) => self.paste_clip(Some(at)),
            Some(tools::ToolAction::SaveAttachment(key)) => self.save_attachment(ui.ctx(), key),
            Some(tools::ToolAction::OpenAttachment(key)) => self.open_attachment(ui.ctx(), key),
            Some(tools::ToolAction::Mark(kind)) => self.start_mark(kind),
            Some(tools::ToolAction::EditComment(key)) => self.edit_comment(key),
            Some(tools::ToolAction::PickListed(at)) => self.pick_listed(at),
            Some(tools::ToolAction::Command(command)) => self.run_action(ui.ctx(), command),
            Some(tools::ToolAction::FollowLink(at)) => self.follow_link(at),
            Some(tools::ToolAction::CropDrawn { page, rect }) => self.crop_drawn(page, rect),
            Some(tools::ToolAction::LinkWindow { key, page, rect }) => {
                self.open_link_window(key, page, rect)
            }
            Some(tools::ToolAction::SnapshotDrawn { page, rect }) => {
                self.snapshot_drawn(ui.ctx(), page, rect)
            }
            Some(tools::ToolAction::SnapshotDpi(dpi)) => self.set_snapshot_dpi(dpi),
            Some(tools::ToolAction::SnapshotSave) => self.save_snapshot(),
            Some(tools::ToolAction::ZoomToRect { page, rect }) => self.zoom_to_rect(page, rect),
            Some(tools::ToolAction::ZoomStep { at, up }) => self.zoom_step_at(ui.ctx(), at, up),
            None => {}
        }
        // A turned view (#113) types no text: what began now is dropped, with a word why.
        self.upright_typing_only();
    }
}

/// The thumbnail the pane has of a page, usable as its preview. The thumbnails show the paper as
/// it is, so not with night reading.
fn thumbnail_of(pane: &PaneState, page: usize, dark: Dark) -> Option<RenderSpec> {
    if dark.is_on() {
        return None;
    }
    pane.thumbs
        .keys()
        .filter(|s| s.page == page && s.width == pane.thumb_width_px)
        .max_by_key(|s| s.revision)
        .copied()
}

fn paint_texture(ui: &egui::Ui, texture: &egui::TextureHandle, dest: egui::Rect) {
    let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    ui.painter()
        .image(texture.id(), dest, uv, egui::Color32::WHITE);
}
