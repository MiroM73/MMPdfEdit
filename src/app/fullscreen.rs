//! Full screen and presentation (#116). The window goes to the whole screen and `App::ui` simply
//! does not show the ribbon, the tabs, the bars and the panes while `App::full_screen` is set, so
//! no setting is touched and leaving brings back exactly the layout that was there. Moving the
//! mouse shows a thin toolbar (the commands of the registry). A presentation is a full screen
//! that shows the active document one page at a time, fitted to the screen, on black: the
//! accessors `view_mode()` / `zoom_mode()` answer `Single` / `FitPage` meanwhile, so the mode and
//! the zoom of the tab and the settings stay as they were. Its keys, the black / white screen and
//! the timer that turns the pages are in `presentation.rs`; the execution state that keeps the
//! screen awake in `power.rs`.

use crate::app::*;
use crate::presentation::{self as pres, PAction, PKey, Screen, Wheel, WheelUnit};

/// The state of a full screen / presentation; `App::full_screen` is `None` outside of both.
pub(in crate::app) struct FullScreen {
    /// The page is shown on black, one at a time (F5).
    presentation: bool,
    /// The presentation was started from the plain full screen: F5 returns to it.
    was_plain: bool,
    /// The last mouse move (the toolbar and the cursor hide when it is long ago).
    last_move: Instant,
    last_pos: Option<egui::Pos2>,
    /// B / W: a black or a white screen instead of the page.
    screen: Screen,
    /// When the page turns by itself next (`Config::presentation_advance_secs`).
    due: Option<Instant>,
    /// The raw wheel events not turned into a page yet.
    wheel: Wheel,
    /// The document shown, to bring a tab switched to in view.
    shown: Option<DocId>,
    /// The toolbar of the last frame (the pointer on it keeps it shown).
    bar: Option<egui::Rect>,
    /// A popup, a text field or a window inside the main window had Esc at the start of the
    /// frame: it is theirs, not ours.
    esc_taken: bool,
    /// Keeps the screen and the computer awake; only in a presentation.
    _awake: Option<crate::power::AwakeGuard>,
}

impl FullScreen {
    fn new(presentation: bool, was_plain: bool, secs: u32) -> Self {
        let now = Instant::now();
        Self {
            presentation,
            was_plain,
            last_move: now,
            last_pos: None,
            screen: Screen::Page,
            due: if presentation {
                pres::advance_due(secs, now)
            } else {
                None
            },
            wheel: Wheel::default(),
            shown: None,
            bar: None,
            esc_taken: false,
            _awake: presentation.then(crate::power::AwakeGuard::new),
        }
    }
}

/// The keys of the presentation as egui keys.
fn egui_key(key: PKey) -> egui::Key {
    match key {
        PKey::Right => egui::Key::ArrowRight,
        PKey::Down => egui::Key::ArrowDown,
        PKey::PageDown => egui::Key::PageDown,
        PKey::Space | PKey::ShiftSpace => egui::Key::Space,
        PKey::Enter => egui::Key::Enter,
        PKey::N => egui::Key::N,
        PKey::Left => egui::Key::ArrowLeft,
        PKey::Up => egui::Key::ArrowUp,
        PKey::PageUp => egui::Key::PageUp,
        PKey::Backspace => egui::Key::Backspace,
        PKey::P => egui::Key::P,
        PKey::Home => egui::Key::Home,
        PKey::End => egui::Key::End,
        PKey::B => egui::Key::B,
        PKey::W => egui::Key::W,
    }
}

impl App {
    /// A presentation is running (the view is one page, fitted, whatever the tab says).
    pub(in crate::app) fn presenting(&self) -> bool {
        self.win
            .full_screen
            .as_ref()
            .is_some_and(|f| f.presentation)
    }

    /// The frame of the central panel: black around the page of a presentation, with no margin.
    pub(in crate::app) fn central_frame(&self, ui: &egui::Ui) -> egui::Frame {
        let frame = egui::Frame::central_panel(ui.style());
        if self.presenting() {
            frame.fill(egui::Color32::BLACK).inner_margin(0)
        } else {
            frame
        }
    }

    /// View → Full Screen (F11).
    pub(in crate::app) fn toggle_full_screen(&mut self, ctx: &egui::Context) {
        if self.win.full_screen.is_some() {
            self.leave_full_screen(ctx);
        } else {
            self.enter_full_screen(ctx, false);
        }
    }

