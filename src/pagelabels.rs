//! Page labels in the user interface (#80): what a page is called ("iii") and which page a typed
//! label or number means. The labels come from the engine, one per page; an empty list means the
//! document has none worth showing (every page is called by its number).

/// What page `page` (0-based) is called.
pub fn label(labels: &[String], page: usize) -> String {
    labels
        .get(page)
        .cloned()
        .unwrap_or_else(|| (page + 1).to_string())
}

/// The page (0-based) that `text` names: a label of the document (exactly, then ignoring case), else
/// a page number (1-based; a number beyond the end is clamped by the caller).
pub fn resolve(labels: &[String], text: &str) -> Option<usize> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    labels
        .iter()
        .position(|l| l == text)
        .or_else(|| labels.iter().position(|l| l.eq_ignore_ascii_case(text)))
        .or_else(|| text.parse::<usize>().ok().map(|n| n.saturating_sub(1)))
}

/// The labels worth keeping: none when no page has a label of its own (the engine answers "" or the
/// plain number for those), else one for every page.
pub fn worth_showing(labels: Vec<Option<String>>) -> Vec<String> {
    let plain =
        |at: usize, l: &Option<String>| l.as_ref().is_none_or(|l| *l == (at + 1).to_string());
    if labels.iter().enumerate().all(|(at, l)| plain(at, l)) {
        return Vec::new();
    }
    labels
        .into_iter()
        .enumerate()
        .map(|(at, l)| l.unwrap_or_else(|| (at + 1).to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roman() -> Vec<String> {
        ["i", "ii", "iii", "1", "2"].map(String::from).to_vec()
    }

    #[test]
    fn a_page_is_called_by_its_label_or_its_number() {
        assert_eq!(label(&roman(), 2), "iii");
        assert_eq!(label(&[], 2), "3");
        assert_eq!(label(&roman(), 9), "10");
    }

    #[test]
    fn a_label_is_found_before_a_number() {
        let labels = roman();
        assert_eq!(resolve(&labels, "iii"), Some(2));
        assert_eq!(resolve(&labels, " III "), Some(2));
        // "2" is the label of the fifth page.
        assert_eq!(resolve(&labels, "2"), Some(4));
        // Not a label: a page number.
        assert_eq!(resolve(&labels, "9"), Some(8));
        assert_eq!(resolve(&labels, "x"), None);
        assert_eq!(resolve(&labels, ""), None);
        assert_eq!(resolve(&[], "4"), Some(3));
        assert_eq!(resolve(&[], "0"), Some(0));
    }

    #[test]
    fn labels_that_say_nothing_new_are_dropped() {
        assert!(worth_showing(vec![None, Some("2".into()), None]).is_empty());
        let kept = worth_showing(vec![Some("i".into()), None, Some("A-1".into())]);
        assert_eq!(kept, ["i", "2", "A-1"]);
    }
}
