//! A revert asked while the quit is asking replaces the quit's question; Don't Save on a revert keeps the tab.

use craft::quit::{CloseAnswer, CloseScope};

use crate::PdfCraftApp;

fn edited_app(ctx: &egui::Context) -> PdfCraftApp {
    let mut app = PdfCraftApp::for_unit_tests();
    let bytes = app.session.create_blank(200.0, 300.0, 1).unwrap();
    app.open_bytes(ctx, "budget.pdf", None, bytes.to_vec()).unwrap();
    assert!(app.apply_edit(ctx, pdfcraft_engine::Edit::RotatePages { pages: vec![0], degrees: 90 }));
    app
}

#[test]
fn a_revert_while_the_quit_asks_replaces_the_quit() {
    let ctx = egui::Context::default();
    let mut app = edited_app(&ctx);
    assert!(!app.request_quit(&ctx), "the quit waits for an answer");
    assert!(app.close_guard.as_ref().is_some_and(|g| g.scope() == CloseScope::Quit));
    app.request_revert(&ctx);
    assert!(app.close_guard.as_ref().is_some_and(|g| g.scope() == CloseScope::Revert), "the revert's question replaced the quit's");
}

#[test]
fn dont_save_on_a_revert_keeps_the_tab() {
    let ctx = egui::Context::default();
    let mut app = edited_app(&ctx);
    app.request_revert(&ctx);
    app.answer_close(&ctx, CloseAnswer::DontSave, false);
    assert_eq!(app.views.len(), 1, "a revert never closes the tab");
    assert_eq!(app.active, Some(0));
    assert!(app.close_guard.is_none(), "the question is answered");
}
