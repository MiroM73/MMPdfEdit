//! Tools: what the mouse does on the page canvas (Hand, Select Text, later Typewriter, Highlight …).
//!
//! The canvas (issue #3) turns the pointer into [`PointerEvent`]s in page coordinates and passes
//! them to the active tool; a tool may also paint an overlay (selection, rubber band). The page
//! coordinates are PDF points with the origin at the top left of the page, y down.
#![allow(dead_code)] // the page canvas (#3) is the first user of this module

use eframe::egui::{CursorIcon, Modifiers, Painter, Pos2};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerKind {
    Hover,
    Down,
    Drag,
    Up,
}

#[derive(Clone, Copy, Debug)]
pub struct PointerEvent {
    pub page: usize,
    /// Position in points on the page.
    pub pos: (f32, f32),
    pub kind: PointerKind,
    pub modifiers: Modifiers,
}

/// What the canvas has to do after a tool handled an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolEffect {
    None,
    /// The overlay changed: repaint.
    Repaint,
}

/// Converts a point of a page to a screen position (supplied by the canvas for the overlay).
pub type PageToScreen<'a> = &'a dyn Fn(usize, (f32, f32)) -> Pos2;

pub trait Tool {
    fn id(&self) -> &'static str;
    /// Translation key of the name.
    fn label(&self) -> &'static str;
    fn cursor(&self) -> CursorIcon {
        CursorIcon::Default
    }
    fn pointer(&mut self, event: &PointerEvent) -> ToolEffect;
    /// Paints what the tool shows over the pages (selection, rubber band).
    fn paint_overlay(&self, _painter: &Painter, _to_screen: PageToScreen<'_>) {}
}

/// Drags the page (the canvas scrolls by the drag, so the tool itself does nothing).
#[derive(Default)]
pub struct HandTool;

impl Tool for HandTool {
    fn id(&self) -> &'static str {
        "hand"
    }
    fn label(&self) -> &'static str {
        "tool.hand"
    }
    fn cursor(&self) -> CursorIcon {
        CursorIcon::Grab
    }
    fn pointer(&mut self, _event: &PointerEvent) -> ToolEffect {
        ToolEffect::None
    }
}

/// Selects text. The selection itself is done by the viewer (`app/search.rs`, issue #7); this
/// type only names the tool until the tools are routed through the trait (issue #32).
#[derive(Default)]
pub struct SelectTextTool;

impl Tool for SelectTextTool {
    fn id(&self) -> &'static str {
        "select_text"
    }
    fn label(&self) -> &'static str {
        "tool.select_text"
    }
    fn cursor(&self) -> CursorIcon {
        CursorIcon::Text
    }
    fn pointer(&mut self, _event: &PointerEvent) -> ToolEffect {
        ToolEffect::None
    }
}

/// All tools, in the order of the toolbar.
pub fn all() -> Vec<Box<dyn Tool>> {
    vec![Box::new(HandTool), Box::new(SelectTextTool)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn ids_unique_and_labels_translated() {
        let tools = all();
        let mut ids = HashSet::new();
        for t in &tools {
            assert!(ids.insert(t.id()), "duplicate tool id {}", t.id());
            for (code, map) in crate::i18n::builtin_catalogs() {
                assert!(map.contains_key(t.label()), "{code}: missing {}", t.label());
            }
        }
    }

    #[test]
    fn tools_ignore_events_they_do_not_handle() {
        let ev = PointerEvent {
            page: 0,
            pos: (1.0, 2.0),
            kind: PointerKind::Down,
            modifiers: Modifiers::NONE,
        };
        for mut t in all() {
            assert_eq!(t.pointer(&ev), ToolEffect::None);
        }
        assert_eq!(HandTool.cursor(), CursorIcon::Grab);
    }
}
