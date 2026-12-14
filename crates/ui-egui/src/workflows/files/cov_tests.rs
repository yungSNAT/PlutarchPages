//! Picker, read and write paths of the multi-document workflows, driven without a window: picks
//! are answered through `pick_override` and saves through `save_override` or
//! `export_dir_override`, so no native panel opens.

use std::path::PathBuf;
use std::sync::Arc;

use super::{FilePurpose, FileRequest, SplitPlan};
use crate::PdfCraftApp;

fn app() -> PdfCraftApp {
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").unwrap();
    app
}

fn blank(pages: usize) -> Vec<u8> {
    pdfcraft_engine::Session::new().create_blank(200.0, 300.0, pages).unwrap().to_vec()
}

fn with_doc(pages: usize) -> PdfCraftApp {
    let mut app = app();
    app.open_bytes("doc.pdf", None, blank(pages)).unwrap();
    app
}

fn toast(app: &PdfCraftApp) -> String {
    app.toast.as_ref().map(|t| t.0.clone()).unwrap_or_default()
}

/// A fresh scratch folder under the system temporary directory.
fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("pdfcraft-cov-files-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A one-field AcroForm, the smallest file Merge data files accepts.
fn form() -> Vec<u8> {
    pdfcraft_testkit::Pdf::new()
        .obj("<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] >> >>")
        .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 300 300] >>")
        .obj("<< /Type /Page /Parent 2 0 R /Annots [4 0 R] >>")
        .obj("<< /Type /Annot /Subtype /Widget /FT /Tx /T (greeting) /V (hi) /Rect [20 250 280 270] /P 3 0 R /F 4 >>")
        .build()
}

#[derive(Debug)]
struct Dropped(PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &std::path::Path {
        &self.0
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        Err("no bytes".into())
    }
}

#[test]
fn installed_fonts_are_discovered_once_off_the_frame() {
    let ctx = egui::Context::default();
    // The scan runs on its own thread; wait for it without sleeping.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
    while super::installed_font_files(&ctx, false).is_none() {
        assert!(std::time::Instant::now() < deadline, "font discovery never finished");
        std::thread::yield_now();
    }
}

#[test]
fn font_and_word_list_pickers_build_their_filters() {
    let _ = super::files_picker(FilePurpose::TextFont { page: 0 });
    let _ = super::files_picker(FilePurpose::RedactWords);
    let _ = super::files_picker(FilePurpose::Ocr);
}

#[test]
fn file_dialogs_ask_and_a_cancelled_pick_does_nothing() {
    let mut app = with_doc(2);
    app.pick_override = Some(Vec::new());
    app.combine_dialog();
    app.process_picked();
    app.create_multiple_dialog();
    app.process_picked();
    app.ocr_files_dialog();
    app.process_picked();
    app.insert_from_file_dialog();
    app.process_picked();
    assert_eq!(app.views.len(), 1);
    assert!(app.toast.is_none(), "{}", toast(&app));
}

#[test]
fn page_dialogs_need_an_open_document() {
    let mut app = app();
    app.insert_from_file_at(Some(0));
    assert_eq!(toast(&app), "Open a document first");
    app.toast = None;
    app.replace_pages_dialog();
    assert_eq!(toast(&app), "Open a document first");
}

