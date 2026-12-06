//! Attaching a file to the active document.

use crate::{PdfCraftApp, RightPanel};

fn blank() -> PdfCraftApp {
    let mut app = PdfCraftApp::for_unit_tests();
    app.create_blank();
    app
}

/// A file that cannot be read is named in a notice and attaches nothing.
#[test]
fn an_unreadable_file_is_reported_and_not_attached() {
    let ctx = egui::Context::default();
    let mut app = blank();
    let missing = std::env::temp_dir().join(format!("pdfcraft-cov-f-missing-{}", std::process::id())).join("receipts.csv");
    app.attach_file(&ctx, &missing);
    let notice = format!("{:?}", app.posted_notices.last());
    assert!(notice.contains("Couldn't read receipts.csv"), "{notice}");
    assert!(app.session.get(app.views[0].id).unwrap().info.attachments.is_empty());
    assert_ne!(app.right(), Some(RightPanel::Attachments));
}

/// A readable file becomes a document-level attachment, and the Attachments panel opens on it.
#[test]
fn a_readable_file_is_attached_and_shown() {
    let ctx = egui::Context::default();
    let mut app = blank();
    let dir = std::env::temp_dir().join(format!("pdfcraft-cov-f-attach-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("receipts.csv");
    std::fs::write(&path, b"date,amount\n2026-07-01,42.00\n").unwrap();
    app.attach_file(&ctx, &path);
    let _ = std::fs::remove_dir_all(&dir);
    let attachments = &app.session.get(app.views[0].id).unwrap().info.attachments;
    assert_eq!(attachments.len(), 1);
    assert_eq!(app.right(), Some(RightPanel::Attachments));
}
