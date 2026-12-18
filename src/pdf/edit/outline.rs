//! The outline (bookmarks) as the edit session keeps it (#94): a tree whose page targets are page
//! **slots** of the session, so moving, turning, inserting and undoing a delete of pages keep every
//! bookmark on its page. The tree operations of the Bookmarks pane are pure functions here; the
//! lopdf side (reading the file, writing the update) is in `outline_io.rs`.

use super::PageId;

/// The part of a destination after the page (`/XYZ left top zoom`, `/Fit` …), in the **user
/// space** of the page as the file has it. `None` is `null` (keep the current value).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DestView {
    Xyz {
        left: Option<f32>,
        top: Option<f32>,
        zoom: Option<f32>,
    },
    Fit,
    FitH(Option<f32>),
    FitV(Option<f32>),
    FitR([f32; 4]),
    FitB,
    FitBH(Option<f32>),
    FitBV(Option<f32>),
}

impl DestView {
    /// The top edge the view asks for (user space), when it names one.
    pub fn top(&self) -> Option<f32> {
        match *self {
            Self::Xyz { top, .. } | Self::FitH(top) | Self::FitBH(top) => top,
            Self::FitR(r) => Some(r[3]),
            _ => None,
        }
    }

    /// The left edge the view asks for (user space), when it names one.
    pub fn left(&self) -> Option<f32> {
        match *self {
            Self::Xyz { left, .. } | Self::FitV(left) | Self::FitBV(left) => left,
            Self::FitR(r) => Some(r[0]),
            _ => None,
        }
    }

    /// The zoom (1.0 = 100 %) the view asks for.
    pub fn zoom(&self) -> Option<f32> {
        match *self {
            Self::Xyz { zoom, .. } => zoom.filter(|z| z.is_finite() && *z > 0.0),
            _ => None,
        }
    }
}

/// Where a bookmark leads.
#[derive(Clone, Debug, PartialEq)]
pub enum OutlineTarget {
    /// A page of the document (its slot in the session) and the view on it.
    Page { slot: PageId, view: DestView },
    /// A new target given as a place of the page **as shown** (`y` in view points from the top):
    /// the session turns it into a `Page` target with an `/XYZ` view (inherit zoom).
    At { slot: PageId, y: f32 },
    /// An action this program does not change (web address, launch, script, named action …): the
    /// item keeps it as the file has it.
    Kept,
    /// No target (or one that cannot be resolved).
    None,
}

/// A bookmark. `origin` is the object it was read from: rewriting the outline starts from that
/// dictionary, so colour, style and unknown keys survive.
#[derive(Clone, Debug, PartialEq)]
pub struct OutlineNode {
    pub title: String,
    /// Its children are shown (a positive `/Count`).
    pub open: bool,
    pub target: OutlineTarget,
    pub origin: Option<(u32, u16)>,
    pub children: Vec<OutlineNode>,
}

impl OutlineNode {
    pub fn new(title: impl Into<String>, target: OutlineTarget) -> Self {
        Self {
            title: title.into(),
            open: false,
            target,
            origin: None,
            children: Vec::new(),
        }
    }
}

/// An edit of the outline: `base` is what the file has, `before` / `after` the trees around the
/// change (undo applies `before`).
#[derive(Clone, Debug, PartialEq)]
pub struct OutlineChange {
    pub base: Vec<OutlineNode>,
    pub before: Vec<OutlineNode>,
    pub after: Vec<OutlineNode>,
}

/// The longest title kept: a title is one line in every reader.
pub const MAX_TITLE: usize = 1000;

/// A title as it is written: one line, blanks at the ends dropped, bounded.
pub fn clean_title(title: &str) -> String {
    let one: String = title.split_whitespace().collect::<Vec<_>>().join(" ");
    one.chars().take(MAX_TITLE).collect()
}

/// The way to a bookmark: the index at each level.
pub type Path = [usize];

