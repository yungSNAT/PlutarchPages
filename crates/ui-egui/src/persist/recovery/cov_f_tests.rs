//! The recovery offer's Escape and Discard for all, and the clean shutdown that removes the copies.

use std::path::{Path, PathBuf};

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use super::idle_tests::{TestDir, app_in};

/// The autosaved copies in `dir`.
fn copies(dir: &Path) -> Vec<PathBuf> {
    let read = std::fs::read_dir(dir).unwrap();
    read.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "pdf")).collect()
}

/// A run that crashed with `count` edited documents, each autosaved into `folder`.
fn crash_with(folder: &Path, count: usize) {
    let ctx = &egui::Context::default();
    let (mut crashed, ..) = app_in(Some(folder));
    for n in 0..count {
        let bytes = crashed.session.create_blank(200.0, 300.0, 1).unwrap();
        crashed.open_bytes(ctx, &format!("ledger-{n}.pdf"), None, bytes.to_vec()).unwrap();
        assert!(crashed.apply_edit(ctx, pdfcraft_engine::Edit::RotatePages { pages: vec![0], degrees: 90 }));
    }
    crashed.autosave_now();
    assert_eq!(copies(folder).len(), count);
}

/// Escape keeps the offered copy for the next launch and moves on to the next one; Discard with
/// 'apply to all' ticked deletes every copy still offered, and only those.
#[test]
fn escape_skips_one_copy_and_discard_for_all_deletes_the_rest() {
    let dir = TestDir::new();
    let folder = dir.path().join("recovery");
    crash_with(&folder, 3);

    let (mut app, ..) = app_in(Some(&folder));
    app.set_option(&egui::Context::default(), "language", "en").unwrap();
    assert_eq!(app.recovered.len(), 3);
    let mut h = Harness::builder().with_size(egui::vec2(1200.0, 800.0)).build_eframe(move |cc| {
        crate::PdfCraftApp::install_runtime(&cc.egui_ctx);
        app
    });
    h.run_steps(4);
    assert!(h.query_by_label("Discard").is_some(), "the offer is open");
    h.key_press(egui::Key::Escape);
    h.run_steps(4);
    assert_eq!(h.state().recovered.len(), 2, "Escape stops offering the first copy in this run");
    assert_eq!(copies(&folder).len(), 3, "and keeps it on disk");

    h.get_by_role(egui::accesskit::Role::CheckBox).click();
    h.run_steps(2);
    h.get_by_label("Discard").click();
    h.run_steps(4);
    assert!(h.state().recovered.is_empty(), "Discard applied to both copies still offered");
    assert_eq!(copies(&folder).len(), 1, "only the copy Escape kept is left");
    assert!(h.state().views.is_empty(), "nothing was recovered");
}

/// A clean shutdown with no unsaved document removes each open document's copy.
#[test]
fn clean_shutdown_removes_the_open_documents_copies() {
    let ctx = &egui::Context::default();
    let dir = TestDir::new();
    let folder = dir.path().join("recovery");
    let (mut app, ..) = app_in(Some(&folder));
    let bytes = app.session.create_blank(200.0, 300.0, 1).unwrap();
    app.open_bytes(ctx, "clean.pdf", None, bytes.to_vec()).unwrap();
    let id = app.views[0].id;
    let meta =
        craft::platform::autosave::RecoveryMeta { name: "clean.pdf".into(), original: None, extension: "pdf".into(), revision: 1, protected: false };
    app.recovery.as_ref().expect("recovery is on").write(id.0, &meta, b"%PDF-1.7\n").unwrap();
    assert_eq!(copies(&folder).len(), 1);
    assert!(app.first_dirty().is_none());
    app.shutdown_recovery();
    assert!(copies(&folder).is_empty());
}

/// With a document still unsaved, shutdown keeps every copy.
#[test]
fn shutdown_with_unsaved_changes_keeps_the_copies() {
    let dir = TestDir::new();
    let folder = dir.path().join("recovery");
    let ctx = &egui::Context::default();
    let (mut app, ..) = app_in(Some(&folder));
    let bytes = app.session.create_blank(200.0, 300.0, 1).unwrap();
    app.open_bytes(ctx, "draft.pdf", None, bytes.to_vec()).unwrap();
    assert!(app.apply_edit(ctx, pdfcraft_engine::Edit::RotatePages { pages: vec![0], degrees: 90 }));
    app.autosave_now();
    assert_eq!(copies(&folder).len(), 1);
    app.shutdown_recovery();
    assert_eq!(copies(&folder).len(), 1);
}