    /// View → Presentation (F5): from the normal window or from the full screen; in a
    /// presentation started from the full screen it goes back to it, else it leaves.
    pub(in crate::app) fn toggle_presentation(&mut self, ctx: &egui::Context) {
        let secs = self.cfg.presentation_advance_secs;
        match &self.win.full_screen {
            None => self.enter_full_screen(ctx, true),
            Some(f) if f.presentation => {
                if f.was_plain {
                    self.win.full_screen = Some(FullScreen::new(false, false, secs));
                    self.show_current_page();
                } else {
                    self.leave_full_screen(ctx);
                }
            }
            Some(_) => {
                self.win.full_screen = Some(FullScreen::new(true, true, secs));
                self.show_current_page();
            }
        }
    }

    fn enter_full_screen(&mut self, ctx: &egui::Context, presentation: bool) {
        let command = egui::ViewportCommand::Fullscreen(true);
        ctx.send_viewport_cmd_to(self.win.id.viewport(), command);
        self.win.ribbon_popup = None;
        self.win.full_screen = Some(FullScreen::new(
            presentation,
            false,
            self.cfg.presentation_advance_secs,
        ));
        self.show_current_page();
    }

    /// Back to the window as it was: winit remembers whether it was maximised.
    fn leave_full_screen(&mut self, ctx: &egui::Context) {
        if self.win.full_screen.take().is_some() {
            let command = egui::ViewportCommand::Fullscreen(false);
            ctx.send_viewport_cmd_to(self.win.id.viewport(), command);
            self.show_current_page();
        }
    }

    /// The view mode changes under the document (presentation on / off): stay on the page shown.
    fn show_current_page(&mut self) {
        if let Some(doc) = self.doc_mut() {
            doc.view.goto = Some(doc.view.current);
        }
    }