fn node_at_mut<'a>(tree: &'a mut [OutlineNode], path: &Path) -> Option<&'a mut OutlineNode> {
    let (&first, rest) = path.split_first()?;
    let node = tree.get_mut(first)?;
    if rest.is_empty() {
        Some(node)
    } else {
        node_at_mut(&mut node.children, rest)
    }
}

/// The list a bookmark is in (`parent` = the path of its parent, empty for the top level).
fn list_mut<'a>(tree: &'a mut Vec<OutlineNode>, parent: &Path) -> Option<&'a mut Vec<OutlineNode>> {
    if parent.is_empty() {
        Some(tree)
    } else {
        node_at_mut(tree, parent).map(|n| &mut n.children)
    }
}

/// What a tree operation gives: the new tree and the path of the bookmark to select.
pub type Edited = (Vec<OutlineNode>, Vec<usize>);

/// An operation of the Bookmarks pane. Each one is pure: [`apply`] returns the new tree, or
/// `None` when it cannot be done (a path that does not exist, nothing to move to).
#[derive(Clone, Debug, PartialEq)]
pub enum TreeOp {
    /// A new bookmark after `after` (at the end of the top level when `None`).
    Add {
        after: Option<Vec<usize>>,
        node: OutlineNode,
    },
    /// A new bookmark that becomes the one at `path` (the others from there on move down); the
    /// parent is opened so it can be seen. Used when the place follows from where the bookmark
    /// leads (#140).
    Insert {
        path: Vec<usize>,
        node: OutlineNode,
    },
    /// A new bookmark as the last child of `parent`.
    AddChild {
        parent: Vec<usize>,
        node: OutlineNode,
    },
    Rename {
        path: Vec<usize>,
        title: String,
    },
    Delete {
        path: Vec<usize>,
    },
    MoveUp {
        path: Vec<usize>,
    },
    MoveDown {
        path: Vec<usize>,
    },
    /// Becomes the last child of the bookmark before it.
    Indent {
        path: Vec<usize>,
    },
    /// Goes up a level, right after its parent.
    Outdent {
        path: Vec<usize>,
    },
    /// Drag and drop: `to` is the place in the tree **as shown** (the bookmark still in it) where
    /// the bookmark goes: the parent and the index in its list.
    MoveTo {
        from: Vec<usize>,
        to: Vec<usize>,
    },
    SetTarget {
        path: Vec<usize>,
        target: OutlineTarget,
    },
    /// A whole new outline (imported, generated, Delete All).
    Replace(Vec<OutlineNode>),
}

