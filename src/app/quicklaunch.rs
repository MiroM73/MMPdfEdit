//! Quick Launch (#209): the search box for commands after the buttons of the quick access
//! toolbar, and the list of what it finds. The search itself is `quicksearch.rs`.
//!
//! The box only needs its own state and the command state, not the `App`: the command to run is
//! returned to the ribbon like a click on a toolbar button. [`QuickLaunch::keys`] has to run
//! before anything else reads the keys of a frame, [`QuickLaunch::show`] draws.

use std::ops::Range;

use crate::app::*;
use crate::commands::{COMMANDS, Command, Tab};
use crate::quicksearch::{self, Entry, Folded, Hit};
use crate::shortcuts::Effective;
use eframe::egui::text::{LayoutJob, TextFormat};

/// Width of the text field and the narrowest one that is still drawn in the row (points).
const TEXT: f32 = 220.0;
const MIN_TEXT: f32 = 130.0;
/// Width of the magnifier and of the clear button.
const SIDE: f32 = 20.0;
/// Width of the list and of the icon column of a row, size of the icon.
const LIST: f32 = 460.0;
const COLUMN: f32 = 28.0;
const ICON: f32 = 16.0;
/// The space around the texts of a row.
const PAD: egui::Vec2 = egui::vec2(6.0, 4.0);
/// The list opens from this many characters.
const MIN_QUERY: usize = 2;

fn box_id(ctx: &egui::Context) -> egui::Id {
    window_state::window_id(ctx, "quick_launch_box")
}

/// The commands in the order of the ribbon: by tab, within a tab by group.
fn ribbon_order() -> Vec<&'static Command> {
    let mut all = Vec::with_capacity(COMMANDS.len());
    for tab in Tab::ALL {
        let of_tab: Vec<&'static Command> = COMMANDS.iter().filter(|c| c.tab == tab).collect();
        let mut groups: Vec<&str> = Vec::new();
        for c in &of_tab {
            if !groups.contains(&c.group) {
                groups.push(c.group);
            }
        }
        for group in groups {
            all.extend(of_tab.iter().filter(|c| c.group == group));
        }
    }
    all
}

/// The texts of the commands, built anew when the language or the shortcuts change.
struct Index {
    language: u64,
    shortcuts: Arc<Effective>,
    commands: Vec<&'static Command>,
    entries: Vec<Entry>,
}

impl Index {
    fn new(ctx: &egui::Context, language: u64, shortcuts: Arc<Effective>) -> Self {
        let commands = ribbon_order();
        let entries = commands
            .iter()
            .map(|c| Entry {
                tab: Folded::new(t!(c.tab.label())),
                name: Folded::new(t!(c.label)),
                shortcut: Folded::new(
                    shortcuts
                        .get(c)
                        .map(|(s, _)| crate::shortcuts::shown(ctx, &s))
                        .unwrap_or_default(),
                ),
                description: Folded::new(crate::i18n::tr(&format!("desc.{}", c.id))),
            })
            .collect();
        Self {
            language,
            shortcuts,
            commands,
            entries,
        }
    }
}

#[derive(Default)]
pub(in crate::app) struct QuickLaunch {
    text: String,
    /// The list is wanted (it shows from [`MIN_QUERY`] characters).
    open: bool,
    /// The box takes the focus when it is drawn.
    focus: bool,
    /// The box had the focus when it was last drawn.
    focused: bool,
    /// The box of a row too narrow for it is opened below the magnifier.
    compact: bool,
    /// The selected row and what the keys of this frame asked for.
    selected: usize,
    moves: isize,
    enter: bool,
    /// The selected row has to be brought into view.
    scroll: bool,
    /// Rows the list shows at once.
    page: usize,
    list_rect: Option<egui::Rect>,
    index: Option<Index>,
    /// The result of `query`; `None` after the index was built.
    query: Option<String>,
    hits: Vec<Hit>,
}

