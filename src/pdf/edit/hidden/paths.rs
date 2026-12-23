//! Paths, and what is in effect for all that is painted after it: matrices (`cm`) and clip paths
//! (#184). A clip path may be the outline of a hidden text, and a matrix the place of a hidden letter.
//!
//! All of it is decided at the end of the stream (`settle_frames`). A matrix or clip path is
//! *affected* when it was set in a hidden span, when hidden content was painted under it, or before it
//! under the one around it, when a hidden matrix was multiplied into it, or when the one around it is
//! affected and nothing visible was painted with that one before. Others keep their bytes. Of the
//! affected ones:
//!
//! - those under which nothing visible is painted go;
//! - a matrix that nothing is painted with directly, and under which only one more matrix leads to
//!   something visible, is multiplied into that one: of many steps between hidden letters one
//!   remains, which tells the place of what is seen and no more.

use std::cell::Cell;
use std::ops::Range;

use super::Reason;
use super::needs::Needs;
use super::run::{Run, Use};
use crate::pdf::edit::redact::lexer::Op;

/// The largest number of a product that is written: readers keep numbers as 32 bit.
const MAX_PRODUCT: f64 = 1e9;

/// The most points of a clip path that stays although hidden content made it: two rectangles.
const MAX_POINTS: usize = 8;

/// Something that counts until the `Q` of its `q`. They are a tree: each knows the one it is under.
pub struct Frame {
    outer: Option<usize>,
    what: What,
    /// Set in a hidden span; at the end: affected.
    affected: bool,
    /// Something is painted under it, or under one inside it.
    used: Use,
    /// Something visible is painted with this one as the innermost.
    direct: Cell<bool>,
    /// The one around it was `direct` already when this one was set.
    after_visible: bool,
    /// Something else that stays is placed by exactly this matrix.
    pinned: bool,
}

enum What {
    /// `cm`, and where it is in the output.
    Matrix {
        at: Range<usize>,
        /// Its numbers, with those of the ones that were multiplied into it.
        numbers: Option<[f64; 6]>,
        joined: bool,
    },
    /// The operators of a clip path; none for text that cuts. `plain`: it may stay over visible
    /// content, because it was not made by hidden content or its shape tells nothing.
    Clip {
        path: Vec<Range<usize>>,
        plain: bool,
    },
}

/// The shape of a path as far as it matters here: whether it is a plain one.
#[derive(Default)]
pub struct Outline {
    points: usize,
    start: Option<(f64, f64)>,
    at: Option<(f64, f64)>,
    /// It has a curve or a line that is neither level nor upright.
    slanted: bool,
}

impl Outline {
    fn line_to(&mut self, to: Option<(f64, f64)>) {
        let straight = |(a, b): ((f64, f64), (f64, f64))| a.0 == b.0 || a.1 == b.1;
        self.slanted |= !self.at.zip(to).is_some_and(straight);
        self.at = to;
    }

    /// An open part is closed by a straight line.
    fn close(&mut self) {
        if self.at.is_some() {
            self.line_to(self.start);
        }
    }

    fn add(&mut self, op: &Op) {
        match &op.name[..] {
            b"m" | b"l" => {
                let to = op.numbers::<2>().map(|[x, y]| (x, y));
                self.slanted |= to.is_none();
                self.points += 1;
                if op.name == b"l" {
                    self.line_to(to);
                } else {
                    self.close();
                    (self.start, self.at) = (to, to);
                }
            }
            b"re" => {
                self.close();
                let corner = op.numbers::<4>().map(|[x, y, ..]| (x, y));
                self.slanted |= corner.is_none();
                self.points += 4;
                (self.start, self.at) = (corner, corner);
            }
            b"h" => self.close(),
            b"W" | b"W*" => {}
            _ => self.slanted = true,
        }
    }

    fn into_plain(mut self) -> bool {
        self.close();
        !self.slanted && self.points <= MAX_POINTS
    }
}