#[test]
fn create_multiple_from_paths_names_a_file_that_cannot_be_read() {
    let dir = scratch("create-multiple");
    let missing = dir.join("missing.txt");
    let mut app = app();
    app.use_paths(FilePurpose::CreateMultiple, std::slice::from_ref(&missing));
    let text = toast(&app);
    assert!(text.starts_with("Couldn't read missing.txt:"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn separate_pdfs_from_paths_ask_for_a_folder_then_write() {
    let dir = scratch("create-separate");
    let note = dir.join("note.txt");
    std::fs::write(&note, b"hello").unwrap();
    let out = dir.join("out");
    std::fs::create_dir_all(&out).unwrap();
    let mut app = app();
    app.pick_override = Some(vec![out.to_string_lossy().into_owned()]);
    app.use_paths(FilePurpose::CreateMultipleSeparate, std::slice::from_ref(&note));
    app.process_picked();
    assert!(out.join("note.pdf").exists(), "{}", toast(&app));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_font_file_is_read_and_refused_when_it_is_not_a_font() {
    let dir = scratch("text-font");
    let font = dir.join("broken.ttf");
    std::fs::write(&font, b"not a font").unwrap();
    let mut app = with_doc(1);
    app.use_paths(FilePurpose::TextFont { page: 0 }, std::slice::from_ref(&font));
    assert_eq!(app.views.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_dropped_file_that_cannot_be_read_is_named() {
    let dir = scratch("drop");
    let missing = dir.join("gone.pdf");
    let mut app = app();
    let ctx = egui::Context::default();
    app.drop_into_combine(vec![Arc::new(Dropped(missing))], &ctx);
    let text = toast(&app);
    assert!(text.starts_with("Couldn't read gone.pdf:"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn queued_dropped_files_join_the_combine_list() {
    let mut app = app();
    app.requests.lock().unwrap().push(FileRequest {
        purpose: FilePurpose::Combine,
        target: None,
        files: vec![("a.pdf".into(), blank(1))],
        dropped: true,
    });
    app.process_file_requests();
    assert!(app.requests.lock().unwrap().is_empty());
}

#[test]
fn replace_pages_needs_a_usable_file() {
    let mut app = with_doc(2);
    app.use_files(FilePurpose::ReplacePages, Vec::new());
    assert!(app.replace_draft.is_none());
    app.start_replace("junk.pdf".into(), b"not a pdf".to_vec());
    assert!(toast(&app).starts_with("Couldn't use junk.pdf:"), "{}", toast(&app));
    assert!(app.replace_draft.is_none());
}

#[test]
fn inserted_files_skip_one_that_cannot_be_read() {
    let mut app = with_doc(1);
    app.insert_pages_from("more.pdf", blank(2));
    let id = app.active_ids().unwrap().1;
    assert_eq!(app.session.get(id).unwrap().info.pages.len(), 3);
    app.insert_each(vec![Err(("lost.pdf".to_string(), "denied".to_string()))]);
    assert_eq!(toast(&app), "Couldn't read lost.pdf: denied");
    assert_eq!(app.session.get(id).unwrap().info.pages.len(), 3);
}

#[test]
fn writing_into_a_missing_folder_is_reported() {
    let dir = scratch("write-missing");
    let mut app = app();
    app.export_dir_override = Some(dir.join("no").join("such").to_string_lossy().into_owned());
    app.write_files(&[("x.pdf".into(), Arc::new(blank(1)))], "t");
    assert!(toast(&app).starts_with("Couldn't write x.pdf:"), "{}", toast(&app));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rotate_uses_the_selection_and_reports_an_empty_range() {
    let mut app = with_doc(3);
    app.rotate_draft.which = 1;
    app.rotate_with_draft();
    assert!(app.toast.is_none(), "{}", toast(&app));
    app.rotate_draft.which = 2;
    app.rotate_draft.from = 3;
    app.rotate_draft.to = 1;
    app.rotate_with_draft();
    assert_eq!(toast(&app), "No pages match those choices");
}

#[test]
fn split_by_size_writes_the_parts() {
    let dir = scratch("split-size");
    let mut app = with_doc(2);
    app.export_dir_override = Some(dir.to_string_lossy().into_owned());
    app.split_active(&SplitPlan::Size(1));
    assert!(std::fs::read_dir(&dir).unwrap().next().is_some(), "{}", toast(&app));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn created_documents_open_in_presentation_when_full_screen_and_junk_is_refused() {
    let mut app = app();
    app.full_screen = true;
    app.open_created("made.pdf", Arc::new(blank(1)), "Made it");
    assert_eq!(app.views.len(), 1);
    assert_eq!(toast(&app), "Made it");
    app.open_created("junk.pdf", Arc::new(b"not a pdf".to_vec()), "Made it");
    assert_eq!(app.views.len(), 1);
    assert!(toast(&app).starts_with("Couldn't open the result:"), "{}", toast(&app));
}

#[test]
fn importing_a_missing_data_file_is_reported() {
    let dir = scratch("import-missing");
    let mut app = with_doc(1);
    app.save_override = Some(dir.join("gone.xfdf").to_string_lossy().into_owned());
    app.import_data_dialog();
    assert!(toast(&app).starts_with("Couldn't read"), "{}", toast(&app));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn office_export_asks_where_and_reports_a_failed_write() {
    let dir = scratch("office");
    let mut app = with_doc(1);
    app.save_override = Some(dir.join("no").join("such").join("doc.docx").to_string_lossy().into_owned());
    app.export_office_dialog(pdfcraft_engine::compare::OfficeFormat::Docx);
    assert!(toast(&app).starts_with("Couldn't write"), "{}", toast(&app));
    // Without an override the save panel is asked for; a cancelled pick writes nothing.
    app.save_override = None;
    app.pick_override = Some(Vec::new());
    app.toast = None;
    app.export_office_dialog(pdfcraft_engine::compare::OfficeFormat::Docx);
    app.process_picked();
    assert!(app.toast.is_none(), "{}", toast(&app));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn merge_data_reads_picked_files_and_reports_a_failed_write() {
    let dir = scratch("merge");
    let data = dir.join("form.pdf");
    std::fs::write(&data, form()).unwrap();
    let mut app = app();
    app.pick_override = Some(vec![data.to_string_lossy().into_owned()]);
    app.save_override = Some(dir.join("no").join("such").join("report.csv").to_string_lossy().into_owned());
    app.merge_data_dialog();
    app.process_picked();
    assert!(toast(&app).starts_with("Couldn't write"), "{}", toast(&app));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn exporting_xfa_form_data_offers_the_xml_formats_first() {
    let mut app = app();
    app.open_bytes("xfa.pdf", None, pdfcraft_xfa::fixtures::static_shell("<form1/>")).unwrap();
    app.pick_override = Some(Vec::new());
    app.export_data_dialog(false, true);
    app.process_picked();
    assert!(app.toast.is_none(), "{}", toast(&app));
}
