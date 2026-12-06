//! A dropped file the app holds the bytes of (no path): opened from the bytes, or named in a notice.

use std::sync::Arc;

use crate::PdfCraftApp;

#[test]
fn a_dropped_file_without_contents_is_named_in_a_notice() {
    let ctx = egui::Context::default();
    let mut app = PdfCraftApp::for_unit_tests();
    app.open_dropped_file(&ctx, String::new(), None, None);
    let notice = format!("{:?}", app.posted_notices.last());
    assert!(notice.contains("Couldn't read dropped.pdf") && notice.contains("the file has no contents"), "{notice}");
    assert!(app.views.is_empty());
}

#[test]
fn dropped_bytes_that_are_not_a_document_are_reported() {
    let ctx = egui::Context::default();
    let mut app = PdfCraftApp::for_unit_tests();
    app.open_dropped_file(&ctx, "ledger.pdf".into(), None, Some(Arc::from(&b"not a pdf at all"[..])));
    let notice = format!("{:?}", app.posted_notices.last());
    assert!(notice.contains("Couldn't open ledger.pdf"), "{notice}");
    assert!(app.views.is_empty());
}

#[test]
fn dropped_bytes_of_a_document_open_it() {
    let ctx = egui::Context::default();
    let mut app = PdfCraftApp::for_unit_tests();
    let bytes = app.session.create_blank(200.0, 300.0, 1).unwrap();
    app.open_dropped_file(&ctx, String::new(), None, Some(Arc::from(bytes.to_vec())));
    assert_eq!(app.views.len(), 1);
    assert_eq!(app.session.get(app.views[0].id).unwrap().name, "dropped.pdf");
}
