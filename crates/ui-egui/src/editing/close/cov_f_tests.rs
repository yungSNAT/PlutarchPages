//! File > Revert asks first, and only with a document open.

use craft::ui::dialog::UnsavedChangesDialog;

use crate::PdfCraftApp;

#[test]
fn revert_asks_about_the_active_document() {
    let ctx = egui::Context::default();
    // No document: nothing to ask about.
    let mut empty = PdfCraftApp::for_unit_tests();
    empty.request_revert(&ctx);
    assert!(!empty.dialogs.is_open::<UnsavedChangesDialog>());

    let mut app = PdfCraftApp::for_unit_tests();
    let bytes = app.session.create_blank(200.0, 300.0, 1).unwrap();
    app.open_bytes(&ctx, "q3-ledger.pdf", None, bytes.to_vec()).unwrap();
    assert!(app.apply_edit(&ctx, pdfcraft_engine::Edit::RotatePages { pages: vec![0], degrees: 90 }));
    app.request_revert(&ctx);
    assert!(app.dialogs.is_open::<UnsavedChangesDialog>(), "the revert asks before going back to the file");
    assert_eq!(app.views.len(), 1, "and the tab stays while it asks");
    assert!(app.session.get(app.views[0].id).unwrap().dirty, "the edit is still there");
}
