//! The Hand tool: drags the page, a click picks the comment there.

use super::*;

/// Drags the page (the canvas scrolls); a click picks the comment there (#68), from the list of the
/// Comments pane while the file is not prepared for editing, so a click does not read it.
#[derive(Default)]
pub struct HandTool {
    /// The comment whose menu is open.
    menu_key: Option<AnnotKey>,
}

impl Tool for HandTool {
    fn id(&self) -> &'static str {
        "hand"
    }
    fn drag_scrolls(&self) -> bool {
        true
    }
    fn follows_links(&self) -> bool {
        true
    }
    fn cursor_at(&self, cx: &CursorContext) -> Option<CursorIcon> {
        Some(if cx.pressed {
            CursorIcon::Grabbing
        } else {
            CursorIcon::Grab
        })
    }
    fn cursor_picture(&self, cx: &CursorContext) -> Option<CursorKind> {
        Some(if cx.pressed {
            CursorKind::ClosedHand
        } else {
            CursorKind::OpenHand
        })
    }

    /// Gets only clicks: a press may start a scroll.
    fn pointer(&mut self, event: &PointerEvent, ctx: &mut ToolContext) {
        let (PointerKind::Click, Some(p)) = (event.kind, event.at) else {
            return;
        };
        match ctx.edit.phase {
            Phase::Ready => ctx.edit.pick(ctx.edit.hit_comment(p.page, p.x, p.y)),
            // The file is being read for editing anyway: picked then.
            Phase::Preparing => ctx.edit.pick_at(p.page, p.x, p.y),
            Phase::Off => match ctx.listed {
                Some(_) => ctx
                    .edit
                    .pick(ctx.edit.hit_listed(ctx.listed, p.page, p.x, p.y)),
                None => ctx.action = Some(ToolAction::PickListed(p)),
            },
        }
    }

    fn has_menu(&self, _ctx: &ToolContext) -> bool {
        self.menu_key.is_some()
    }

    fn menu_at(&mut self, at: PagePos, ctx: &ToolContext) -> bool {
        self.menu_key = ctx.edit.hit_listed(ctx.listed, at.page, at.x, at.y);
        self.menu_key.is_some()
    }

    /// The comments are not known yet: the list is asked for and the comment there is picked, so
    /// the next right click opens its menu.
    fn menu_missed(&mut self, at: PagePos, ctx: &mut ToolContext) {
        if ctx.edit.phase == Phase::Off && ctx.listed.is_none() {
            ctx.action = Some(ToolAction::PickListed(at));
        }
    }

    fn menu(&mut self, ui: &mut egui::Ui, ctx: &mut ToolContext) -> Option<ToolAction> {
        let key = self.menu_key?;
        ctx.edit.pick(Some(key));
        comments::comment_menu(ui, ctx, key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #68: a click of the Hand tool on a document without a session and without the list of its
    /// comments asks for the list (the file is not prepared for editing); a press does nothing.
    #[test]
    fn a_hand_click_waits_for_the_list_of_comments() {
        let text = HashMap::new();
        let (mut selection, mut caret) = (None, None);
        let mut edit = DocEdit::default();
        let mut tool = HandTool::default();
        let at = PagePos {
            page: 0,
            x: 5.0,
            y: 5.0,
        };
        let mut actions = Vec::new();
        for kind in [PointerKind::Press, PointerKind::Click] {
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
                at: Some(at),
                shift: false,
                alt: false,
                ctrl: false,
                scale: 1.0,
            };
            tool.pointer(&event, &mut ctx);
            actions.push(ctx.action);
        }
        assert_eq!(actions, [None, Some(ToolAction::PickListed(at))]);
        assert!(!edit.has_queued(), "the file is not read for editing");
    }
}
