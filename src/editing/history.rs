//! Undo and redo of `DocEdit`, and what it does with the answers of the PDF worker (#12).

use super::*;

impl DocEdit {
    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    pub fn undo(&mut self) {
        self.finish_typing();
        self.finish_comment();
        if !self.settled() {
            return;
        }
        if let Some(step) = self.history.pop_undo() {
            self.deselect();
            if let Some(change) = &step.info {
                let out = Out::Info(change.before.clone());
                self.outbox.push((out, Waiting::Undo(step)));
                return;
            }
            if let Some(change) = &step.outline {
                let out = Out::Outline(change.before.clone());
                self.outbox.push((out, Waiting::Undo(step)));
                return;
            }
            if let Some(change) = &step.pages {
                let op = PageOp::Set(change.before.clone());
                self.outbox.push((Out::Pages(op), Waiting::Undo(step)));
                return;
            }
            let changes = step.changes.iter().rev();
            let changes = changes
                .map(|c| Change {
                    key: Some(c.key),
                    after: c.before.clone(),
                })
                .collect();
            self.push_apply(changes, Waiting::Undo(step));
        }
    }

    pub fn redo(&mut self) {
        self.finish_typing();
        self.finish_comment();
        if !self.settled() {
            return;
        }
        if let Some(step) = self.history.pop_redo() {
            self.deselect();
            if let Some(change) = &step.info {
                let out = Out::Info(change.after.clone());
                self.outbox.push((out, Waiting::Redo(step)));
                return;
            }
            if let Some(change) = &step.outline {
                let out = Out::Outline(change.after.clone());
                self.outbox.push((out, Waiting::Redo(step)));
                return;
            }
            if let Some(change) = &step.pages {
                let op = PageOp::Set(change.after.clone());
                self.outbox.push((Out::Pages(op), Waiting::Redo(step)));
                return;
            }
            let changes = step
                .changes
                .iter()
                .map(|c| Change {
                    key: Some(c.key),
                    after: c.after.clone(),
                })
                .collect();
            self.push_apply(changes, Waiting::Redo(step));
        }
    }

    /// The answer to the oldest request. A refused change returns its text, so that it is not
    /// lost.
    pub fn answered(&mut self, result: &Result<Edited, EditError>) -> Option<String> {
        let waiting = self.waiting.pop_front();
        let keys = self.sent_keys.pop_front().unwrap_or_default();
        // The values asked for are now in `notes` (or were refused), unless a later request
        // changes them again.
        for key in keys {
            if !self.changing(key) {
                self.pending.remove(&key);
            }
        }
        self.pages_answered |= matches!(&waiting, Some(Waiting::Pages))
            || matches!(&waiting, Some(Waiting::Undo(s) | Waiting::Redo(s)) if s.pages.is_some());
        let Ok(edited) = result else {
            self.refusals += 1;
            // A refused paste must not pick whatever is added next.
            self.pick_next = false;
            self.form.refused();
            match waiting {
                Some(Waiting::Undo(step)) => self.history.push_undo(step),
                Some(Waiting::Redo(step)) => self.history.push_redo(step),
                Some(Waiting::Change(text)) => {
                    // The comment being written was not taken: it is new again.
                    self.comment_refused();
                    return text;
                }
                _ => {}
            }
            return None;
        };
        self.revision += 1;
        if let Some(change) = &edited.outline {
            self.outline = change.after.clone();
            self.outline_answered = true;
            match waiting {
                Some(Waiting::Undo(step)) => self.history.push_redo(step),
                Some(Waiting::Redo(step)) => self.history.push_undo(step),
                Some(Waiting::Outline) if change.before != change.after => {
                    self.history.push(Step {
                        changes: Vec::new(),
                        pages: None,
                        info: None,
                        outline: Some((**change).clone()),
                    });
                }
                _ => {}
            }
            return None;
        }
        if let Some(change) = &edited.info {
            self.info = (change.after != change.base).then(|| change.after.clone());
            match waiting {
                Some(Waiting::Undo(step)) => self.history.push_redo(step),
                Some(Waiting::Redo(step)) => self.history.push_undo(step),
                Some(Waiting::Info) if change.before != change.after => {
                    self.history.push(Step {
                        changes: Vec::new(),
                        pages: None,
                        info: Some((**change).clone()),
                        outline: None,
                    });
                }
                _ => {}
            }
            return None;
        }
        if let Some(done) = &edited.reorganised {
            self.reorganised(done);
            match waiting {
                Some(Waiting::Undo(step)) => self.history.push_redo(step),
                Some(Waiting::Redo(step)) => self.history.push_undo(step),
                Some(Waiting::Pages) => self.history.push(Step {
                    changes: Vec::new(),
                    pages: Some(done.change.clone()),
                    info: None,
                    outline: None,
                }),
                _ => {}
            }
            return None;
        }
        if edited.applied.is_empty() {
            return None;
        }
        for applied in &edited.applied {
            self.take(applied);
        }
        for (key, meta) in &edited.meta {
            if let Some(note) = self.notes.get_mut(key) {
                note.meta = meta.clone();
            }
        }
        let placed = matches!(waiting, Some(Waiting::Place));
        match waiting {
            Some(Waiting::Undo(step)) => self.history.push_redo(step),
            Some(Waiting::Redo(step)) => self.history.push_undo(step),
            Some(Waiting::Change(_) | Waiting::Place) => {
                let changes: Vec<Applied> = edited
                    .applied
                    .iter()
                    .filter(|c| c.before != c.after)
                    .cloned()
                    .collect();
                if !changes.is_empty() {
                    self.history.push(Step {
                        changes,
                        pages: None,
                        info: None,
                        outline: None,
                    });
                }
                // A new shape stays picked, to move or restyle it. Not a drawing: the next
                // stroke may start on it.
                if let [one] = &edited.applied[..]
                    && one.before.is_none()
                    && (std::mem::take(&mut self.pick_next)
                        || matches!(&one.after, Some(Annot::Shape(s)) if s.kind() != ShapeKind::Pencil)
                        || matches!(one.after, Some(Annot::Stamp(_) | Annot::Redact(_))))
                    && self.comment.is_none()
                {
                    self.picked = Some(one.key);
                }
                // A new field is selected, to move or restyle it (#122).
                self.form.created(&edited.applied);
                // A new box stays selected, to move or restyle it.
                if let [one] = &edited.applied[..]
                    && one.before.is_none()
                    && one.after.as_ref().and_then(Annot::as_text).is_some()
                    && matches!(self.active, Active::Idle)
                {
                    self.active = Active::Selected(one.key);
                }
            }
            Some(Waiting::Hide | Waiting::Pages | Waiting::Info | Waiting::Outline) | None => {}
        }
        // Not on redo: only a note just placed takes the focus.
        if placed && let [one] = &edited.applied[..] {
            self.begin_comment(one.key);
            self.focus_comment = Some(one.key);
        }
        None
    }