impl QuickLaunch {
    /// The command Quick Launch: the focus goes to the box.
    pub(in crate::app) fn activate(&mut self) {
        self.focus = true;
        self.open = true;
    }

    fn close(&mut self) {
        self.open = false;
        self.focus = false;
        self.focused = false;
        self.compact = false;
        self.list_rect = None;
        self.moves = 0;
        self.enter = false;
    }

    /// Empties the box and gives the keyboard back to the document.
    fn leave(&mut self, ctx: &egui::Context) {
        self.close();
        self.text.clear();
        self.selected = 0;
        let id = box_id(ctx);
        ctx.memory_mut(|m| m.surrender_focus(id));
    }

    /// Takes the keys of the box out of the frame before the handlers of the page and the windows
    /// see them. `full_screen`: the toolbar is not drawn, nothing of the box may stay.
    pub(in crate::app) fn keys(&mut self, ctx: &egui::Context, full_screen: bool) {
        self.moves = 0;
        self.enter = false;
        if full_screen {
            if self.focused || self.focus || self.open {
                self.leave(ctx);
            }
            return;
        }
        // On Esc egui has already taken the focus off the box, so nobody having it counts too.
        let id = box_id(ctx);
        let ours = self.focused && ctx.memory(|m| m.focused().is_none_or(|f| f == id));
        if !ours {
            return;
        }
        let none = egui::Modifiers::NONE;
        if ctx.input_mut(|i| i.consume_key(none, egui::Key::Escape)) {
            self.leave(ctx);
            return;
        }
        self.enter = ctx.input_mut(|i| i.consume_key(none, egui::Key::Enter));
        let list = self.list_rect.is_some();
        if !list {
            return;
        }
        let page = self.page.max(1) as isize;
        ctx.input_mut(|i| {
            for (key, step) in [
                (egui::Key::ArrowUp, -1),
                (egui::Key::ArrowDown, 1),
                (egui::Key::PageUp, -page),
                (egui::Key::PageDown, page),
            ] {
                self.moves += step * i.count_and_consume_key(none, key) as isize;
            }
        });
    }

    /// The box after the buttons of the toolbar, and its list; returns the command to run.
    pub(in crate::app) fn show(
        &mut self,
        ui: &mut egui::Ui,
        state: &commands::CommandState,
    ) -> Option<Action> {
        let ctx = ui.ctx().clone();
        let z = uizoom::factor(&ctx);
        let language = crate::i18n::generation();
        let shortcuts = crate::shortcuts::current();
        if self
            .index
            .as_ref()
            .is_none_or(|i| i.language != language || !Arc::ptr_eq(&i.shortcuts, &shortcuts))
        {
            self.index = Some(Index::new(&ctx, language, shortcuts));
            self.query = None;
        }
        ui.add_space(8.0 * z);
        let free = ui.available_width();
        let sides = 2.0 * (SIDE * z + ui.spacing().item_spacing.x) + 2.0 * PAD.x * z;
        let narrow = free < MIN_TEXT * z + sides;
        let (rect, has_focus) = if narrow {
            self.narrow_box(ui)
        } else {
            self.compact = false;
            self.input(ui, (free - sides).min(TEXT * z))
        };

        let (pos, pressed, released, down) = ctx.input(|i| {
            (
                i.pointer.interact_pos(),
                i.pointer.any_pressed(),
                i.pointer.any_released(),
                i.pointer.any_down(),
            )
        });
        let in_list = pos.is_some_and(|p| self.list_rect.is_some_and(|r| r.contains(p)));
        if pressed && !in_list && pos.is_some_and(|p| !rect.contains(p)) {
            self.open = false;
            self.compact = false;
            let id = box_id(&ctx);
            ctx.memory_mut(|m| m.surrender_focus(id));
        } else if in_list && (pressed || released) {
            // A press on the list takes the focus off the box: give it back.
            self.focus = true;
            ctx.request_repaint();
        } else if !has_focus && !self.focus && !(in_list && down) {
            // Left with Tab, or the focus went elsewhere.
            self.open = false;
            self.compact = false;
        }
        self.focused = has_focus;

        let shown =
            self.open && self.text.trim().chars().count() >= MIN_QUERY && (!narrow || self.compact);
        let run = if shown {
            self.list(&ctx, rect, state)
        } else {
            self.list_rect = None;
            None
        };
        self.enter = false;
        self.moves = 0;
        if run.is_some() {
            self.leave(&ctx);
        }
        run
    }

