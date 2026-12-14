//! The quieter branches of text recognition: an unknown saved strategy, the scopes a run reads,
//! cancels with nothing to cancel, polls without a window, results for a document no view shows,
//! and the batch's per-file failures.

use super::*;

/// A one-page OCR result with one word, or a skipped page.
fn page(page: usize, skipped: bool) -> pdfcraft_engine::ocr::OcrPage {
    let words = if skipped {
        Vec::new()
    } else {
        vec![pdfcraft_engine::ocr::PlacedWord {
            text: "scanned".into(),
            origin: [72.0, 700.0],
            across: [60.0, 0.0],
            up: [0.0, 12.0],
            confidence: None,
            source: "ocrs".into(),
        }]
    };
    let skipped = skipped.then(|| "the page already has text".to_string());
    pdfcraft_engine::ocr::OcrPage { page, words, already_on_page: 0, skipped, notes: Vec::new() }
}

/// A finished run of `doc` with `found` as its result.
fn finished_run(app: &PdfCraftApp, doc: DocId, found: Vec<pdfcraft_engine::ocr::OcrPage>, automatic: Option<AutoOcr>) -> OcrRun {
    let progress = Arc::new(Mutex::new(OcrProgress { done: 1, total: 1, result: Some(Ok(found)), cancel: false }));
    OcrRun { doc, progress, guard: app.session.ocr_guard(doc).unwrap(), automatic, editable: false }
}

#[test]
fn an_unknown_saved_strategy_reads_as_primary_only() {
    let mut d = OcrDraft { engine: EngineChoice::Ocrs, strategy: MergeStrategy::RoverVote, ..OcrDraft::default() };
    d.apply_pref(&serde_json::json!({ "strategy": "bogus" }));
    assert_eq!(d.strategy, MergeStrategy::PrimaryOnly);
}

#[test]
fn a_run_of_the_current_page_or_a_range_starts() {
    for pages in [OcrPages::Current, OcrPages::Range] {
        let mut app = app_with(scan());
        app.set_option("language", "en").unwrap();
        app.run_inline = true;
        app.ocr_draft.engine = EngineChoice::Ocrs;
        app.ocr_draft.pages = pages;
        app.ocr_draft.from = 1;
        app.ocr_draft.to = 1;
        app.start_ocr();
        assert!(app.ocr_run.is_some() || app.toast.is_some(), "the run started or said why not");
    }
}

#[test]
fn cancels_with_nothing_running_change_nothing() {
    let mut app = PdfCraftApp::new();
    app.cancel_ocr_batch();
    app.cancel_ocr();
    assert!(app.ocr_batch.is_none() && app.ocr_run.is_none());
}

#[test]
fn a_batch_without_a_folder_asks_for_one() {
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").unwrap();
    app.ocr_draft.output_folder = None;
    app.export_dir_override = None;
    app.pick_override = Some(Vec::new()); // the folder dialog is cancelled
    app.ocr_files(vec![("a.pdf".into(), scan())]);
    app.process_picked();
    assert!(app.ocr_batch.is_none(), "nothing runs without a folder");
}

