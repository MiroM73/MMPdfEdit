//! The Review tab (#124): Compare Documents.

use super::*;

pub(super) const REVIEW: &[Command] = &[cmd(
    "review.compare",
    "review.compare",
    "compare",
    Tab::Review,
    "group.compare",
    None,
    two_tabs,
    None,
    Action::CompareDocuments,
)];
