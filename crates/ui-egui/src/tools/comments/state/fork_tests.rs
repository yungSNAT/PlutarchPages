//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;

fn one_page() -> DocInfo {
    DocInfo {
        pages: vec![pdfcraft_render::PageInfo { width: 300.0, height: 400.0, label: String::new(), crop: [0.0, 0.0, 300.0, 400.0], rotation: 0 }],
        ..Default::default()
    }
}

#[test]
fn only_dragged_drawings_settle_and_the_oldest_makes_room() {
    let mut view = CommentView::default();
    view.settle(0.0, 0, CommentTool::Note, &[[0.0, 0.0]]);
    assert!(view.settling.is_empty(), "a note is placed, not dragged");
    for k in 0..=SETTLE_MAX {
        view.settle(0.0, k, CommentTool::Ink, &[[0.0, 0.0], [1.0, 1.0]]);
    }
    assert_eq!(view.settling.len(), SETTLE_MAX);
    assert_eq!(view.settling.first().map(|s| s.page), Some(1), "the first drawing went");
}

#[test]
fn a_document_change_drops_state_for_pages_and_groups_that_went() {
    let mut view = CommentView::default();
    view.member = Some(((0, 0), (0, 1)));
    view.composer = Some(Composer { page: 3, at: [0.0, 0.0], kind: ComposerKind::Note, text: String::new(), focus: false });
    view.gesture = Some(Gesture::Place { xfdf: String::new(), bounds: [0.0; 4], count: 0, outlines: Vec::new() });
    view.document_changed(&one_page());
    assert!(view.member.is_none(), "the group member's group is not selected");
    assert!(view.composer.is_none(), "the note's page is gone");
    assert!(view.gesture.is_some(), "comments being placed don't name a slot");
}

#[test]
fn undo_point_needs_a_drawing_made_of_clicked_points() {
    let mut view = CommentView::default();
    view.gesture = Some(Gesture::Draw { page: 0, tool: CommentTool::Ink, points: vec![[0.0, 0.0], [1.0, 1.0]] });
    assert!(!view.undo_point(), "a freehand line is not drawn point by point");
}

#[test]
fn pop_ups_of_a_comment_that_changed_are_dropped() {
    let mut view = CommentView::default();
    view.popup_reply = Some((0, 0, "unsent".into()));
    view.popup_drag = Some((0, 0, Pos2::ZERO));
    view.popup_resize = Some((0, 0, egui::Vec2::ZERO));
    let before = vec![super::super::fork_tests::annotation("Text", None)];
    let after = vec![super::super::fork_tests::annotation("Square", None)];
    view.popups_after_edit(&before, &after);
    assert!(view.popup_reply.is_none() && view.popup_drag.is_none() && view.popup_resize.is_none());
}

#[test]
fn a_reply_loop_that_never_reaches_the_comment_is_not_in_its_thread() {
    let mut a = super::super::fork_tests::annotation("Text", None);
    a.index = 1;
    a.parent = Some((0, 2));
    let mut b = super::super::fork_tests::annotation("Text", None);
    b.index = 2;
    b.parent = Some((0, 1));
    let page = [&a, &b];
    assert!(!in_thread(&page, (0, 0))(1), "a loop of replies is not a reply to comment 0");
}