    /// The start of the frame: the keys of a presentation (consumed, so the commands and the
    /// viewer do not act on them too), the click, the wheel and the mouse move. Before
    /// `handle_shortcuts`.
    pub(in crate::app) fn presentation_keys(&mut self, ctx: &egui::Context) {
        native_window::set_esc_closes_windows(ctx, self.presenting());
        native_window::claim_embedded_esc(ctx, self.shortcuts_dlg.capturing());
        if self.win.full_screen.is_none() {
            return;
        }
        let typing = ctx.text_edit_focused();
        let popup = egui::Popup::is_any_open(ctx);
        let capturing = self.shortcuts_dlg.capturing();
        let now = Instant::now();
        // A tool window or a dialog inside the main window (`separate_windows` off) owns the keys
        // (#164): typing in it, Space on its buttons, Esc closing it. The loupe has no keyboard
        // input, so it does not stop the pages turning, but Esc closes it too.
        let loupe = egui::LayerId::new(egui::Order::Middle, egui::Id::unique("loupe"));
        let (shielded, window_esc) = ctx.memory(|m| {
            let layers = m.areas().visible_layer_ids();
            let shield = |ignored: &[egui::LayerId]| {
                pres::windows_shield_keys(layers.iter().map(|l| (l.order, *l)), ignored)
            };
            (shield(&[loupe]), shield(&[]))
        });
        let (pos, clicked, back_clicked, wheel) = ctx.input(|i| {
            // The raw events, not the smoothed scroll (#164): it comes late and in pieces, so
            // the first notch did not reach a page. Ctrl + wheel is the zoom, not ours.
            let wheel: Vec<(WheelUnit, f32)> = i
                .events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::MouseWheel {
                        unit,
                        delta,
                        modifiers,
                        ..
                    } if !modifiers.command => Some((
                        match unit {
                            egui::MouseWheelUnit::Point => WheelUnit::Point,
                            egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => {
                                WheelUnit::Line
                            }
                        },
                        delta.y,
                    )),
                    _ => None,
                })
                .collect();
            (
                i.pointer.latest_pos(),
                i.pointer.primary_clicked(),
                i.pointer.secondary_clicked(),
                wheel,
            )
        });
        // On the page, not on the toolbar, a window or a menu.
        let on_page = pos.is_some_and(|p| {
            ctx.layer_id_at(p)
                .is_none_or(|l| l.order == egui::Order::Background)
        });
        let Some(fs) = self.win.full_screen.as_mut() else {
            return;
        };
        fs.esc_taken = typing || popup || (fs.presentation && window_esc);
        if pos != fs.last_pos {
            fs.last_pos = pos;
            fs.last_move = now;
        }
        if !fs.presentation || typing || popup || capturing {
            return;
        }
        // A presentation does not edit: Esc leaves at once and Delete does nothing, before the
        // comment and text box handlers (which run later in the frame) can take them for a
        // selected comment – found in the UI check, Esc only dropped the selection.
        let (esc, _delete) = ctx.input_mut(|i| {
            let none = egui::Modifiers::NONE;
            (
                !window_esc && i.consume_key(none, egui::Key::Escape),
                !shielded && i.consume_key(none, egui::Key::Delete),
            )
        });
        if esc {
            self.leave_full_screen(ctx);
            return;
        }
        let mut actions: Vec<PAction> = Vec::new();
        ctx.input_mut(|i| {
            for key in pres::ALL_KEYS {
                if shielded {
                    break;
                }
                let shift_space = key == PKey::ShiftSpace;
                let m = i.modifiers;
                let free = !m.alt && !m.command && !m.ctrl;
                // Shift + Space is its own key; Shift with the others does not matter.
                let fits = free && (m.shift == shift_space || (m.shift && key != PKey::Space));
                if !fits {
                    continue;
                }
                let Some(action) = pres::action_of(key, true) else {
                    continue;
                };
                let modifiers = if shift_space {
                    egui::Modifiers::SHIFT
                } else {
                    egui::Modifiers::NONE
                };
                if i.consume_key(modifiers, egui_key(key)) {
                    actions.push(action);
                }
            }
        });
        if on_page {
            if clicked {
                actions.push(PAction::Next);
                fs.last_move = now;
            }
            if back_clicked {
                actions.push(PAction::Prev);
            }
            for (unit, delta) in wheel {
                let turns = fs.wheel.feed(unit, delta);
                let action = if turns > 0 {
                    PAction::Next
                } else {
                    PAction::Prev
                };
                for _ in 0..turns.unsigned_abs() {
                    actions.push(action);
                }
            }
        }
        for action in actions {
            self.presentation_action(action);
        }
    }

    fn presentation_action(&mut self, action: PAction) {
        if let Some(fs) = self.win.full_screen.as_mut() {
            fs.screen = fs.screen.after(action);
            fs.due = pres::advance_due(self.cfg.presentation_advance_secs, Instant::now());
        }
        match action {
            PAction::Next => self.go_relative(1),
            PAction::Prev => self.go_relative(-1),
            PAction::First => self.go_to_page(0),
            PAction::Last => self.go_to_page(usize::MAX),
            PAction::ToggleBlack | PAction::ToggleWhite => {}
        }
    }

    /// After the central panel: the thin toolbar, the black / white screen, the page timer and
    /// the repaints that hide the toolbar and the cursor.
    pub(in crate::app) fn full_screen_frame(&mut self, ctx: &egui::Context) {
        if self.win.full_screen.is_none() {
            return;
        }
        // The last document of the window was closed: nothing to show on the whole screen.
        if self.win.active.is_none() {
            self.leave_full_screen(ctx);
            return;
        }
        let now = Instant::now();
        let active_doc = self.doc().map(|d| d.id);
        let (page, count) = self.doc().map_or((0, 0), |d| {
            (d.view.goto.unwrap_or(d.view.current), d.pages.len())
        });
        let secs = self.cfg.presentation_advance_secs;
        let mut turn = false;
        let mut jump_here = false;
        let mut wake: Option<Duration> = None;
        if let Some(fs) = self.win.full_screen.as_mut() {
            if fs.shown != active_doc {
                // Another tab: bring its page into the view of the presentation.
                fs.shown = active_doc;
                jump_here = true;
            }
            if fs.presentation {
                match pres::advance_tick(fs.due, now, page, count) {
                    Some(true) => {
                        turn = true;
                        fs.due = pres::advance_due(secs, now);
                    }
                    Some(false) => fs.due = None,
                    None => {}
                }
                if let Some(due) = fs.due {
                    wake = Some(due.saturating_duration_since(now));
                }
            }
        }
        if jump_here {
            self.show_current_page();
        }
        if turn {
            self.go_relative(1);
        }
        self.blank_screen(ctx);
        self.thin_toolbar(ctx, now, &mut wake);
        if let Some(after) = wake {
            ctx.request_repaint_after(after);
        }
    }

    /// B / W: the whole window black or white.
    fn blank_screen(&self, ctx: &egui::Context) {
        let Some(fs) = self.win.full_screen.as_ref() else {
            return;
        };
        let color = match fs.screen {
            Screen::Page => return,
            Screen::Black => egui::Color32::BLACK,
            Screen::White => egui::Color32::WHITE,
        };
        let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("blank_screen"));
        ctx.layer_painter(layer)
            .rect_filled(ctx.content_rect(), 0.0, color);
    }

    /// The thin toolbar at the top: shown after a mouse move and while the pointer is on it.
    fn thin_toolbar(&mut self, ctx: &egui::Context, now: Instant, wake: &mut Option<Duration>) {
        let Some(fs) = self.win.full_screen.as_ref() else {
            return;
        };
        let since = now.saturating_duration_since(fs.last_move);
        let on_bar = fs
            .bar
            .zip(ctx.input(|i| i.pointer.hover_pos()))
            .is_some_and(|(bar, pos)| bar.contains(pos));
        if !pres::toolbar_visible(since, on_bar) {
            if let Some(fs) = self.win.full_screen.as_mut() {
                fs.bar = None;
            }
            return;
        }
        if !on_bar && let Some(left) = pres::hide_in(since) {
            *wake = Some(wake.map_or(left, |w| w.min(left)));
        }
        let state = self.command_state();
        let presenting = fs.presentation;
        let (page, count) = self
            .doc()
            .map_or((0, 0), |d| (d.view.current, d.pages.len()));
        let screen = ctx.content_rect();
        let mut chosen: Option<Action> = None;
        let area = egui::Area::new(egui::Id::unique("full_screen_bar"))
            .order(egui::Order::Foreground)
            // In the middle of the top edge, as wide as its content (as in PDF-XChange).
            .pivot(egui::Align2::CENTER_TOP)
            .fixed_pos(egui::pos2(screen.center().x, screen.min.y))
            .show(ctx, |ui| {
                let fill = ui.visuals().panel_fill.gamma_multiply(0.92);
                egui::Frame::new()
                    .fill(fill)
                    .inner_margin(egui::Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let mut button = |ui: &mut egui::Ui, action: Action| {
                                if bar_button(ui, &state, action) {
                                    chosen = Some(action);
                                }
                            };
                            button(ui, Action::FirstPage);
                            button(ui, Action::PrevPage);
                            if count > 0 {
                                ui.label(format!("{} / {}", page + 1, count));
                            }
                            button(ui, Action::NextPage);
                            button(ui, Action::LastPage);
                            if !presenting {
                                ui.separator();
                                button(ui, Action::FitPage);
                                button(ui, Action::FitWidth);
                            }
                            ui.separator();
                            button(ui, Action::Presentation);
                            let exit = t!("fullscreen.exit");
                            if ui
                                .button(exit)
                                .on_hover_text(shortcut_tip(ui, Action::ToggleFullScreen))
                                .clicked()
                            {
                                chosen = Some(Action::ToggleFullScreen);
                            }
                            ui.weak(t!("fullscreen.esc_hint"));
                        });
                    });
            });
        if let Some(fs) = self.win.full_screen.as_mut() {
            fs.bar = Some(area.response.rect);
        }
        if let Some(action) = chosen {
            self.run_action(ctx, action);
        }
    }

    /// End of the frame: Esc leaves, unless somebody used it (a menu, a text field, a dialog
    /// consumed it, or had it at the start of the frame); the cursor of a presentation hides.
    pub(in crate::app) fn full_screen_end(&mut self, ctx: &egui::Context) {
        let Some(fs) = self.win.full_screen.as_ref() else {
            return;
        };
        let taken = fs.esc_taken;
        let hide_cursor = fs.presentation
            && pres::hide_in(Instant::now().saturating_duration_since(fs.last_move)).is_none()
            && !fs.bar.is_some_and(|bar| {
                ctx.input(|i| i.pointer.hover_pos())
                    .is_some_and(|p| bar.contains(p))
            });
        let esc = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        if esc && !taken {
            self.leave_full_screen(ctx);
        } else if hide_cursor {
            // A custom cursor image (the Hand tool) would win over the icon.
            ctx.set_cursor_image(None);
            ctx.set_cursor_icon(egui::CursorIcon::None);
        }
    }
}

