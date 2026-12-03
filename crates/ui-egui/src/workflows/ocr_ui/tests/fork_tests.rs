//! Exercise the recognition settings through the same controls as the dialog.

use super::*;
use egui_kittest::{Harness, kittest::Queryable};

fn choose(h: &mut Harness<'_, PdfCraftApp>, setting: &str, label: &str) {
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, setting).click();
    h.run_steps(2);
    h.get_by_label(label).click();
    h.run_steps(3);
}

#[test]
fn recognition_choices_update_the_draft_and_saved_preferences() {
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").unwrap();
    app.ocr_draft.output_folder = Some("copies".into());
    app.ocr_draft.language = "unknown".into();
    let mut ready = false;
    let mut h = Harness::builder().with_size(egui::vec2(720.0, 1000.0)).build_ui_state(
        move |ui, app| {
            if !ready {
                theme::install_fonts(ui.ctx());
                ready = true;
                return;
            }
            let tokens = Tokens::get(ui.ctx());
            body(ui, app, &tokens);
        },
        app,
    );
    h.run_steps(3);

    assert!(h.query_by_role_and_label(egui::accesskit::Role::SpinButton, "From").is_some());
    assert!(h.query_by_role_and_label(egui::accesskit::Role::SpinButton, "to").is_some());
    h.get_by_role_and_label(egui::accesskit::Role::RadioButton, "From").click();
    h.run_steps(2);
    assert_eq!(h.state().ocr_draft.pages, OcrPages::Range);
    h.get_by_label("Current page").click();
    h.run_steps(2);
    assert_eq!(h.state().ocr_draft.pages, OcrPages::Current);

    choose(&mut h, "Document language", "English");
    choose(&mut h, "Engine", "Tesseract");
    assert_eq!(h.state().ocr_draft.settings().engine, EngineChoice::Tesseract);
    choose(&mut h, "Engine", "Automatic");
    choose(&mut h, "Combine engines", "ROVER vote");
    choose(&mut h, "Output", "Editable text");
    choose(&mut h, "Downsample to", "150 dpi");
    assert_eq!(h.state().ocr_draft.to_pref()["output_folder"], "copies");
    h.get_by_label("Clear").click();
    h.run_steps(2);

    let draft = &h.state().ocr_draft;
    let settings = draft.settings();
    assert_eq!(settings.language, "en");
    assert_eq!(settings.engine, EngineChoice::Auto);
    assert_eq!(settings.strategy, MergeStrategy::RoverVote);
    assert_eq!(settings.output_mode, OutputMode::EditableText);
    assert_eq!(settings.dpi, 150.0);
    assert_eq!(draft.output_folder, None);
    let saved = draft.to_pref();
    assert_eq!(saved.get("output_folder"), Some(&serde_json::Value::Null));
    let mut restored = OcrDraft::default();
    restored.apply_pref(&saved);
    assert_eq!(restored.engine, settings.engine);
    assert_eq!(restored.strategy, settings.strategy);
    assert_eq!(restored.output_mode, settings.output_mode);

    choose(&mut h, "Combine engines", "Confidence weighted");
    choose(&mut h, "Output", "Searchable Image (Exact)");
    let mut restored = OcrDraft::default();
    restored.apply_pref(&h.state().ocr_draft.to_pref());
    assert_eq!(restored.strategy, MergeStrategy::ConfidenceWeighted);
    assert_eq!(restored.output_mode, OutputMode::Searchable);
}

#[test]
fn a_second_request_leaves_the_running_recognition_in_place() {
    let mut app = app_with(scan());
    app.set_option("language", "en").unwrap();
    let doc = app.active_ids().unwrap().1;
    let guard = app.session.ocr_guard(doc).unwrap();
    let progress = Arc::new(Mutex::new(OcrProgress::default()));
    app.ocr_run = Some(OcrRun { doc, progress: progress.clone(), guard, automatic: None, editable: false });

    app.start_ocr();

    assert!(Arc::ptr_eq(&app.ocr_run.as_ref().unwrap().progress, &progress));
    assert_eq!(app.toast.as_ref().unwrap().0, "Text recognition is already running");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_late_folder_choice_cannot_replace_a_running_batch_or_its_destination() {
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").unwrap();
    let dir = std::env::temp_dir().join(format!("pdfcraft-ocr-busy-{}", std::process::id()));
    let first = dir.join("first").to_string_lossy().into_owned();
    app.ocr_draft.output_folder = Some(first.clone());
    let progress = Arc::new(Mutex::new(BatchProgress { total: 2, ..Default::default() }));
    app.ocr_batch = Some(progress.clone());

    let files = vec![("scan.pdf".to_owned(), scan())];
    app.ocr_files(files.clone());
    assert_eq!(app.toast.take().unwrap().0, "Text recognition is already running");

    // A folder picker opened before this batch started can still return a destination.
    app.ocr_files_into(files, OcrSettings::default(), dir.join("second"));
    assert_eq!(app.toast.take().unwrap().0, "Text recognition is already running");
    assert!(Arc::ptr_eq(app.ocr_batch.as_ref().unwrap(), &progress));
    assert_eq!(app.ocr_draft.output_folder, Some(first));
}
