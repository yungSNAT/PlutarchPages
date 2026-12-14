//! Create from images (picker, paths and the resolution chooser) and saving optimized copies,
//! without a window: picks are answered through `pick_override`.

use std::sync::Arc;

use super::{ResolutionChoice, png_from_rgba};
use crate::PdfCraftApp;
use crate::optimize_ui::OptimizeKind;

fn app() -> PdfCraftApp {
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").unwrap();
    app
}

fn toast(app: &PdfCraftApp) -> String {
    app.toast.as_ref().map(|t| t.0.clone()).unwrap_or_default()
}

fn scratch(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("pdfcraft-cov-create-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn png() -> Vec<u8> {
    png_from_rgba(2, 2, &[0x80; 16]).unwrap()
}

#[test]
fn picked_images_wait_for_the_resolution_choice() {
    let dir = scratch("pick");
    let image = dir.join("dot.png");
    std::fs::write(&image, png()).unwrap();
    let mut app = app();
    app.pick_override = Some(vec![image.to_string_lossy().into_owned()]);
    app.create_from_images_dialog();
    app.process_picked();
    assert_eq!(app.dialog, Some(crate::Dialog::CreateImages));
    assert_eq!(app.image_import.as_ref().map(|d| d.images.len()), Some(1));
    // The embedded resolution is the default choice.
    app.finish_image_import();
    assert_eq!(app.views.len(), 1, "{}", toast(&app));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_picked_image_that_cannot_be_read_stops_the_import() {
    let dir = scratch("pick-missing");
    let missing = dir.join("gone.png");
    let mut app = app();
    app.pick_override = Some(vec![missing.to_string_lossy().into_owned()]);
    app.create_from_images_dialog();
    app.process_picked();
    assert!(toast(&app).starts_with("Couldn't read"), "{}", toast(&app));
    assert!(app.image_import.is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn image_paths_are_read_before_the_chooser_opens() {
    let dir = scratch("paths");
    let image = dir.join("dot.png");
    std::fs::write(&image, png()).unwrap();
    let mut app = app();
    let missing = dir.join("gone.png").to_string_lossy().into_owned();
    let error = app.begin_image_import_paths(&[missing]).unwrap_err();
    assert!(error.starts_with("Couldn't read"), "{error}");
    assert!(app.image_import.is_none());
    app.begin_image_import_paths(&[image.to_string_lossy().into_owned()]).unwrap();
    assert_eq!(app.image_import.as_ref().map(|d| d.choice), Some(ResolutionChoice::Image));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn no_images_create_nothing_and_unreadable_ones_are_reported() {
    let mut app = app();
    app.begin_image_import(Vec::new());
    assert!(app.image_import.is_none());
    app.create_from_images(Vec::new());
    assert!(app.views.is_empty());
    app.create_from_images(vec![("junk.png".into(), b"not an image".to_vec())]);
    assert!(app.views.is_empty());
    assert!(toast(&app).starts_with("Couldn't create a PDF:"), "{}", toast(&app));
}

#[test]
fn created_documents_open_in_presentation_when_full_screen() {
    let mut app = app();
    app.full_screen = true;
    let bytes = pdfcraft_engine::Session::new().create_blank(200.0, 300.0, 1).unwrap();
    app.open_created_bytes("made.pdf", Ok(bytes)).unwrap();
    assert_eq!(app.views.len(), 1);
}

#[test]
fn optimized_copies_report_failures_and_copies_that_are_not_smaller() {
    let dir = scratch("optimized");
    let mut app = app();
    app.open_bytes("doc.pdf", None, pdfcraft_engine::Session::new().create_blank(200.0, 300.0, 1).unwrap().to_vec()).unwrap();
    let id = app.views[0].id;
    app.save_optimized(id, OptimizeKind::Advanced, Err(pdfcraft_engine::EditError::NoDocument), None);
    assert_eq!(toast(&app), "Couldn't optimize the file: no such document");
    // Optimize PDF saves a copy even when it is no smaller.
    let out = dir.join("out.pdf");
    app.save_override = Some(out.to_string_lossy().into_owned());
    let bigger = Arc::new(vec![b' '; 1 << 20]);
    app.save_optimized(id, OptimizeKind::Advanced, Ok((bigger.clone(), String::new())), None);
    assert!(toast(&app).contains("(not smaller)"), "{}", toast(&app));
    assert!(out.exists());
    // A save override that can't be written is reported, without asking again.
    app.save_override = Some(dir.join("no").join("such").join("out.pdf").to_string_lossy().into_owned());
    app.save_optimized(id, OptimizeKind::Advanced, Ok((bigger, String::new())), None);
    assert!(toast(&app).starts_with("Couldn't write"), "{}", toast(&app));
    let _ = std::fs::remove_dir_all(&dir);
}