/// Applies `op` to `tree`.
pub fn apply(tree: &[OutlineNode], op: &TreeOp) -> Option<Edited> {
    let mut t = tree.to_vec();
    let at = match op {
        TreeOp::Add { after, node } => {
            let mut node = node.clone();
            node.title = clean_title(&node.title);
            match after {
                None => {
                    t.push(node);
                    vec![t.len() - 1]
                }
                Some(path) => {
                    let (&last, parent) = path.split_last()?;
                    let list = list_mut(&mut t, parent)?;
                    if last >= list.len() {
                        return None;
                    }
                    list.insert(last + 1, node);
                    let mut at = parent.to_vec();
                    at.push(last + 1);
                    at
                }
            }
        }
        TreeOp::Insert { path, node } => {
            let mut node = node.clone();
            node.title = clean_title(&node.title);
            let (&index, parent) = path.split_last()?;
            if !parent.is_empty() {
                node_at_mut(&mut t, parent)?.open = true;
            }
            let list = list_mut(&mut t, parent)?;
            if index > list.len() {
                return None;
            }
            list.insert(index, node);
            path.clone()
        }
        TreeOp::AddChild { parent, node } => {
            let mut node = node.clone();
            node.title = clean_title(&node.title);
            let p = node_at_mut(&mut t, parent)?;
            p.children.push(node);
            p.open = true;
            let mut at = parent.clone();
            at.push(p.children.len() - 1);
            at
        }
        TreeOp::Rename { path, title } => {
            node_at_mut(&mut t, path)?.title = clean_title(title);
            path.clone()
        }
        TreeOp::Delete { path } => {
            let (&last, parent) = path.split_last()?;
            let list = list_mut(&mut t, parent)?;
            if last >= list.len() {
                return None;
            }
            list.remove(last);
            // The one after it is selected, else the one before, else the parent.
            let mut at = parent.to_vec();
            if last < list.len() {
                at.push(last);
            } else if last > 0 {
                at.push(last - 1);
            }
            at
        }
        TreeOp::MoveUp { path } => {
            let (&last, parent) = path.split_last()?;
            let list = list_mut(&mut t, parent)?;
            if last == 0 || last >= list.len() {
                return None;
            }
            list.swap(last, last - 1);
            let mut at = parent.to_vec();
            at.push(last - 1);
            at
        }
        TreeOp::MoveDown { path } => {
            let (&last, parent) = path.split_last()?;
            let list = list_mut(&mut t, parent)?;
            if last + 1 >= list.len() {
                return None;
            }
            list.swap(last, last + 1);
            let mut at = parent.to_vec();
            at.push(last + 1);
            at
        }
        TreeOp::Indent { path } => {
            let (&last, parent) = path.split_last()?;
            let list = list_mut(&mut t, parent)?;
            if last == 0 || last >= list.len() {
                return None;
            }
            let node = list.remove(last);
            let before = &mut list[last - 1];
            before.children.push(node);
            before.open = true;
            let mut at = parent.to_vec();
            at.push(last - 1);
            at.push(before.children.len() - 1);
            at
        }
        TreeOp::Outdent { path } => {
            let (&last, parent) = path.split_last()?;
            let (&parent_index, grand) = parent.split_last()?;
            let node = {
                let list = list_mut(&mut t, parent)?;
                if last >= list.len() {
                    return None;
                }
                list.remove(last)
            };
            let list = list_mut(&mut t, grand)?;
            list.insert(parent_index + 1, node);
            let mut at = grand.to_vec();
            at.push(parent_index + 1);
            at
        }
        TreeOp::MoveTo { from, to } => {
            // Not into itself or one of its own descendants.
            if to.len() > from.len() && to[..from.len()] == from[..] {
                return None;
            }
            let to = &drop_path(from, to);
            let (&last, parent) = from.split_last()?;
            let node = {
                let list = list_mut(&mut t, parent)?;
                if last >= list.len() {
                    return None;
                }
                list.remove(last)
            };
            // `to` names the place in the tree without the node.
            let (&index, to_parent) = to.split_last()?;
            let list = list_mut(&mut t, to_parent)?;
            if index > list.len() {
                return None;
            }
            list.insert(index, node);
            if let Some(p) = (!to_parent.is_empty())
                .then(|| node_at_mut(&mut t, to_parent))
                .flatten()
            {
                p.open = true;
            }
            to.clone()
        }
        TreeOp::SetTarget { path, target } => {
            node_at_mut(&mut t, path)?.target = target.clone();
            path.clone()
        }
        TreeOp::Replace(tree) => {
            t = tree.clone();
            if t.is_empty() { Vec::new() } else { vec![0] }
        }
    };
    Some((t, at))
}

/// The place `to` of the tree as shown, once `from` was taken out of it.
fn drop_path(from: &Path, to: &Path) -> Vec<usize> {
    let mut to = to.to_vec();
    let (&last, parent) = from.split_last().unwrap_or((&0, &[]));
    // A later sibling of `from` (or something inside one) moves up by one.
    if to.len() > parent.len() && to[..parent.len()] == parent[..] && to[parent.len()] > last {
        to[parent.len()] -= 1;
    }
    to
}

/// How many bookmarks are shown below `node` when it is open: its children and, for each open
/// child, what is shown below that one (the absolute value of `/Count`).
pub fn shown_below(node: &OutlineNode) -> usize {
    node.children
        .iter()
        .map(|c| 1 + if c.open { shown_below(c) } else { 0 })
        .sum()
}

