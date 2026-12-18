use super::*;

fn item(title: &str, page: Option<usize>, children: Vec<OutlineItem>) -> OutlineItem {
    OutlineItem {
        title: title.into(),
        page,
        children,
        ..OutlineItem::default()
    }
}

/// 0 Chapter 1 (1 Section A (2 Detail), 3 Section B), 4 Chapter 2, 5 Appendix.
fn tree() -> Vec<OutlineItem> {
    vec![
        item(
            "Chapter 1",
            Some(0),
            vec![
                item("Section A", Some(1), vec![item("Detail", Some(2), vec![])]),
                item("Section B", Some(3), vec![]),
            ],
        ),
        item("Chapter 2", Some(4), vec![]),
        item("Appendix", None, vec![]),
    ]
}

fn ids(rows: &[Row<'_>]) -> Vec<usize> {
    rows.iter().map(|r| r.id).collect()
}

#[test]
fn collapsed_tree_shows_the_top_level_only() {
    let t = tree();
    let rows = visible_rows(&t, &HashSet::new(), "");
    assert_eq!(ids(&rows), vec![0, 4, 5]);
    assert!(rows[0].has_children && !rows[0].open);
    assert!(!rows[1].has_children);
}

#[test]
fn opening_a_branch_shows_its_children_and_ids_stay_stable() {
    let t = tree();
    let rows = visible_rows(&t, &HashSet::from([0]), "");
    assert_eq!(ids(&rows), vec![0, 1, 3, 4, 5]);
    assert_eq!(rows[1].depth, 1);
    // "Detail" (2) stays hidden while "Section A" (1) is closed; ids after it did not move.
    let rows = visible_rows(&t, &HashSet::from([0, 1]), "");
    assert_eq!(ids(&rows), vec![0, 1, 2, 3, 4, 5]);
    assert_eq!(rows[2].depth, 2);
    // An open mark on a bookmark without children means nothing.
    let rows = visible_rows(&t, &HashSet::from([4]), "");
    assert!(!rows[1].open);
}

#[test]
fn expand_all_opens_every_branch() {
    let t = tree();
    let all = branch_ids(&t);
    assert_eq!(all, HashSet::from([0, 1]));
    assert_eq!(visible_rows(&t, &all, "").len(), 6);
}

#[test]
fn the_filter_keeps_matches_and_their_parents_without_touching_the_open_set() {
    let t = tree();
    let open = HashSet::new();
    let rows = visible_rows(&t, &open, "  DETAIL ");
    assert_eq!(ids(&rows), vec![0, 1, 2]);
    assert!(rows[0].open && rows[1].open && !rows[2].open);
    assert!(!rows[2].has_children);
    let rows = visible_rows(&t, &open, "chapter");
    assert_eq!(
        ids(&rows),
        vec![0, 4],
        "matching parents do not drag in their children"
    );
    assert!(!rows[0].has_children, "so no arrow that opens nothing");
    assert!(visible_rows(&t, &open, "zzz").is_empty());
    assert_eq!(visible_rows(&t, &open, "   ").len(), 3, "blank = no filter");
}

#[test]
fn the_current_bookmark_is_the_last_one_in_document_order_not_after_the_page() {
    let t = tree(); // ids: 0 p0, 1 p1, 2 p2, 3 p3, 4 p4, 5 no page
    assert_eq!(current_bookmark(&t, 0), Some(0));
    assert_eq!(current_bookmark(&t, 1), Some(1));
    assert_eq!(current_bookmark(&t, 2), Some(2));
    assert_eq!(current_bookmark(&t, 3), Some(3));
    assert_eq!(
        current_bookmark(&t, 99),
        Some(4),
        "the bookmark without a page is skipped"
    );
    assert_eq!(current_bookmark(&[], 5), None);
}

#[test]
fn nothing_is_current_before_the_first_bookmark() {
    let t = vec![item("Late", Some(3), vec![])];
    assert_eq!(current_bookmark(&t, 2), None);
    assert_eq!(current_bookmark(&t, 3), Some(0));
    let only_blank = vec![item("Web", None, vec![item("Also", None, vec![])])];
    assert_eq!(current_bookmark(&only_blank, 9), None);
}

#[test]
fn document_order_wins_over_page_order_and_the_later_one_on_the_same_page() {
    // 0 A p5, 1 A1 (child of A) p2 - an earlier page than its parent, 2 B p5, 3 C p5, 4 D p9
    let t = vec![
        item("A", Some(5), vec![item("A1", Some(2), vec![])]),
        item("B", Some(5), vec![]),
        item("C", Some(5), vec![]),
        item("D", Some(9), vec![]),
    ];
    // Page 2: only A1 qualifies (A is on page 5), although its parent comes first.
    assert_eq!(current_bookmark(&t, 2), Some(1));
    // Page 5: A, A1, B and C qualify; C is the last in the walk (the later one wins).
    assert_eq!(current_bookmark(&t, 5), Some(3));
    assert_eq!(current_bookmark(&t, 6), Some(3));
    assert_eq!(current_bookmark(&t, 9), Some(4));
}

#[test]
fn ancestors_lead_to_the_bookmark_outermost_first() {
    let t = tree();
    assert_eq!(ancestors(&t, 2), vec![0, 1]);
    assert_eq!(ancestors(&t, 3), vec![0]);
    assert!(ancestors(&t, 0).is_empty());
    assert!(ancestors(&t, 4).is_empty());
    assert!(ancestors(&t, 77).is_empty());
}

#[test]
fn following_expands_and_scrolls_only_when_the_current_bookmark_changes() {
    let t = tree();
    let mut f = BookmarkFollow::default();
    let mut open = HashSet::new();
    f.update(&t, &mut open, 2);
    assert_eq!(f.current, Some(2));
    assert_eq!(open, HashSet::from([0, 1]));
    assert!(std::mem::take(&mut f.scroll));
    // The user collapses; the same page does not fight it, nor does a page of the same bookmark.
    open.clear();
    f.update(&t, &mut open, 2);
    assert!(open.is_empty() && !f.scroll);
    // A page that has the same current bookmark again changes nothing either.
    f.update(&t, &mut open, 2);
    assert!(open.is_empty() && !f.scroll);
    // Scrolling on to another bookmark follows again.
    f.update(&t, &mut open, 3);
    assert_eq!(f.current, Some(3));
    assert_eq!(open, HashSet::from([0]));
    assert!(f.scroll);
}

#[test]
fn a_click_that_the_view_never_follows_does_not_freeze_the_pane() {
    let t = tree();
    let mut open = HashSet::new();
    // The view went to another page than the bookmark's (e.g. the target was clamped).
    let mut f = BookmarkFollow::default();
    f.clicked(&t, &mut open, 3, 0);
    f.update(&t, &mut open, 4);
    assert_eq!(f.current, Some(4));
    let mut f = BookmarkFollow::default();
    f.clicked(&t, &mut open, 99, 0);
    f.update(&t, &mut open, 4);
    assert_eq!(f.current, Some(4));
    // The view was already on the page of the bookmark: nothing to hold.
    let mut f = BookmarkFollow::default();
    f.clicked(&t, &mut open, 3, 3);
    assert_eq!((f.current, f.click), (Some(3), None));
}

#[test]
fn clicking_a_collapsed_parent_opens_the_child_that_wins_the_page() {
    // Chapter (p5) and its first section (p5): the section comes later, so it is current.
    let t = vec![item(
        "Chapter",
        Some(5),
        vec![item("Section", Some(5), vec![])],
    )];
    let mut f = BookmarkFollow::default();
    let mut open = HashSet::new();
    f.clicked(&t, &mut open, 5, 0);
    assert_eq!(f.current, Some(1));
    assert_eq!(
        open,
        HashSet::from([0]),
        "so the highlighted row is visible"
    );
    assert!(!f.scroll);
}

#[test]
fn a_click_keeps_its_highlight_until_the_view_got_there() {
    let t = tree();
    let mut f = BookmarkFollow::default();
    let mut open = HashSet::new();
    f.update(&t, &mut open, 0);
    f.scroll = false;
    // Click "Section B" (page 3) while the view still shows page 0.
    f.clicked(&t, &mut open, 3, 0);
    assert_eq!(f.current, Some(3));
    f.update(&t, &mut open, 0);
    assert_eq!(f.current, Some(3), "the view has not moved yet");
    f.update(&t, &mut open, 3);
    assert_eq!(
        (f.current, f.scroll),
        (Some(3), false),
        "arrived, no scroll"
    );
    f.update(&t, &mut open, 4);
    assert_eq!(f.current, Some(4), "and it follows again");
}

#[test]
fn an_empty_outline_has_no_rows() {
    assert!(visible_rows(&[], &HashSet::new(), "").is_empty());
    assert!(branch_ids(&[]).is_empty());
}