    /// Only the magnifier in the row; the box opens below it. Returns where the box is and
    /// whether it has the focus.
    fn narrow_box(&mut self, ui: &mut egui::Ui) -> (egui::Rect, bool) {
        let ctx = ui.ctx().clone();
        let z = uizoom::factor(&ctx);
        let button = magnifier(ui);
        if button.clicked() {
            self.focus = true;
        }
        self.compact |= self.focus;
        if !self.compact {
            return (button.rect, false);
        }
        let screen = ctx.content_rect();
        let width = (TEXT * z).min(screen.width() - 80.0 * z);
        let x = button
            .rect
            .min
            .x
            .min(screen.max.x - width - 70.0 * z)
            .max(screen.min.x);
        let area = egui::Area::new(egui::Id::unique("quick_launch_popup"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(x, button.rect.max.y + 2.0 * z))
            .show(&ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .show(ui, |ui| ui.horizontal(|ui| self.input(ui, width)).inner)
                    .inner
            });
        (area.response.rect, area.inner.1)
    }

    /// Magnifier, text field and, with text in it, the clear button. Returns where they are and
    /// whether the field has the focus.
    fn input(&mut self, ui: &mut egui::Ui, width: f32) -> (egui::Rect, bool) {
        let ctx = ui.ctx().clone();
        let z = uizoom::factor(&ctx);
        let glass = magnifier(ui);
        let hint = match COMMANDS.iter().find(|c| c.action == Action::QuickLaunch) {
            Some(c) => match crate::shortcuts::of(c) {
                Some(s) => format!("{} ({})", t!(c.label), crate::shortcuts::shown(&ctx, &s)),
                None => t!(c.label),
            },
            None => String::new(),
        };
        let field = ui.add(
            egui::TextEdit::singleline(&mut self.text)
                .id(box_id(ui.ctx()))
                .hint_text(hint)
                .desired_width(width),
        );
        if glass.clicked() {
            self.focus = true;
        }
        if std::mem::take(&mut self.focus) {
            field.request_focus();
            self.open = true;
            self.scroll = true;
        }
        if field.gained_focus() {
            self.open = true;
        }
        if field.changed() {
            self.open = true;
            self.selected = 0;
            self.scroll = true;
        }
        let mut rect = glass.rect.union(field.rect);
        if !self.text.is_empty() {
            let tint = ui.visuals().text_color();
            if let Some(img) = crate::icons::image("close", 12.0 * z, tint) {
                let clear = ui
                    .add_sized(
                        egui::vec2(SIDE * z, SIDE * z),
                        egui::Button::image(img).frame(false),
                    )
                    .on_hover_text(t!("quick.launch.clear"));
                rect = rect.union(clear.rect);
                if clear.clicked() {
                    self.text.clear();
                    self.selected = 0;
                    field.request_focus();
                    self.open = true;
                }
            }
        }
        let id = box_id(&ctx);
        (rect, ctx.memory(|m| m.has_focus(id)))
    }

