//! Copy and Cut on the canvas when the canvas does not own them.

use crate::PdfCraftApp;

fn blank() -> PdfCraftApp {
    let mut app = PdfCraftApp::for_unit_tests();
    app.create_blank();
    app
}

/// Organize Pages takes Copy and Cut for its pages: the canvas copies nothing.
#[test]
fn organize_view_leaves_copy_and_cut_to_the_page_grid() {
    let ctx = egui::Context::default();
    let mut app = blank();
    app.views[0].organize = true;
    assert!(!app.copy_from_canvas(&ctx, 0));
    assert!(!app.cut_from_canvas(&ctx, 0));
    assert_eq!(app.session.get(app.views[0].id).unwrap().info.pages.len(), 1);
}

/// Cut with nothing selected cuts nothing and leaves the document as it was.
#[test]
fn cut_with_nothing_selected_does_nothing() {
    let ctx = egui::Context::default();
    let mut app = blank();
    let generation = app.session.get(app.views[0].id).unwrap().edit_generation();
    assert!(!app.cut_from_canvas(&ctx, 0));
    assert_eq!(app.session.get(app.views[0].id).unwrap().edit_generation(), generation);
    // A view that does not exist cuts nothing either.
    assert!(!app.cut_from_canvas(&ctx, 7));
}
