//! The signature pad's Scan tab when the chosen photo can't be used.

use std::sync::Arc;

use craft::host::{Picked, ScriptedFiles};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use pdfcraft_engine::Session;
use pdfcraft_ui_egui::PdfCraftApp;

use crate::support::AppHarness as _;

fn harness(files: &Arc<ScriptedFiles>) -> Harness<'static, PdfCraftApp> {
    let mut s = Session::new();
    let blank = s.create_blank(300.0, 400.0, 1).unwrap();
    let id = s.open("blank.pdf", None, blank, None).unwrap();
    let bytes: Vec<u8> = s.save_bytes(id).unwrap().as_ref().clone();
    let files = files.clone();
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_eframe(move |cc| {
        crate::support::install_runtime(&cc.egui_ctx);
        let mut app = crate::control::app_with_files(files.clone());
        app.set_option(&egui::Context::default(), "language", "en").unwrap();
        app.open_bytes(&egui::Context::default(), "blank.pdf", None, bytes.clone()).unwrap();
        app
    });
    h.run_steps(4);
    h.execute("sign.fill.signature");
    h.run_steps(2);
    h.get_by_label("Scan").click();
    h.run_steps(2);
    h
}

fn refused(h: &Harness<'static, PdfCraftApp>) -> bool {
    h.query_all_by_label_contains("Couldn't use the photo").next().is_some()
}

#[test]
fn a_picked_path_that_cannot_be_read_is_said_and_scans_nothing() {
    let files = Arc::new(ScriptedFiles::new());
    let mut h = harness(&files);
    assert!(!refused(&h));
    let gone = std::env::temp_dir().join(format!("pdfcraft-cov-a-no-photo-{}.png", std::process::id()));
    files.queue(Picked::Paths(vec![gone]));
    h.get_by_label("Choose photo…").click();
    h.run_steps(4);
    assert!(refused(&h), "a photo that can't be read is said");
    assert!(h.query_by_label("Photo").is_none(), "no photo is shown to frame");
}

#[test]
fn picked_contents_that_are_no_image_are_said() {
    let files = Arc::new(ScriptedFiles::new());
    let mut h = harness(&files);
    files.queue(Picked::Contents(vec![("photo".into(), b"not a picture".to_vec())]));
    h.get_by_label("Choose photo…").click();
    h.run_steps(4);
    assert!(refused(&h));
    assert!(h.query_by_label("Photo").is_none());
}
