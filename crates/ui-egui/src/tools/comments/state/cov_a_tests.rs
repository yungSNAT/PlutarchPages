use super::*;

#[test]
fn select_keys_drops_repeats_and_keeps_the_order_given() {
    let mut v = CommentView::default();
    v.select_keys(&[(0, 1), (0, 2), (0, 1)]);
    assert_eq!(v.selection(), [(0, 1), (0, 2)], "a key given twice is selected once");
    assert_eq!(v.primary(), Some((0, 1)), "the first key leads");
    v.select_keys(&[]);
    assert!(v.selection().is_empty() && v.primary().is_none(), "no keys select nothing");
}

#[test]
fn toggle_adds_a_comment_and_takes_it_out_again() {
    let mut v = CommentView::default();
    v.select_only((0, 1));
    v.toggle((1, 0));
    assert_eq!(v.selection(), [(1, 0), (0, 1)], "the comment toggled in leads");
    v.toggle((1, 0));
    assert_eq!(v.selection(), [(0, 1)]);
    assert!(!v.is_selected((1, 0)));
}
