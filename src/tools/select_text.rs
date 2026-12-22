//! The Select Text tool: selecting text with the pointer.

use super::*;

/// Selects text: drag over it (also across pages), double click = the word, Shift+click = up to
/// there, right click on the selection = Copy.
#[derive(Default)]
pub struct SelectTextTool;

impl Tool for SelectTextTool {
    fn id(&self) -> &'static str {
        "select_text"
    }
    fn cursor(&self) -> Option<CursorIcon> {
        Some(CursorIcon::Text)
    }
    /// The I-beam over text, a cross with a small I-beam elsewhere (#141; the system fallback of
    /// that is the cross).
    fn cursor_at(&self, cx: &CursorContext) -> Option<CursorIcon> {
        Some(if cx.over_text() {
            CursorIcon::Text
        } else {
            CursorIcon::Crosshair
        })
    }
    fn cursor_picture(&self, cx: &CursorContext) -> Option<CursorKind> {
        (!cx.over_text()).then_some(CursorKind::CrossIBeam)
    }
    fn uses_text(&self) -> bool {
        true
    }
    fn follows_links(&self) -> bool {
        true
    }

    fn pointer(&mut self, event: &PointerEvent, ctx: &mut ToolContext) {
        // The character of `at` within `distance` points of it.
        let pick = |distance: f32| {
            let p = event.at?;
            let index = ctx.text.get(&p.page)?.char_at(p.x, p.y, distance)?;
            Some(TextPos {
                page: p.page,
                index,
            })
        };
        match event.kind {
            PointerKind::Press => {
                let at = pick(PICK_DISTANCE);
                let from = ctx.selection.map(|s| s.anchor).or(*ctx.caret);
                match from {
                    // Shift: from where the selection (or the last click) began to here; a miss
                    // changes nothing.
                    Some(anchor) if event.shift => {
                        if let Some(head) = at {
                            *ctx.selection = Some(Selection { anchor, head });
                        }
                    }
                    _ => {
                        *ctx.selection = at.map(|p| Selection { anchor: p, head: p });
                        *ctx.caret = at;
                    }
                }
            }
            PointerKind::DoubleClick if !event.shift => {
                *ctx.selection = ctx.selection.and_then(|sel| {
                    let page = sel.anchor.page;
                    let (a, b) = word_around(ctx.text.get(&page)?, sel.anchor.index);
                    Some(Selection {
                        anchor: TextPos { page, index: a },
                        head: TextPos { page, index: b },
                    })
                });
            }
            // A click without a drag only places the cursor: nothing stays selected.
            PointerKind::Click if !event.shift => *ctx.selection = None,
            PointerKind::DoubleClick | PointerKind::Click | PointerKind::Release => {}
            PointerKind::Drag => {
                if let Some(sel) = *ctx.selection
                    && let Some(head) = pick(f32::INFINITY)
                {
                    *ctx.selection = Some(Selection { head, ..sel });
                }
            }
        }
    }

    fn has_menu(&self, ctx: &ToolContext) -> bool {
        ctx.selection.is_some()
    }

    fn menu_at(&mut self, at: PagePos, ctx: &ToolContext) -> bool {
        let Some((from, to)) = ctx.selection.and_then(|s| s.range_on(at.page)) else {
            return false;
        };
        ctx.text.get(&at.page).is_some_and(|text| {
            text.line_rects(from, to)
                .iter()
                .any(|r| (r.x0..=r.x1).contains(&at.x) && (r.y0..=r.y1).contains(&at.y))
        })
    }

    fn menu(&mut self, ui: &mut egui::Ui, ctx: &mut ToolContext) -> Option<ToolAction> {
        let mut chosen = None;
        if ui.button(t!("menu.copy")).clicked() {
            chosen = Some(ToolAction::Copy);
        }
        // The same conditions as Bookmarks → Add Bookmark: not while printing, not in a document
        // whose pages may not be changed or that cannot be edited.
        let bookmarks = !ctx.locked && ctx.edit.pages_allowed && ctx.edit.failure.is_none();
        if ui
            .add_enabled(bookmarks, egui::Button::new(t!("bookmarks.add")))
            .clicked()
        {
            chosen = Some(ToolAction::AddBookmark);
        }
        let mark = !ctx.locked && ctx.edit.failure.is_none();
        if ui
            .add_enabled(mark, egui::Button::new(t!("menu.redact")))
            .clicked()
        {
            chosen = Some(ToolAction::Command(crate::commands::Action::RedactText));
        }
        if chosen.is_some() {
            ui.close();
        }
        chosen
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::text::sample;

    /// Page and position of an event.
    type At = Option<(usize, f32, f32)>;

    /// "Hello world" on page 0, "second" on page 1: the characters are 10 points wide, one line
    /// at the top. An event is (kind, where, Shift held).
    fn run_shift(events: &[(PointerKind, At, bool)]) -> Option<Selection> {
        let text = HashMap::from([(0, sample("Hello world")), (1, sample("second"))]);
        let (mut selection, mut caret) = (None, None);
        let mut edit = DocEdit::default();
        let mut tool = SelectTextTool;
        for &(kind, at, shift) in events {
            let at = at.map(|(page, x, y)| PagePos { page, x, y });
            let mut ctx = ToolContext {
                text: &text,
                selection: &mut selection,
                caret: &mut caret,
                edit: &mut edit,
                style: None,
                pages: &[],
                action: None,
                note_color: [0; 3],
                shape_style: ShapeStyle::default(),
                stamp: None,
                locked: false,
                listed: None,
                snapshot_dpi: 150,
            };
            let event = PointerEvent {
                kind,
                at,
                shift,
                alt: false,
                ctrl: false,
                scale: 1.0,
            };
            tool.pointer(&event, &mut ctx);
        }
        selection
    }

    fn run(events: &[(PointerKind, At)]) -> Option<Selection> {
        let events: Vec<_> = events.iter().map(|&(k, at)| (k, at, false)).collect();
        run_shift(&events)
    }

    fn pos(page: usize, index: usize) -> TextPos {
        TextPos { page, index }
    }

    fn sel(anchor: usize, head: usize) -> Option<Selection> {
        Some(Selection {
            anchor: pos(0, anchor),
            head: pos(0, head),
        })
    }

    /// #67: a drag of a markup tool that starts inside the first character of a line marks that
    /// character too (the selection starts at it and the mark is asked for on release).
    #[test]
    fn a_markup_drag_from_the_first_character_includes_it() {
        let text = HashMap::from([(0, sample("Hello world"))]);
        let (mut selection, mut caret) = (None, None);
        let mut edit = DocEdit::default();
        let mut tool = MarkupTool::new(MarkupKind::Highlight);
        let mut action = None;
        for (kind, x) in [
            (PointerKind::Press, 3.0),
            (PointerKind::Drag, 45.0),
            (PointerKind::Release, 75.0),
        ] {
            let mut ctx = ToolContext {
                text: &text,
                selection: &mut selection,
                caret: &mut caret,
                edit: &mut edit,
                style: None,
                pages: &[],
                action: None,
                note_color: [0; 3],
                shape_style: ShapeStyle::default(),
                stamp: None,
                locked: false,
                listed: None,
                snapshot_dpi: 150,
            };
            let event = PointerEvent {
                kind,
                at: Some(PagePos { page: 0, x, y: 5.0 }),
                shift: false,
                alt: false,
                ctrl: false,
                scale: 1.0,
            };
            tool.pointer(&event, &mut ctx);
            action = ctx.action.take().or(action);
        }
        assert_eq!(selection, sel(0, 4));
        assert!(matches!(
            action,
            Some(ToolAction::Mark(MarkupKind::Highlight))
        ));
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
        assert_eq!(run(&[press, (Drag, None)]), sel(6, 6));
        // A drag that did not start on a character selects nothing.
        assert_eq!(run(&[(Press, None), (Drag, Some((0, 85.0, 5.0)))]), None);
    }

    #[test]
    fn a_drag_crosses_pages() {
        use PointerKind::*;
        let press = (Press, Some((0, 65.0, 5.0)));
        let to_next = run(&[press, (Drag, Some((1, 25.0, 5.0)))]).unwrap();
        assert_eq!((to_next.anchor, to_next.head), (pos(0, 6), pos(1, 2)));
        // A page whose text is not known (yet) leaves the end where it was.
        let unknown = run(&[
            press,
            (Drag, Some((1, 25.0, 5.0))),
            (Drag, Some((2, 0.0, 0.0))),
        ]);
        assert_eq!(unknown, Some(to_next));
        // Backwards: from the second page up to the first.
        let back = run(&[(Press, Some((1, 25.0, 5.0))), (Drag, Some((0, 65.0, 5.0)))]).unwrap();
        assert_eq!(back.ordered(), (pos(0, 6), pos(1, 2)));
    }

    #[test]
    fn a_shift_click_extends_the_selection() {
        use PointerKind::*;
        let first = Some((0, 65.0, 5.0));
        let other = Some((1, 25.0, 5.0));
        let expected = Some(Selection {
            anchor: pos(0, 6),
            head: pos(1, 2),
        });
        // From the place of a plain click ...
        let events = [
            (Press, first, false),
            (Click, first, false),
            (Press, other, true),
            (Click, other, true),
        ];
        assert_eq!(run_shift(&events), expected);
        // ... or from the start of the selection; a miss and a double click change nothing.
        let events = [
            (Press, first, false),
            (Drag, Some((0, 85.0, 5.0)), false),
            (Press, other, true),
            (Press, None, true),
            (Click, None, true),
            (DoubleClick, other, true),
        ];
        assert_eq!(run_shift(&events), expected);
        // With nothing to start from it is an ordinary press.
        assert_eq!(run_shift(&[(Press, first, true)]), sel(6, 6));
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
    fn the_range_of_a_page() {
        let s = Selection {
            anchor: pos(3, 4),
            head: pos(1, 7),
        };
        assert_eq!(s.range_on(0), None);
        assert_eq!(s.range_on(1), Some((7, PAGE_END)));
        assert_eq!(s.range_on(2), Some((0, PAGE_END)));
        assert_eq!(s.range_on(3), Some((0, 4)));
        assert_eq!(s.range_on(4), None);
        assert_eq!(Selection::pages(2, 2).range_on(2), Some((0, PAGE_END)));
    }

    #[test]
    fn the_menu_opens_only_on_the_selection() {
        let text = HashMap::from([(0, sample("Hello world"))]);
        let (mut selection, mut caret) = (sel(6, 10), None);
        let mut edit = DocEdit::default();
        let ctx = ToolContext {
            text: &text,
            selection: &mut selection,
            caret: &mut caret,
            edit: &mut edit,
            style: None,
            pages: &[],
            action: None,
            note_color: [0; 3],
            shape_style: ShapeStyle::default(),
            stamp: None,
            locked: false,
            listed: None,
            snapshot_dpi: 150,
        };
        let at = |page, x| PagePos { page, x, y: 5.0 };
        assert!(SelectTextTool.menu_at(at(0, 75.0), &ctx));
        assert!(!SelectTextTool.menu_at(at(0, 15.0), &ctx));
        assert!(!SelectTextTool.menu_at(at(1, 75.0), &ctx));
        assert!(SelectTextTool.has_menu(&ctx));
    }

    #[test]
    fn word_selection_stops_at_spaces() {
        let t = sample("ab cde f");
        assert_eq!(word_around(&t, 4), (3, 5));
        assert_eq!(word_around(&t, 0), (0, 1));
        assert_eq!(word_around(&t, 7), (7, 7));
    }
}
