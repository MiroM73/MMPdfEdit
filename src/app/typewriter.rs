//! The typewriter in the program (#12): the installed fonts and the style of the text boxes. The way
//! of the changes to the PDF worker and back is in `edits.rs`, saving in `saving/`. What the pointer does is in `editing.rs`, the
//! editor on the page in `texteditor.rs`, the style bar in `typebar.rs`.

use std::sync::mpsc::{Receiver, channel};

use crate::app::*;
use crate::editing::{Active, Restyle, Style};
use crate::fonts::{self, FontCache, FontEntry, Loaded};
use crate::pdf::edit::AnnotKey;
use crate::tools::is_text_tool;

/// The installed fonts: read once, on a thread of their own.
#[derive(Default)]
pub(in crate::app) enum Fonts {
    #[default]
    Unknown,
    Scanning(Receiver<Vec<FontEntry>>),
    Known(Vec<FontEntry>),
}

/// A font picked in the style bar that is still being read.
pub(in crate::app) struct Choice {
    pub name: String,
    /// The document and the box (see `DocEdit::target`) it was picked for.
    on: (DocId, Option<Option<AnnotKey>>),
}

/// What the typewriter keeps for the whole program.
#[derive(Default)]
pub(in crate::app) struct TypeState {
    pub fonts: Fonts,
    /// The font files read so far.
    loaded: FontCache,
    pub choosing: Option<Choice>,
    /// The style of new text boxes, once the fonts are known.
    pub style: Option<Style>,
    pub editor: texteditor::PageEditor,
    /// The search box of the font list.
    pub filter: String,
    /// A colour being picked, applied when the pointer lets go.
    pub picking: Option<[u8; 3]>,
}

impl TypeState {
    pub fn list(&self) -> &[FontEntry] {
        match &self.fonts {
            Fonts::Known(list) => list,
            _ => &[],
        }
    }

    /// The font of a PostScript name; the first call starts reading it.
    pub fn font(&mut self, ctx: &egui::Context, name: &str) -> Loaded {
        let list = match &self.fonts {
            Fonts::Known(list) => list.as_slice(),
            _ => &[],
        };
        let repaint = ctx.clone();
        self.loaded.get(name, fonts::find(list, name), move || {
            repaint.request_repaint()
        })
    }
}

impl App {
    /// Everything of the typewriter that is not a window: called every frame, before the panels.
    pub(in crate::app) fn typewriter_frame(&mut self, ctx: &egui::Context) {
        let active_tool = is_text_tool(&self.cfg.tool);
        // A form is filled with the same fonts (#15).
        let forms = self.doc().is_some_and(|d| d.is_form());
        // Text stamps are written with the font of the typewriter (#99).
        self.read_fonts(ctx, active_tool || forms || self.cfg.tool == "stamp");
        self.typing.loaded.receive();
        self.refresh_style(ctx);
        self.apply_choice(ctx);

        // Typing ends when its document or the tool is left.
        let (window, active) = (self.win.id, self.win.active);
        for tab in self.tabs.iter_mut().filter(|t| t.window == window) {
            if let Some(doc) = tab.doc.as_mut()
                && (Some(tab.key) != active || !active_tool)
            {
                doc.edit.end_typing();
                doc.edit.deselect();
            }
        }
        // Not only for the typewriter: the Comments pane queues its actions too.
        let blocked = self.printing_active();
        let style = self.typing.style.clone().filter(|_| active_tool);
        if self.run_queued(style.as_ref(), blocked) || !active_tool {
            return;
        }
        let Some(doc) = self.win.doc_mut(&mut self.tabs) else {
            return;
        };

        // The font of a box under the pointer is read at once: typing into it has to find it
        // there, or the box would be gone from the page until it is.
        if let Active::Selected(key) | Active::Dragging { key, .. } = doc.edit.active
            && let Some(note) = doc.edit.note(key)
        {
            self.typing.font(ctx, &note.font);
        }

        // The editor draws with the font of the box, or with the one of new boxes.
        if let Active::Typing(draft) = &mut doc.edit.active {
            let wanted = fonts::find(self.typing.list(), &draft.note.font)
                .map(|f| f.name.clone())
                .or_else(|| style.map(|s| s.font.name().to_owned()));
            if let Some(wanted) = wanted
                && draft.font.as_ref().is_none_or(|f| f.name() != wanted)
                && let Loaded::Ready(font) = self.typing.font(ctx, &wanted)
            {
                draft.font = Some(font);
            }
        }

        // Keys of the selected box (a text field keeps its own).
        if !ctx.text_edit_focused() && matches!(doc.edit.active, Active::Selected(_)) {
            let (delete, escape) = ctx.input_mut(|i| {
                let none = egui::Modifiers::NONE;
                (
                    i.consume_key(none, egui::Key::Delete),
                    i.consume_key(none, egui::Key::Escape),
                )
            });
            if delete && !blocked {
                doc.edit.delete_selected();
            } else if escape {
                doc.edit.deselect();
            }
        }
    }