/// The path that is not painted yet.
#[derive(Default)]
pub struct Path {
    ops: Vec<Range<usize>>,
    outline: Outline,
    /// A part of it was made in a hidden span.
    pub hidden: bool,
    clips: bool,
}

impl Run<'_, '_> {
    /// `true`: `op` was an operator for paths.
    pub fn path_operator(&mut self, op: &Op) -> bool {
        let (fill, stroke) = match &op.name[..] {
            b"m" | b"l" | b"c" | b"v" | b"y" | b"h" | b"re" | b"W" | b"W*" => {
                let at = self.out.len();
                self.keep(op);
                self.path.ops.push(at..self.out.len());
                self.path.outline.add(op);
                self.path.hidden |= self.hidden();
                self.path.clips |= op.name[0] == b'W';
                return true;
            }
            b"n" => (false, false),
            b"f" | b"F" | b"f*" => (true, false),
            b"S" | b"s" => (false, true),
            b"B" | b"B*" | b"b" | b"b*" => (true, true),
            _ => return false,
        };
        let paints = fill || stroke;
        let hidden = self.hidden();
        if paints {
            let with = Needs {
                fill,
                stroke,
                font: false,
            };
            self.paint(hidden, with);
        }
        let mut path = std::mem::take(&mut self.path);
        if !hidden && (paints || !path.hidden) {
            let at = self.out.len();
            self.keep(op);
            // A clip path that nothing paints goes when only hidden content was painted under it.
            // One that is painted as well stays with its path.
            if path.clips && !paints {
                path.ops.push(at..self.out.len());
                let clip = What::Clip {
                    path: path.ops,
                    plain: true,
                };
                self.enter(clip, false);
            }
            return true;
        }
        if path.clips {
            self.trouble |= !op.operands.is_empty();
            let at = self.out.len();
            self.write("n\n");
            path.ops.push(at..self.out.len());
            self.changed = true;
            self.cut(path.ops, path.outline.into_plain());
        } else {
            self.drop_path(path);
        }
        if paints {
            self.lose();
        }
        true
    }

    pub fn drop_path(&mut self, path: Path) {
        self.changed = true;
        let ops = path.ops.into_iter();
        self.patches.extend(ops.map(|at| (at, Vec::new())));
    }

    /// Hidden content cuts what comes after it.
    pub fn cut(&mut self, path: Vec<Range<usize>>, plain: bool) {
        self.enter(What::Clip { path, plain }, true);
    }

    pub fn matrix(&mut self, op: &Op) {
        let at = self.out.len();
        self.keep(op);
        // Readers do not agree on the matrix of a path that is being made.
        let in_path = !self.path.ops.is_empty();
        if in_path {
            self.pin();
        }
        let what = What::Matrix {
            at: at..self.out.len(),
            numbers: op.numbers::<6>(),
            joined: false,
        };
        self.enter(what, self.hidden());
        if in_path {
            self.pin();
        }
    }

    fn pin(&mut self) {
        if let Some(frame) = self.state.frame {
            self.frames[frame].pinned = true;
        }
    }

    fn enter(&mut self, what: What, in_hidden: bool) {
        let outer = self.state.frame;
        let around = outer.map(|outer| &self.frames[outer]);
        // After hidden content it may be a step from there, whatever was painted before.
        let after_hidden = around.is_some_and(|around| around.used.is(true));
        let after_visible = around.is_some_and(|around| around.direct.get());
        self.frames.push(Frame {
            outer,
            what,
            affected: in_hidden || after_hidden,
            used: Use::default(),
            direct: Cell::new(false),
            after_visible,
            pinned: false,
        });
        self.state.frame = Some(self.frames.len() - 1);
    }

