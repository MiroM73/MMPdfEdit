//! What a signature locks (#188) as sentences: the Signatures and Sign Document windows, the tips over
//! the fields of the form and the status line say it with the same words.

use crate::pdf::field_lock::{Blocked, FieldLock, Restriction};
use crate::t;

/// How many field names are written out.
const NAMES: usize = 20;

fn signature(by: &str) -> String {
    if by.is_empty() {
        t!("signatures.unnamed")
    } else {
        by.to_owned()
    }
}

/// Why a field cannot be filled in or signed.
pub(in crate::app) fn blocked_text(blocked: &Blocked) -> String {
    match blocked {
        Blocked::Field { field, by } => t!("lock.field", field = field, by = signature(by)),
        Blocked::NewField { by } => t!("lock.new_field", by = signature(by)),
        Blocked::NoChanges { by } if by.is_empty() => t!("lock.no_changes_certified"),
        Blocked::NoChanges { by } => t!("lock.no_changes", by = signature(by)),
        Blocked::Unclear => t!("lock.unclear"),
    }
}

/// What a signature locks, a line for each rule; empty when it locks nothing.
pub(in crate::app) fn lock_text(restriction: &Restriction) -> String {
    let names = |names: &std::collections::BTreeSet<String>| {
        let mut text = names
            .iter()
            .take(NAMES)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        if names.len() > NAMES {
            text.push_str(", ");
            text.push_str(&t!("lock.more", count = names.len() - NAMES));
        }
        text
    };
    let mut lines: Vec<String> = restriction
        .locks
        .iter()
        .map(|lock| match lock {
            FieldLock::All => t!("lock.all"),
            FieldLock::Include(list) => t!("lock.include", names = names(list)),
            FieldLock::Exclude(list) => t!("lock.exclude", names = names(list)),
            FieldLock::Unclear => t!("lock.unknown"),
        })
        .collect();
    if let Some(level) = restriction.p {
        let rule = match level {
            1 => t!("signatures.docmdp.1"),
            2 => t!("signatures.docmdp.2"),
            _ => t!("signatures.docmdp.3"),
        };
        lines.push(t!("lock.level", rule = rule));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lock_is_told_with_its_names() {
        let many = (0..25).map(|n| format!("f{n:02}")).collect();
        let text = lock_text(&Restriction {
            locks: vec![
                FieldLock::Include(std::sync::Arc::new(many)),
                FieldLock::All,
            ],
            p: Some(1),
        });
        assert_eq!(text.lines().count(), 3);
        assert!(text.contains("f00, f01") && text.contains("f19") && !text.contains("f20"));
        assert!(lock_text(&Restriction::default()).is_empty());
        let blocked = blocked_text(&Blocked::Field {
            field: "total".into(),
            by: "Buyer".into(),
        });
        assert!(blocked.contains("total") && blocked.contains("Buyer"));
        // The refusal of an edit gives the real reason, and a certification may have no field.
        let refused = |why: Blocked| {
            use crate::pdf::edit::{EditError, FormLock};
            crate::app::edits::message(&EditError::FormLocked(FormLock::Field(why)))
        };
        let closed = |by: &str| refused(Blocked::NoChanges { by: by.into() });
        assert_eq!(refused(Blocked::Unclear), t!("lock.unclear"));
        assert!(closed("Buyer").contains("Buyer"));
        assert_eq!(closed(""), t!("lock.no_changes_certified"));
    }
}