    /// The list under the box; returns the command that was chosen.
    fn list(
        &mut self,
        ctx: &egui::Context,
        under: egui::Rect,
        state: &commands::CommandState,
    ) -> Option<Action> {
        let index = self.index.as_ref()?;
        if self.query.as_ref() != Some(&self.text) {
            self.hits = quicksearch::search(&self.text, &index.entries);
            self.query = Some(self.text.clone());
        }
        let count = self.hits.len();
        if self.moves != 0 && count > 0 {
            self.selected = self.selected.saturating_add_signed(self.moves);
            self.scroll = true;
        }
        self.selected = self.selected.min(count.saturating_sub(1));

        let z = uizoom::factor(ctx);
        let screen = ctx.content_rect();
        let width = (LIST * z).min(screen.width() - 24.0 * z);
        let x = under
            .min
            .x
            .min(screen.max.x - width - 16.0 * z)
            .max(screen.min.x);
        let top = under.max.y + 2.0 * z;
        let mut chosen = self
            .enter
            .then(|| self.hits.get(self.selected))
            .flatten()
            .map(|hit| index.commands[hit.index])
            .filter(|c| c.is_enabled(state));
        let scroll = std::mem::take(&mut self.scroll);
        let selected = self.selected;
        let hits = &self.hits;
        let mut page = 1;
        let area = egui::Area::new(egui::Id::unique("quick_launch_list"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(x, top))
            .show(ctx, |ui| {
                let frame = egui::Frame::popup(ui.style());
                let margins = frame.total_margin().sum().y;
                frame.show(ui, |ui| {
                    ui.set_width(width);
                    if hits.is_empty() {
                        ui.label(t!("quick.launch.none"));
                        return;
                    }
                    let rows: Vec<RowText> = hits
                        .iter()
                        .map(|hit| {
                            let c = index.commands[hit.index];
                            RowText::new(ui, width, &index.entries[hit.index], hit, c, state)
                        })
                        .collect();
                    // As high as the rows, but never more than the whole ones that fit.
                    let room = screen.max.y - top - margins - 4.0 * z;
                    let mut height = 0.0;
                    for (n, row) in rows.iter().enumerate() {
                        if n > 0 && height + row.height > room {
                            break;
                        }
                        height += row.height;
                        page = n + 1;
                    }
                    egui::ScrollArea::vertical()
                        .max_height(height)
                        .min_scrolled_height(height)
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            for (n, row) in rows.into_iter().enumerate() {
                                let c = index.commands[hits[n].index];
                                let response = row.show(ui, c, n == selected, state);
                                if scroll && n == selected {
                                    ui.scroll_to_rect_animation(
                                        response.rect,
                                        None,
                                        egui::style::ScrollAnimation::none(),
                                    );
                                }
                                if response.clicked() && c.is_enabled(state) {
                                    chosen = Some(c);
                                }
                            }
                        });
                });
            });
        self.page = page;
        self.list_rect = Some(area.response.rect);
        chosen.map(|c| c.action)
    }
}

fn magnifier(ui: &mut egui::Ui) -> egui::Response {
    let z = uizoom::factor(ui.ctx());
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(SIDE * z, SIDE * z), egui::Sense::click());
    let tint = ui.visuals().text_color();
    if let Some(img) = crate::icons::image("search", ICON * z, tint) {
        img.paint_at(
            ui,
            egui::Rect::from_center_size(rect.center(), egui::vec2(ICON * z, ICON * z)),
        );
    }
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, true, t!("menu.help.quick_launch"))
    });
    response
}

/// `text` with the `marks` highlighted.
fn marked(
    text: &str,
    marks: &[Range<usize>],
    format: &TextFormat,
    highlight: egui::Color32,
    width: f32,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = width;
    let mut at = 0;
    for mark in marks {
        job.append(&text[at..mark.start], 0.0, format.clone());
        let lit = TextFormat {
            background: highlight,
            ..format.clone()
        };
        job.append(&text[mark.clone()], 0.0, lit);
        at = mark.end;
    }
    job.append(&text[at..], 0.0, format.clone());
    job
}

/// The laid out texts of a row.
struct RowText {
    name: Arc<egui::Galley>,
    shortcut: Arc<egui::Galley>,
    description: Arc<egui::Galley>,
    height: f32,
}