    /// Something is painted under all that is in effect now.
    pub fn note_frames(&self, hidden: bool) {
        let mut at = self.state.frame;
        if let Some(frame) = at.filter(|_| !hidden) {
            self.frames[frame].direct.set(true);
        }
        while let Some(frame) = at.map(|at| &self.frames[at]) {
            // Then those around it know it too.
            if frame.used.is(hidden) {
                break;
            }
            frame.used.note(hidden);
            at = frame.outer;
        }
    }

    /// What becomes of the matrices and clip paths. Those around one come before it in the list.
    pub fn settle_frames(&mut self) {
        let mut frames = std::mem::take(&mut self.frames);
        // A soft mask is placed by the matrix of the moment it was chosen.
        for (frame, choice) in std::mem::take(&mut self.masks) {
            frames[frame].pinned |= choice.masks_visible();
        }
        // How many of those directly inside lead to something visible, and the last of them.
        let mut inside = vec![(0_usize, 0_usize); frames.len()];
        for (at, frame) in frames.iter().enumerate() {
            if let Some(outer) = frame.outer.filter(|_| frame.used.is(false)) {
                inside[outer] = (inside[outer].0 + 1, at);
            }
        }
        for at in 0..frames.len() {
            let frame = &frames[at];
            let (visible, pinned) = (frame.used.is(false), frame.pinned);
            let around = frame.outer.filter(|_| !frame.after_visible);
            let affected = frame.affected
                || frame.used.is(true)
                || around.is_some_and(|outer| frames[outer].affected);
            frames[at].affected = affected;
            let (count, only) = inside[at];
            let joins = affected && count == 1 && !frames[at].direct.get() && !pinned;
            if joins && self.join(&mut frames, at, only) {
                continue;
            }
            match &mut frames[at].what {
                What::Matrix { at, .. } if affected && !visible && !pinned => {
                    self.patches.push((at.clone(), Vec::new()));
                }
                What::Matrix {
                    at,
                    numbers: Some(numbers),
                    joined: true,
                } => {
                    // The shortest text that is read as the same 32 bit number.
                    let line =
                        format!("{} cm\n", numbers.map(|v| (v as f32).to_string()).join(" "));
                    self.patches.push((at.clone(), line.into_bytes()));
                }
                What::Clip { path, .. } if affected && !visible => {
                    let path = std::mem::take(path).into_iter();
                    self.patches.extend(path.map(|at| (at, Vec::new())));
                }
                What::Clip { plain: false, .. } if visible => {
                    self.done.refusals.insert(Reason::Clip);
                }
                _ => {}
            }
        }
    }

    /// The matrix `outer` goes and is multiplied into `inner`; `false`: they are not two matrices
    /// with a product that can be written.
    fn join(&mut self, frames: &mut [Frame], outer: usize, inner: usize) -> bool {
        let (before, after) = frames.split_at_mut(inner);
        let What::Matrix {
            at,
            numbers: Some(m),
            ..
        } = &before[outer].what
        else {
            return false;
        };
        let inner = &mut after[0];
        let What::Matrix {
            numbers: Some(n),
            joined,
            ..
        } = &mut inner.what
        else {
            return false;
        };
        // Row vectors: the inner one is applied first. In 32 bit, as readers do it, or the edge of a
        // rectangle that is moved to whole pixels could go to the next one.
        let (m, n32) = (m.map(|v| v as f32), n.map(|v| v as f32));
        let row = |x: f32, y: f32| [x * m[0] + y * m[2], x * m[1] + y * m[3]];
        let ([a, b], [c, d], [e, f]) = (
            row(n32[0], n32[1]),
            row(n32[2], n32[3]),
            row(n32[4], n32[5]),
        );
        let product = [a, b, c, d, e + m[4], f + m[5]].map(f64::from);
        if !product.iter().all(|v| v.abs() <= MAX_PRODUCT) {
            return false;
        }
        (*n, *joined) = (product, true);
        inner.affected = true;
        self.patches.push((at.clone(), Vec::new()));
        true
    }
}
