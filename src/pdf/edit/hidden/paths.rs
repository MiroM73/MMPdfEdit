//! Paths, and what is in effect for all that is painted after it: matrices (`cm`) and clip paths
//! (#184). A clip path of hidden content may be the outline of a hidden text, and a matrix the place of
//! a hidden letter. Both go unless something visible is painted under them.

use std::ops::Range;

use super::Reason;
use super::moves::exact;
use super::needs::Needs;
use super::run::{Run, Use};
use crate::pdf::edit::redact::lexer::Op;

/// The most points of a clip path that stays although hidden content made it: two rectangles.
const MAX_POINTS: usize = 8;

/// Something that counts until the `Q` of its `q`. They are a tree: each knows the one it is under.
pub struct Frame {
    outer: Option<usize>,
    what: What,
    in_hidden: bool,
    used: Use,
}

enum What {
    /// `cm`, and where it is in the output.
    Matrix {
        at: Range<usize>,
        /// Its numbers, with those of hidden ones before it that it stands for.
        numbers: Option<[f64; 6]>,
        joined: bool,
        /// `Run::steps` when it was set.
        step: usize,
    },
    /// The operators of a clip path; none for text that cuts. `plain`: its shape tells nothing.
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
            self.keep(op);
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
        let at = at..self.out.len();
        let hidden = self.hidden();
        let (mut numbers, mut joined) = (op.numbers::<6>(), false);
        // Of hidden ones that follow each other, as those between hidden letters, only the product
        // counts.
        let last = self.state.frame.filter(|_| hidden);
        if let Some(last) = last.map(|last| &mut self.frames[last])
            && let What::Matrix {
                at: before,
                numbers: Some(m),
                step,
                ..
            } = &last.what
            && last.in_hidden
            && *step == self.steps
            && let Some(n) = numbers
        {
            let row = |x: f64, y: f64| [x * m[0] + y * m[2], x * m[1] + y * m[3]];
            let ([a, b], [c, d], [e, f]) = (row(n[0], n[1]), row(n[2], n[3]), row(n[4], n[5]));
            let product = [a, b, c, d, e + m[4], f + m[5]];
            if product.iter().all(|v| v.is_finite()) {
                self.patches.push((before.clone(), Vec::new()));
                (numbers, joined) = (Some(product), true);
                self.state.frame = last.outer;
            }
        }
        let step = self.steps;
        let what = What::Matrix {
            at,
            numbers,
            joined,
            step,
        };
        self.enter(what, hidden);
    }

    fn enter(&mut self, what: What, in_hidden: bool) {
        self.frames.push(Frame {
            outer: self.state.frame,
            what,
            in_hidden,
            used: Use::default(),
        });
        self.state.frame = Some(self.frames.len() - 1);
    }

    /// Something is painted under all that is in effect now.
    pub fn note_frames(&self, hidden: bool) {
        let mut at = self.state.frame;
        while let Some(frame) = at.map(|at| &self.frames[at]) {
            // Then those around it know it too.
            if frame.used.is(hidden) {
                break;
            }
            frame.used.note(hidden);
            at = frame.outer;
        }
    }

    /// What nothing visible is painted under goes.
    pub fn settle_frames(&mut self) {
        for frame in std::mem::take(&mut self.frames) {
            let visible = frame.used.is(false);
            let hidden = frame.in_hidden || frame.used.is(true);
            match frame.what {
                What::Matrix { at, .. } if hidden && !visible => {
                    self.patches.push((at, Vec::new()));
                }
                What::Matrix {
                    at,
                    numbers: Some(numbers),
                    joined: true,
                    ..
                } => {
                    let line = format!("{} cm\n", numbers.map(exact).join(" "));
                    self.patches.push((at, line.into_bytes()));
                }
                What::Clip { path, .. } if !visible => {
                    self.patches
                        .extend(path.into_iter().map(|at| (at, Vec::new())));
                }
                What::Clip { plain: false, .. } => {
                    self.done.refusals.insert(Reason::Clip);
                }
                _ => {}
            }
        }
    }
}