    /// Starts reading the installed fonts when the typewriter is first chosen, and takes the list.
    pub(in crate::app) fn read_fonts(&mut self, ctx: &egui::Context, wanted: bool) {
        match &self.typing.fonts {
            Fonts::Unknown if wanted => {
                let (tx, rx) = channel();
                let repaint = ctx.clone();
                let spawned =
                    std::thread::Builder::new()
                        .name("font-scan".into())
                        .spawn(move || {
                            let _ = tx.send(fonts::scan(&fonts::font_dirs()));
                            repaint.request_repaint();
                        });
                self.typing.fonts = match spawned {
                    Ok(_) => Fonts::Scanning(rx),
                    Err(_) => Fonts::Known(Vec::new()),
                };
            }
            Fonts::Scanning(rx) => {
                if let Ok(list) = rx.try_recv() {
                    if list.is_empty() {
                        self.info(t!("edit.no_fonts"));
                    }
                    self.typing.fonts = Fonts::Known(list);
                    ctx.request_repaint();
                }
            }
            _ => {}
        }
    }

    /// The style of new boxes follows the settings.
    pub(in crate::app) fn refresh_style(&mut self, ctx: &egui::Context) {
        let Some(name) = fonts::choose(self.typing.list(), &self.cfg.type_font).map(|f| &f.name)
        else {
            self.typing.style = None;
            return;
        };
        let name = name.clone();
        let (size, color) = (self.cfg.type_size.clamp(4.0, 144.0), self.cfg.type_color);
        let same = self
            .typing
            .style
            .as_ref()
            .is_some_and(|s| s.font.name() == name && s.size == size && s.color == color);
        if !same {
            match self.typing.font(ctx, &name) {
                Loaded::Ready(font) => self.typing.style = Some(Style { font, size, color }),
                Loaded::Failed => self.typing.style = None,
                // The old style stays until the new font is there.
                Loaded::Pending => {}
            }
        }
    }

    /// A font was picked in the style bar: it is applied once its file is read.
    pub(in crate::app) fn choose_font(&mut self, ctx: &egui::Context, name: String) {
        if let Some(doc) = self.doc() {
            let on = (doc.id, doc.edit.target());
            self.typing.choosing = Some(Choice { name, on });
            self.apply_choice(ctx);
        }
    }

    fn apply_choice(&mut self, ctx: &egui::Context) {
        let Some(choice) = self.typing.choosing.take() else {
            return;
        };
        // Picked in another window: that one takes it.
        let shown = self.window_showing(choice.on.0);
        if shown.is_some_and(|w| w != self.win.id) {
            self.typing.choosing = Some(choice);
            return;
        }
        match self.typing.font(ctx, &choice.name) {
            Loaded::Pending => self.typing.choosing = Some(choice),
            Loaded::Failed => self.info(t!("type.font_failed")),
            Loaded::Ready(font) => {
                // The box it was picked for, if that is still the one; new boxes get it anyway.
                let same = self
                    .doc()
                    .is_some_and(|d| (d.id, d.edit.target()) == choice.on);
                self.restyle(ctx, &Restyle::Font(font), same);
            }
        }
    }

    /// A choice of the style bar: remembered for the new boxes, and for the current one.
    pub(in crate::app) fn restyle(&mut self, ctx: &egui::Context, change: &Restyle, current: bool) {
        match change {
            Restyle::Font(font) => self.cfg.type_font = font.name().to_owned(),
            Restyle::Size(size) => self.cfg.type_size = *size,
            Restyle::Color(color) => self.cfg.type_color = *color,
        }
        self.cfg_dirty = true;
        self.refresh_style(ctx);
        if current && let Some(doc) = self.win.doc_mut(&mut self.tabs) {
            doc.edit.restyle(change);
        }
        ctx.request_repaint();
    }
}