    /// The pages changed: the annotations are those of the pages as they are now.
    fn reorganised(&mut self, done: &Reorganised) {
        self.pages = done.change.after.clone();
        self.label_ranges.clone_from(&done.label_ranges);
        self.set_viewports(done.viewports.clone());
        self.snap_reset();
        self.restricted = restricted_of(&done.annots);
        self.notes = done
            .annots
            .iter()
            .map(|a| {
                let note = Note {
                    annot: a.annot.clone(),
                    access: a.access,
                    meta: a.meta.clone(),
                };
                (a.key, note)
            })
            .collect();
        self.active = Active::Idle;
        self.form.reset();
        self.shaping = None;
        self.erasing = None;
        self.stamping = None;
        if self
            .picked
            .is_some_and(|key| !self.notes.contains_key(&key))
        {
            self.picked = None;
        }
        if self
            .comment
            .as_ref()
            .is_some_and(|draft| !self.notes.contains_key(&draft.key))
        {
            self.comment = None;
        }
    }

    /// The session could not be prepared: what waited for it is dropped.
    pub fn fail(&mut self, error: EditError) {
        self.erasing = None;
        self.failure = Some(error);
    }

    /// One annotation as the worker has it now.
    fn take(&mut self, applied: &Applied) {
        match &applied.after {
            Some(annot) => {
                let outside = self.restricted.get(&applied.key).copied();
                // A field is as fillable as its design says, unless something outside the design
                // (the permissions) forbids it: that stays.
                let access = match annot {
                    Annot::Field(field) => outside.unwrap_or_else(|| field.access()),
                    _ => outside.unwrap_or(Access::Full),
                };
                // The answer brings the new time (and the parent of a reply that comes back).
                let meta = self
                    .notes
                    .remove(&applied.key)
                    .map(|n| n.meta)
                    .unwrap_or_default();
                let note = Note {
                    annot: annot.clone(),
                    access,
                    meta,
                };
                self.notes.insert(applied.key, note);
            }
            None => {
                let gone = self.notes.remove(&applied.key);
                if self.signature_removing == Some(applied.key) {
                    self.signature_removing = None;
                    if let Some(Annot::EmptySignature(field)) = gone.map(|n| n.annot) {
                        self.signature_removed = Some(field.name);
                    }
                }
                self.form.forget(applied.key);
                if self.picked == Some(applied.key) {
                    self.picked = None;
                }
                if self.comment.as_ref().is_some_and(|d| d.key == applied.key) {
                    self.comment = None;
                }
                if matches!(self.active, Active::Selected(k) if k == applied.key) {
                    self.active = Active::Idle;
                }
            }
        }
    }
}