/// The `/Count` of an item: positive when open, negative when closed, `None` without children.
pub fn count_of(node: &OutlineNode) -> Option<i64> {
    if node.children.is_empty() {
        return None;
    }
    let n = shown_below(node) as i64;
    Some(if node.open { n } else { -n })
}

/// The `/Count` of the `/Outlines` dictionary: every bookmark shown with all open ones expanded.
pub fn root_count(tree: &[OutlineNode]) -> i64 {
    tree.iter()
        .map(|n| 1 + if n.open { shown_below(n) as i64 } else { 0 })
        .sum()
}

/// Every page slot the tree points at (for the check against deleted pages).
pub fn slots(tree: &[OutlineNode], out: &mut Vec<PageId>) {
    for node in tree {
        if let OutlineTarget::Page { slot, .. } | OutlineTarget::At { slot, .. } = node.target {
            out.push(slot);
        }
        slots(&node.children, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(title: &str, children: Vec<OutlineNode>) -> OutlineNode {
        OutlineNode {
            children,
            ..OutlineNode::new(title, OutlineTarget::None)
        }
    }

    fn titles(tree: &[OutlineNode]) -> String {
        tree.iter()
            .map(|n| {
                if n.children.is_empty() {
                    n.title.clone()
                } else {
                    format!("{}({})", n.title, titles(&n.children))
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// A(a1 a2) B C
    fn tree() -> Vec<OutlineNode> {
        vec![
            n("A", vec![n("a1", vec![]), n("a2", vec![])]),
            n("B", vec![]),
            n("C", vec![]),
        ]
    }

    fn run(op: TreeOp) -> Option<(String, Vec<usize>)> {
        apply(&tree(), &op).map(|(t, at)| (titles(&t), at))
    }

    #[test]
    fn inserting_at_a_path() {
        let node = || OutlineNode::new("New", OutlineTarget::None);
        let at = |path: Vec<usize>| run(TreeOp::Insert { path, node: node() });
        assert_eq!(at(vec![0]), Some(("New A(a1 a2) B C".into(), vec![0])));
        assert_eq!(at(vec![3]), Some(("A(a1 a2) B C New".into(), vec![3])));
        assert_eq!(
            at(vec![0, 0]),
            Some(("A(New a1 a2) B C".into(), vec![0, 0]))
        );
        assert_eq!(
            at(vec![0, 2]),
            Some(("A(a1 a2 New) B C".into(), vec![0, 2]))
        );
        assert_eq!(at(vec![4]), None);
        assert_eq!(at(vec![1, 0]).map(|r| r.1), Some(vec![1, 0]));
        assert_eq!(at(vec![5, 0]), None);
        // The parent is opened, the title cleaned.
        let (t, _) = apply(
            &tree(),
            &TreeOp::Insert {
                path: vec![0, 0],
                node: OutlineNode::new(" a \n b ", OutlineTarget::None),
            },
        )
        .unwrap();
        assert!(t[0].open);
        assert_eq!(t[0].children[0].title, "a b");
    }

    #[test]
    fn adding_renaming_and_deleting() {
        let node = || OutlineNode::new("  New\n one ", OutlineTarget::None);
        assert_eq!(
            run(TreeOp::Add {
                after: Some(vec![0, 0]),
                node: node()
            }),
            Some(("A(a1 New one a2) B C".into(), vec![0, 1]))
        );
        assert_eq!(
            run(TreeOp::Add {
                after: None,
                node: node()
            }),
            Some(("A(a1 a2) B C New one".into(), vec![3]))
        );
        assert_eq!(
            run(TreeOp::AddChild {
                parent: vec![1],
                node: node()
            }),
            Some(("A(a1 a2) B(New one) C".into(), vec![1, 0]))
        );
        assert_eq!(
            run(TreeOp::Rename {
                path: vec![0, 1],
                title: "x".into()
            }),
            Some(("A(a1 x) B C".into(), vec![0, 1]))
        );
        assert_eq!(
            run(TreeOp::Delete { path: vec![0, 1] }),
            Some(("A(a1) B C".into(), vec![0, 0]))
        );
        assert_eq!(
            run(TreeOp::Delete { path: vec![0] }),
            Some(("B C".into(), vec![0]))
        );
        assert_eq!(run(TreeOp::Delete { path: vec![7] }), None);
        assert_eq!(
            run(TreeOp::Rename {
                path: vec![0, 5],
                title: "x".into()
            }),
            None
        );
    }

    #[test]
    fn moving_indenting_and_outdenting() {
        assert_eq!(
            run(TreeOp::MoveUp { path: vec![1] }),
            Some(("B A(a1 a2) C".into(), vec![0]))
        );
        assert_eq!(run(TreeOp::MoveUp { path: vec![0, 0] }), None);
        assert_eq!(
            run(TreeOp::MoveDown { path: vec![0, 0] }),
            Some(("A(a2 a1) B C".into(), vec![0, 1]))
        );
        assert_eq!(run(TreeOp::MoveDown { path: vec![2] }), None);
        assert_eq!(
            run(TreeOp::Indent { path: vec![1] }),
            Some(("A(a1 a2 B) C".into(), vec![0, 2]))
        );
        assert_eq!(run(TreeOp::Indent { path: vec![0] }), None);
        assert_eq!(
            run(TreeOp::Outdent { path: vec![0, 0] }),
            Some(("A(a2) a1 B C".into(), vec![1]))
        );
        assert_eq!(run(TreeOp::Outdent { path: vec![1] }), None);
        // Indenting opens the new parent so the bookmark stays in view.
        let (t, _) = apply(&tree(), &TreeOp::Indent { path: vec![2] }).unwrap();
        assert!(t[1].open);
    }

    #[test]
    fn drag_and_drop() {
        // C to the front.
        assert_eq!(
            run(TreeOp::MoveTo {
                from: vec![2],
                to: vec![0]
            }),
            Some(("C A(a1 a2) B".into(), vec![0]))
        );
        // A into B (B is at 0 once A is out).
        assert_eq!(
            run(TreeOp::MoveTo {
                from: vec![0],
                to: vec![1, 0]
            }),
            Some(("B(A(a1 a2)) C".into(), vec![0, 0]))
        );
        // Not into itself; a place right after itself is where it is.
        assert_eq!(
            run(TreeOp::MoveTo {
                from: vec![0],
                to: vec![0, 1]
            }),
            None
        );
        assert_eq!(
            run(TreeOp::MoveTo {
                from: vec![0, 0],
                to: vec![0, 2]
            }),
            Some(("A(a2 a1) B C".into(), vec![0, 1]))
        );
        assert_eq!(drop_path(&[0, 0], &[0, 2]), vec![0, 1]);
        assert_eq!(drop_path(&[0, 1], &[0, 0]), vec![0, 0]);
        assert_eq!(drop_path(&[0], &[2, 0]), vec![1, 0]);
        assert_eq!(drop_path(&[1], &[0, 3]), vec![0, 3]);
    }

    #[test]
    fn counts_follow_what_is_open() {
        let mut t = tree();
        // Closed A: -2; nothing else has children.
        assert_eq!(count_of(&t[0]), Some(-2));
        assert_eq!(count_of(&t[1]), None);
        assert_eq!(root_count(&t), 3);
        t[0].open = true;
        assert_eq!(count_of(&t[0]), Some(2));
        assert_eq!(root_count(&t), 5);
        // A closed grandchild counts once, its own children not.
        t[0].children[0].children = vec![n("deep", vec![])];
        assert_eq!(count_of(&t[0]), Some(2));
        assert_eq!(count_of(&t[0].children[0]), Some(-1));
        t[0].children[0].open = true;
        assert_eq!(count_of(&t[0]), Some(3));
        assert_eq!(root_count(&t), 6);
    }

    #[test]
    fn titles_are_one_bounded_line() {
        assert_eq!(clean_title(" a \t b\r\nc "), "a b c");
        assert_eq!(clean_title(&"x".repeat(5000)).len(), MAX_TITLE);
    }
}