#[test]
fn a_batch_whose_engine_cannot_be_built_is_said() {
    // Tesseract is not installed where the tests run: the engines cannot be built.
    if pdfcraft_engine::ocr::engine_unavailable_reason(EngineChoice::Tesseract).is_none() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("pdfcraft-ocr-batch-cov-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").unwrap();
    app.run_inline = true;
    app.ocr_draft.engine = EngineChoice::Tesseract;
    app.export_dir_override = Some(dir.to_string_lossy().into_owned());
    app.ocr_files(vec![("a.pdf".into(), scan())]);
    assert!(app.ocr_batch.is_none(), "nothing runs");
    assert!(app.toast.is_some(), "the reason is said");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_running_batch_says_its_progress_once_and_asks_no_repaint_without_a_window() {
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").unwrap();
    assert!(app.ctx.is_none());
    app.ocr_batch = Some(Arc::new(Mutex::new(BatchProgress { done: 0, total: 2, ..Default::default() })));
    app.poll_ocr();
    assert_eq!(app.toast.as_ref().map(|t| t.0.as_str()), Some("Recognizing text… file 1 of 2"));
    app.poll_ocr();
    assert_eq!(app.toast.as_ref().map(|t| t.0.as_str()), Some("Recognizing text… file 1 of 2"), "said once, not again");
}

#[test]
fn a_running_page_recognition_asks_no_repaint_without_a_window() {
    let mut app = app_with(scan());
    app.set_option("language", "en").unwrap();
    let doc = app.active_ids().unwrap().1;
    let guard = app.session.ocr_guard(doc).unwrap();
    let progress = Arc::new(Mutex::new(OcrProgress { done: 0, total: 2, ..Default::default() }));
    app.ocr_run = Some(OcrRun { doc, progress, guard, automatic: None, editable: false });
    app.poll_ocr();
    assert!(app.ocr_run.is_some(), "still running");
}

#[test]
fn an_automatic_result_held_in_read_mode_asks_for_another_frame() {
    let mut app = app_with(scan());
    let context = egui::Context::default();
    let (send, repaints) = std::sync::mpsc::channel();
    context.set_repaint_observer(move |request| {
        let _ = send.send(request.delay);
    });
    app.ctx = Some(context);
    let doc = app.active_ids().unwrap().1;
    let generation = app.session.get(doc).unwrap().edit_generation();
    app.ocr_run = Some(finished_run(&app, doc, vec![page(0, false)], Some(AutoOcr { page: 0, generation })));
    app.mode = Mode::Read;
    app.poll_ocr();
    assert!(app.ocr_run.is_some(), "held");
    assert_eq!(repaints.try_recv().expect("a repaint is asked for"), std::time::Duration::from_millis(200));
}

#[test]
fn results_for_a_document_no_view_shows_are_applied_or_dropped() {
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").unwrap();
    let blank = Session::new().create_blank(612.0, 792.0, 3).unwrap();
    let doc = app.session.open("hidden.pdf", None, blank, None).unwrap();
    assert!(app.views.iter().all(|v| v.id != doc));

    // An automatic result for a document that changed since: dropped.
    let generation = app.session.get(doc).unwrap().edit_generation();
    app.ocr_run = Some(finished_run(&app, doc, vec![page(0, false)], Some(AutoOcr { page: 0, generation: generation + 1 })));
    app.poll_ocr();
    assert!(app.ocr_run.is_none());
    assert_eq!(app.session.get(doc).unwrap().can_undo(), None, "nothing was applied");

    // One page read and one already with text.
    app.ocr_run = Some(finished_run(&app, doc, vec![page(0, false), page(1, true)], None));
    app.poll_ocr();
    let said = app.toast.take().map(|t| t.0).unwrap_or_default();
    assert!(said.contains("; 1 page already had text"), "{said}");

    // One page read and two already with text.
    app.ocr_run = Some(finished_run(&app, doc, vec![page(0, false), page(1, true), page(2, true)], None));
    app.poll_ocr();
    let said = app.toast.take().map(|t| t.0).unwrap_or_default();
    assert!(said.contains("; 2 pages already had text"), "{said}");
}

#[test]
fn a_batch_names_a_file_that_is_no_pdf_and_survives_a_dead_progress_lock() {
    let recognizers = Recognizers { primary: Arc::new(Fake { confidence: 95.0 }), secondary: None };
    let files = vec![("bad.pdf".into(), b"not a pdf".to_vec())];
    let progress = Arc::new(Mutex::new(BatchProgress { total: files.len(), ..Default::default() }));
    poison(&progress);
    let msg = run_batch_files(files, OcrSettings::default(), &recognizers, true, &progress, |_, _| Ok(()));
    assert!(msg.contains("bad.pdf"), "{msg}");
}

#[test]
fn a_batch_writes_each_file_it_reads() {
    let pdf = Session::new().create_from_text("t", "fake scan").unwrap();
    let files = vec![("scan.pdf".into(), pdf.to_vec())];
    let progress = Mutex::new(BatchProgress { total: files.len(), ..Default::default() });
    let recognizers = Recognizers { primary: Arc::new(Fake { confidence: 95.0 }), secondary: None };
    let writes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let settings = OcrSettings { skip_text_pages: false, ..Default::default() };
    run_batch_files(files, settings, &recognizers, true, &progress, counting(&writes));
    assert_eq!(writes.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[test]
fn the_fake_engine_describes_itself() {
    let fake = Fake { confidence: 1.0 };
    assert_eq!(fake.id(), "fake");
    assert!(fake.available());
    assert_eq!(fake.languages(), vec![("en".to_string(), "English".to_string())]);
}
