//! Attaching files, moving and closing tabs, recent files and launch options, at the state level.

use crate::PdfCraftApp;

fn pdf(text: &str) -> Vec<u8> {
    pdfcraft_engine::Session::new().create_from_text("t", text).unwrap().to_vec()
}

/// A fresh, empty folder for one test.
fn temp_dir(test: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("pdfcraft-ui-files-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_file_is_attached_to_the_document_and_a_missing_one_is_explained() {
    let dir = temp_dir("attach");
    let mut app = PdfCraftApp::new();
    app.open_bytes("doc.pdf", None, pdf("Attach")).unwrap();
    let note = dir.join("note.txt");
    std::fs::write(&note, b"attached").unwrap();
    app.attach_file(&note);
    assert_eq!(app.right, Some(crate::RightPanel::Attachments));
    let doc = app.session.get(app.views[0].id).unwrap();
    assert!(doc.info.attachments.iter().any(|a| a.name == "note.txt"), "{:?}", doc.info.attachments);

    app.toast = None;
    app.attach_file(&dir.join("gone.txt"));
    assert!(app.toast.as_ref().is_some_and(|t| t.0.contains("gone.txt")));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tabs_out_of_range_are_left_alone() {
    let mut app = PdfCraftApp::new();
    app.open_bytes("a.pdf", None, pdf("A")).unwrap();
    app.open_bytes("b.pdf", None, pdf("B")).unwrap();
    let ids: Vec<_> = app.views.iter().map(|v| v.id).collect();
    app.close_tab(5);
    app.move_tab(0, 5);
    app.move_tab(1, 1);
    assert_eq!(app.views.iter().map(|v| v.id).collect::<Vec<_>>(), ids);
    // With Home showing, a move keeps Home showing.
    app.active = None;
    app.move_tab(0, 1);
    assert_eq!(app.views[1].id, ids[0]);
    assert_eq!(app.active, None);
}

#[test]
fn a_recent_file_already_open_comes_forward() {
    let dir = temp_dir("recent");
    let path = dir.join("recent.pdf");
    std::fs::write(&path, pdf("Recent")).unwrap();
    let path = path.to_string_lossy().into_owned();
    let mut app = PdfCraftApp::new();
    app.open_bytes("recent.pdf", Some(path.clone()), pdf("Recent")).unwrap();
    app.open_bytes("other.pdf", None, pdf("Other")).unwrap();
    assert_eq!(app.active, Some(1));
    app.open_recent(&path);
    assert_eq!(app.active, Some(0));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_document_that_opens_at_fit_height_fits_its_height() {
    let mut app = PdfCraftApp::new();
    app.open_bytes("doc.pdf", None, pdf("Height")).unwrap();
    let view = pdfcraft_engine::InitialView { magnification: pdfcraft_engine::Magnification::FitHeight, ..Default::default() };
    app.apply_initial_view(0, &view);
    assert_eq!(app.views[0].fit, crate::canvas::Fit::Height);
}

/// A launch option that is refused is logged and skipped; a layout for a tab that has gone
/// changes nothing.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn refused_launch_options_are_skipped() {
    let mut app = PdfCraftApp::new();
    app.open_bytes("doc.pdf", None, pdf("Launch")).unwrap();
    let continuous = app.views[0].continuous;
    app.launch_display_target = None;
    app.launch_options = vec![
        crate::state::LaunchOption::Option { key: "nonesuch".into(), value: "1".into() },
        crate::state::LaunchOption::Layout(crate::canvas::PageLayout::TwoUp, !continuous),
    ];
    app.settle_launch_options();
    assert!(app.launch_options.is_empty());
    assert_eq!(app.views[0].continuous, continuous);
}
