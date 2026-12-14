//! Export to image, text and all images: the dialog's lists, each export's messages and
//! failures, and progress, without a window except for the dialog itself.

use std::sync::{Arc, Mutex};

use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use pdfcraft_engine::export::{ExportSource, ImageFormat};

use super::{ExportKind, ExportStatus, ExportTask, run};
use crate::{Dialog, PdfCraftApp};

fn app() -> PdfCraftApp {
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").unwrap();
    app
}

fn toast(app: &PdfCraftApp) -> String {
    app.toast.as_ref().map(|t| t.0.clone()).unwrap_or_default()
}

/// One page drawing two images: a 1×1 grey pixel and a 2×2 image whose data can't be inflated.
fn images_pdf() -> Vec<u8> {
    let content = "q 10 0 0 10 10 10 cm /Im1 Do Q q 10 0 0 10 40 40 cm /Im2 Do Q";
    pdfcraft_testkit::Pdf::new()
        .obj("<< /Type /Catalog /Pages 2 0 R >>")
        .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>")
        .obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 100 100] /Contents 4 0 R /Resources << /XObject << /Im1 5 0 R /Im2 6 0 R >> >> >>")
        .stream("", content)
        .stream("/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", [0x80u8])
        .stream("/Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode", b"junk")
        .build()
}

fn source(bytes: Vec<u8>) -> ExportSource {
    ExportSource { bytes: Arc::new(bytes), pages: 1, sizes: vec![(100.0, 100.0)], config: Default::default() }
}

fn status() -> ExportStatus {
    Arc::new(Mutex::new(None))
}

fn task(src: ExportSource, kind: ExportKind, status: &ExportStatus) -> ExportTask<'_> {
    ExportTask {
        src,
        kind,
        dpi: 72.0,
        format: ImageFormat::Png,
        min_side: 0,
        pages: vec![0],
        stem: "doc".into(),
        status,
        lang: crate::i18n::current(),
    }
}

fn refuse(_: &str, _: Vec<u8>) -> Result<(), String> {
    Err("disk full".into())
}

fn accept(_: &str, _: Vec<u8>) -> Result<(), String> {
    Ok(())
}

#[test]
fn all_images_names_the_one_written_and_the_one_left_out() {
    let st = status();
    let msg = run(task(source(images_pdf()), ExportKind::AllImages, &st), accept);
    assert!(msg.starts_with("Exported 1 image (1 not exported: "), "{msg}");
}

#[test]
fn all_images_stops_when_a_file_cannot_be_written_or_the_document_read() {
    let st = status();
    assert_eq!(run(task(source(images_pdf()), ExportKind::AllImages, &st), refuse), "Export stopped: disk full");
    let msg = run(task(source(b"not a pdf".to_vec()), ExportKind::AllImages, &st), accept);
    assert!(msg.starts_with("Export stopped: "), "{msg}");
}

#[test]
fn image_and_text_exports_report_one_page_and_failures() {
    let blank = pdfcraft_engine::Session::new().create_blank(100.0, 100.0, 1).unwrap().to_vec();
    let st = status();
    assert_eq!(run(task(source(blank.clone()), ExportKind::Image, &st), accept), "Exported 1 image");
    assert_eq!(run(task(source(blank.clone()), ExportKind::Image, &st), refuse), "Export stopped: disk full");
    assert_eq!(run(task(source(blank.clone()), ExportKind::Text, &st), accept), "Exported the text of 1 page");
    assert_eq!(run(task(source(blank), ExportKind::Text, &st), refuse), "Export stopped: disk full");
}

#[test]
fn a_poisoned_progress_does_not_stop_the_export() {
    let st = status();
    let held = st.clone();
    let _ = std::thread::spawn(move || {
        let _guard = held.lock().unwrap();
        panic!("synthetic export worker failure");
    })
    .join();
    let msg = run(task(source(images_pdf()), ExportKind::AllImages, &st), accept);
    assert!(msg.starts_with("Exported 1 image"), "{msg}");
}

#[test]
fn export_asks_for_a_folder_then_runs_in_the_background() {
    let dir = std::env::temp_dir().join(format!("pdfcraft-cov-export-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = app();
    app.open_bytes("doc.pdf", None, pdfcraft_engine::Session::new().create_blank(100.0, 100.0, 1).unwrap().to_vec()).unwrap();
    app.pick_override = Some(vec![dir.to_string_lossy().into_owned()]);
    app.start_export(ExportKind::Text);
    app.process_picked();
    // The worker thread finishes on its own; wait for its message without sleeping.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while app.export_status.is_some() {
        assert!(std::time::Instant::now() < deadline, "the export never finished");
        app.poll_export();
        std::thread::yield_now();
    }
    assert!(toast(&app).starts_with("Exported the text of 1 page to "), "{}", toast(&app));
    assert!(dir.join("doc.txt").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn progress_counts_pages_only_when_there_are_several() {
    let mut app = app();
    app.export_status = Some(Arc::new(Mutex::new(Some((1, 3, None)))));
    app.poll_export();
    assert_eq!(toast(&app), "Exporting… 1 of 3");
    app.toast = None;
    app.export_status = Some(Arc::new(Mutex::new(Some((0, 1, None)))));
    app.poll_export();
    assert!(app.toast.is_none());
    assert!(app.export_status.is_some());
}

fn dialog(kind: ExportKind) -> Harness<'static, PdfCraftApp> {
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_eframe(move |_cc| {
        let mut app = app();
        app.open_bytes("doc.pdf", None, pdfcraft_engine::Session::new().create_blank(100.0, 100.0, 2).unwrap().to_vec()).unwrap();
        app.dialog = Some(Dialog::Export(kind));
        app
    });
    h.run_steps(3);
    h
}

fn choose(h: &mut Harness<'static, PdfCraftApp>, list: &str, item: &str) {
    h.query_all_by_role(Role::ComboBox).find(|n| n.value().as_deref() == Some(list)).unwrap_or_else(|| panic!("the {list} list")).click();
    h.run_steps(2);
    h.get_by_label(item).click();
    h.run_steps(2);
}

#[test]
fn image_dialog_sets_resolution_format_and_quality() {
    let mut h = dialog(ExportKind::Image);
    choose(&mut h, "150 pixels/inch", "300 pixels/inch");
    assert_eq!(h.state().export_draft.dpi, 300.0);
    choose(&mut h, "PNG", "JPEG");
    assert_eq!(h.state().export_draft.format, ImageFormat::Jpeg { quality: 85 });
    h.get_by_label("Quality");
    let slider = h.get_by_role(Role::Slider).rect();
    h.hover_at(slider.left_center() + egui::vec2(4.0, 0.0));
    h.event(egui::Event::PointerButton {
        pos: slider.left_center() + egui::vec2(4.0, 0.0),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Default::default(),
    });
    h.event(egui::Event::PointerButton {
        pos: slider.left_center() + egui::vec2(4.0, 0.0),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Default::default(),
    });
    h.run_steps(2);
    assert!(matches!(h.state().export_draft.format, ImageFormat::Jpeg { quality } if quality < 85));
}

#[test]
fn all_images_dialog_sets_the_smallest_size() {
    let mut h = dialog(ExportKind::AllImages);
    choose(&mut h, "No limit", "16 pixels");
    assert_eq!(h.state().export_draft.min_side, 16);
}
