//! What another launch or the window hands the file intake: paths for an action other than Combine open as tabs,
//! dropped files with their bytes open, and Quit asks about unsaved work.

use std::sync::Arc;

use craft::platform::open::{DropTarget, DroppedFile};
use craft::quit::CloseScope;

use crate::PdfCraftApp;

/// The app with jobs run inline, so an open finishes within the call that asked for it.
fn inline_app() -> PdfCraftApp {
    let host = PdfCraftApp::host_builder(crate::APP_INFO).jobs(Arc::new(craft::host::InlineJobs)).build();
    PdfCraftApp::for_unit_tests_on(Arc::new(host))
}

#[test]
fn paths_for_an_action_other_than_combine_open_as_tabs() {
    let ctx = egui::Context::default();
    let mut app = inline_app();
    let dir = std::env::temp_dir().join(format!("pdfcraft-cov2-a-intake-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("quarterly.pdf");
    std::fs::write(&path, app.session.create_blank(200.0, 300.0, 1).unwrap().as_slice()).unwrap();
    app.intake.sender().open_for(vec![path], "open");
    app.open_intake(&ctx);
    for _ in 0..50 {
        if !app.views.is_empty() {
            break;
        }
        app.poll_pending_opens(&ctx);
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(app.views.len(), 1, "{:?}", app.posted_notices);
    assert_eq!(app.session.get(app.views[0].id).unwrap().name, "quarterly.pdf");
}

#[test]
fn dropped_files_with_their_bytes_open() {
    let ctx = egui::Context::default();
    let mut app = PdfCraftApp::for_unit_tests();
    let bytes = app.session.create_blank(200.0, 300.0, 1).unwrap();
    let file = DroppedFile { path: None, name: "minutes.pdf".into(), bytes: Some(Arc::from(bytes.to_vec())) };
    app.intake.sender().dropped(vec![file], DropTarget::Elsewhere);
    app.open_intake(&ctx);
    assert_eq!(app.views.len(), 1);
    assert_eq!(app.session.get(app.views[0].id).unwrap().name, "minutes.pdf");
}

#[test]
fn quit_from_the_intake_asks_about_unsaved_work() {
    let ctx = egui::Context::default();
    let mut app = PdfCraftApp::for_unit_tests();
    let bytes = app.session.create_blank(200.0, 300.0, 1).unwrap();
    app.open_bytes(&ctx, "draft.pdf", None, bytes.to_vec()).unwrap();
    assert!(app.apply_edit(&ctx, pdfcraft_engine::Edit::RotatePages { pages: vec![0], degrees: 90 }));
    app.intake.sender().quit();
    app.open_intake(&ctx);
    assert!(app.close_guard.as_ref().is_some_and(|g| g.scope() == CloseScope::Quit), "the quit waits for an answer about draft.pdf");
}

#[test]
fn a_dropped_insert_without_bytes_or_a_path_is_named_as_unreadable() {
    let ctx = egui::Context::default();
    let mut app = PdfCraftApp::for_unit_tests();
    let bytes = app.session.create_blank(200.0, 300.0, 1).unwrap();
    app.open_bytes(&ctx, "base.pdf", None, bytes.to_vec()).unwrap();
    let mut file = craft::ui::runtime::drag::OsFile::default();
    file.name = "appendix.pdf".into();
    app.insert_dropped(&ctx, vec![file], 1);
    let notices = format!("{:?}", app.posted_notices);
    assert!(notices.contains("appendix.pdf") && notices.contains("the file has no contents"), "{notices}");
    assert_eq!(app.session.get(app.views[0].id).unwrap().info.pages.len(), 1, "nothing was inserted");
}
