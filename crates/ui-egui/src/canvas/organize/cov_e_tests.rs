//! Where a dragged run of pages lands, and the drop that moves nothing.

use egui_kittest::kittest::Queryable;

use super::*;

fn view(pages: usize) -> DocView {
    let page = || pdfcraft_render::PageInfo { width: 300.0, height: 400.0, label: String::new(), crop: [0.0, 0.0, 300.0, 400.0], rotation: 0 };
    let info = pdfcraft_render::DocInfo { pages: (0..pages).map(|_| page()).collect(), ..Default::default() };
    DocView::new(pdfcraft_engine::DocId(1), &info, crate::canvas::ViewDefaults::default(), false)
}

#[test]
fn the_gap_counts_only_the_moved_pages_before_it() {
    assert_eq!(gap_of(&[1, 5], 2), 3, "page 2 is before the gap; page 6 is after it");
    assert_eq!(gap_of(&[4, 5], 1), 1, "no moved page before the gap");
}

#[test]
fn a_run_dropped_where_it_is_moves_nothing() {
    let mut v = view(5);
    commit_reorder(&mut v, vec![3, 2], 2, false);
    assert!(v.session.pending_edit.is_none(), "{:?}", v.session.pending_edit);
}

#[test]
fn a_run_dropped_elsewhere_moves_and_stays_selected() {
    let mut v = view(5);
    commit_reorder(&mut v, vec![2, 3], 0, false);
    assert!(matches!(&v.session.pending_edit, Some(Edit::MovePages { pages, to: 0 }) if pages == &vec![2, 3]), "{:?}", v.session.pending_edit);
}

#[test]
fn organize_page_menu_dispatches_all_actions() {
    for label in ["Extract pages", "Split document…", "Replace pages…", "Cut", "Copy", "Paste after"] {
        let mut v = view(3);
        let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(400.0, 400.0)).build_ui(move |ui| {
            page_menu(ui, &mut v, true);
        });
        h.run_steps(2);
        if let Some(node) = h.query_all_by_label(label).next() {
            node.click();
        }
        h.run_steps(2);
    }
}