impl RowText {
    fn new(
        ui: &egui::Ui,
        width: f32,
        entry: &Entry,
        hit: &Hit,
        c: &Command,
        state: &commands::CommandState,
    ) -> Self {
        let z = uizoom::factor(ui.ctx());
        let visuals = ui.visuals();
        let body = egui::TextStyle::Body.resolve(ui.style());
        let small = egui::FontId::new(body.size * 0.9, body.family.clone());
        let (strong, weak) = if c.is_enabled(state) {
            (visuals.text_color(), visuals.weak_text_color())
        } else {
            let grey = visuals.weak_text_color().gamma_multiply(0.6);
            (grey, grey)
        };
        let highlight = visuals.warn_fg_color.gamma_multiply(0.35);
        let painter = ui.painter();
        let shortcut = painter.layout_no_wrap(entry.shortcut.original.clone(), small.clone(), weak);
        // The scroll bar takes its room from the right side.
        let text = width - (COLUMN + 3.0 * PAD.x + 10.0) * z;
        let name = painter.layout_job(marked(
            &entry.name.original,
            &hit.name,
            &TextFormat::simple(body, strong),
            highlight,
            text - shortcut.size().x - PAD.x * z,
        ));
        let description = painter.layout_job(marked(
            &entry.description.original,
            &hit.description,
            &TextFormat::simple(small, weak),
            highlight,
            text,
        ));
        let height = name.size().y + description.size().y + 2.0 * PAD.y * z;
        Self {
            name,
            shortcut,
            description,
            height,
        }
    }

    fn show(
        self,
        ui: &mut egui::Ui,
        c: &Command,
        selected: bool,
        state: &commands::CommandState,
    ) -> egui::Response {
        let z = uizoom::factor(ui.ctx());
        let enabled = c.is_enabled(state);
        let (rect, response) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), self.height),
            egui::Sense::click(),
        );
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, enabled, selected, self.name.text())
        });
        if ui.is_rect_visible(rect) {
            let visuals = ui.visuals();
            if selected {
                ui.painter()
                    .rect_filled(rect, 4.0 * z, visuals.selection.bg_fill);
            } else if response.hovered() && enabled {
                ui.painter()
                    .rect_filled(rect, 4.0 * z, visuals.widgets.hovered.weak_bg_fill);
            }
            let tint = if enabled {
                visuals.text_color()
            } else {
                visuals.weak_text_color().gamma_multiply(0.6)
            };
            let pad = PAD * z;
            let top = rect.min.y + pad.y;
            let left = rect.min.x + pad.x;
            if let Some(img) = crate::icons::image(c.icon, ICON * z, tint) {
                let centre = egui::pos2(left + COLUMN * z / 2.0, rect.center().y);
                img.paint_at(
                    ui,
                    egui::Rect::from_center_size(centre, egui::vec2(ICON * z, ICON * z)),
                );
            }
            let text_x = left + COLUMN * z + pad.x;
            let painter = ui.painter();
            let below = top + self.name.size().y;
            let shortcut_x = rect.max.x - pad.x - self.shortcut.size().x;
            // The weak colours cannot be read on the colour of the selection.
            let on_selection = (selected && enabled).then_some(visuals.selection.stroke.color);
            for (at, galley) in [
                (egui::pos2(text_x, top), self.name),
                (egui::pos2(shortcut_x, top), self.shortcut),
                (egui::pos2(text_x, below), self.description),
            ] {
                match on_selection {
                    Some(color) => painter.galley_with_override_text_color(at, galley, color),
                    None => painter.galley(at, galley, tint),
                }
            }
        }
        if enabled {
            response
        } else {
            response.on_hover_text(quickaccess::tooltip(ui.ctx(), c, state))
        }
    }
}

#[cfg(test)]
#[path = "quicklaunch_tests.rs"]
mod tests;