/// The label of a command with its shortcut, for a tooltip.
fn shortcut_tip(ui: &egui::Ui, action: Action) -> String {
    let Some(c) = commands::COMMANDS.iter().find(|c| c.action == action) else {
        return String::new();
    };
    match crate::shortcuts::of(c) {
        Some(s) => format!(
            "{} ({})",
            t!(c.label),
            crate::shortcuts::shown(ui.ctx(), &s)
        ),
        None => t!(c.label),
    }
}

/// An icon button of the thin toolbar for a command of the registry: its label, shortcut, enabled
/// and checked state are the registry's. `true` when clicked.
fn bar_button(ui: &mut egui::Ui, state: &CommandState, action: Action) -> bool {
    let Some(c) = commands::COMMANDS.iter().find(|c| c.action == action) else {
        return false;
    };
    let enabled = c.is_enabled(state);
    let tint = if enabled {
        ui.visuals().text_color()
    } else {
        ui.visuals().weak_text_color().gamma_multiply(0.6)
    };
    let Some(img) = crate::icons::image(c.icon, 16.0, tint) else {
        return false;
    };
    let button = egui::Button::image(img).selected(c.checked.is_some_and(|f| f(state)));
    ui.add_enabled(enabled, button)
        .on_hover_text(shortcut_tip(ui, action))
        .clicked()
}
