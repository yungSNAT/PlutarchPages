//! The review's refusals and quieter branches: the guards that ignore an action, the
//! dictionary file's failures, the intents the screen hands to [`apply`], and the panes drawn
//! for a skipped page, an empty page or a word that is gone.

use super::*;
use egui_kittest::{Harness, kittest::Queryable};

fn review_screen(mut app: PdfCraftApp) -> Harness<'static, PdfCraftApp> {
    app.set_option("language", "en").unwrap();
    app.ocr_verify.open = true;
    let mut ready = false;
    let mut h = Harness::builder().with_size(egui::vec2(1500.0, 950.0)).build_ui_state(
        move |ui, app| {
            if !ready {
                crate::theme::install_fonts(ui.ctx());
                ready = true;
                return;
            }
            show(app, ui);
        },
        app,
    );
    h.run_steps(3);
    h
}

/// One frame of a single pane, as the screen draws it, with the intents it asked for.
fn pane_frame(
    app: &mut PdfCraftApp,
    ctx: &egui::Context,
    events: Vec<egui::Event>,
    pane: fn(&mut PdfCraftApp, &mut egui::Ui, &Tokens, &mut Intents),
) -> (Intents, egui::FullOutput) {
    let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(406.0, 436.0)));
    let mut intent = Intents::default();
    let mut output = ctx.run_ui(egui::RawInput { screen_rect, events, ..Default::default() }, |ui| {
        pane(app, ui, &Tokens::get(ctx), &mut intent);
    });
    output.textures_delta.clear();
    (intent, output)
}

fn button(pos: egui::Pos2, button: egui::PointerButton, pressed: bool) -> egui::Event {
    egui::Event::PointerButton { pos, button, pressed, modifiers: egui::Modifiers::NONE }
}

/// Every text a frame painted.
fn painted(output: &egui::FullOutput) -> Vec<String> {
    output
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
            _ => None,
        })
        .collect()
}

/// Where a frame painted `label`.
fn painted_at(output: &egui::FullOutput, label: &str) -> egui::Pos2 {
    output
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == label => Some(text.pos + text.galley.size() * 0.5),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{label} is painted"))
}

/// Open the source pane's context menu over the first word and choose `label` from it.
fn source_menu_pick(app: &mut PdfCraftApp, label: &str) -> Intents {
    use egui::{
        Event::PointerMoved,
        PointerButton::{Primary, Secondary},
        pos2,
    };
    let ctx = egui::Context::default();
    app.ctx = Some(ctx.clone());
    let pos = pos2(95.0, 43.0);
    pane_frame(app, &ctx, vec![PointerMoved(pos)], source_pane);
    pane_frame(app, &ctx, vec![button(pos, Secondary, true), button(pos, Secondary, false)], source_pane);
    let (_, menu) = pane_frame(app, &ctx, vec![], source_pane);
    let at = painted_at(&menu, label);
    pane_frame(app, &ctx, vec![PointerMoved(at)], source_pane);
    pane_frame(app, &ctx, vec![button(at, Primary, true), button(at, Primary, false)], source_pane).0
}

#[test]
fn a_dictionary_word_and_an_empty_word_never_ask_for_review() {
    let page = OcrPage {
        already_on_page: 0,
        page: 0,
        words: vec![word("Hello", Some(5.0)), word("  ", Some(5.0)), word("zzq", Some(5.0))],
        skipped: None,
        notes: Vec::new(),
    };
    let mut review = Review::default();
    review.dictionary.insert("hello".into());
    assert!(!is_uncertain(&page, (0, 0), &review), "a dictionary word is settled");
    assert!(!is_uncertain(&page, (0, 1), &review), "an empty word is not asked about");
    assert!(is_uncertain(&page, (0, 2), &review));
}

#[test]
fn a_missing_dictionary_file_reads_empty_and_an_unreadable_one_is_an_error() {
    let dir = std::env::temp_dir().join(format!("pdfcraft-ocr-dict-cov-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("fixture");
    assert_eq!(read_dictionary(&dir.join("absent.txt")), Ok(String::new()));
    // A path through a regular file cannot be opened, and that is not "not found".
    let file = dir.join("file");
    std::fs::write(&file, b"x").expect("fixture");
    assert!(read_dictionary(&file.join("ocr-dictionary-en.txt")).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_invalid_dictionary_language_is_said_on_load() {
    let mut v = OcrVerify { dictionary_dir: Some(std::env::temp_dir()), dictionary_language: "e n".into(), ..Default::default() };
    v.load_dictionary_pref();
    assert_eq!(v.message, "invalid OCR dictionary language");
}

#[test]
fn review_edits_that_change_nothing_or_come_outside_a_review_are_refused() {
    let mut s = Session::new();
    let (_, mut v) = loaded(&mut s, &[Some(5.0), Some(5.0)]);
    assert!(!v.correct((0, 0), "w"), "the same text is no correction");
    assert!(!v.set_word_verified((0, 0), false), "already unverified");
    assert!(!v.replace_page_words(7, vec![word("x", None)]), "no such page");
    // A word restored after a removal: the undo takes it out again.
    assert!(v.set_removed((0, 1), true));
    assert!(v.set_removed((0, 1), false));
    assert!(v.undo());
    assert!(v.is_removed((0, 1)), "the undone restore removes the word again");

    let mut idle = OcrVerify::default();
    assert!(!idle.add_to_dictionary("w", "en"));
    assert!(!idle.undo());
    assert_eq!(idle.accept_page(&mut s, 0), Ok(0));
    assert!(!idle.replace_page_words(0, Vec::new()));
    assert_eq!(idle.editable_output(&s).map(|_| ()), Err("the review is not ready".to_string()));
}

#[test]
fn adding_to_the_dictionary_refuses_another_language_and_a_known_word() {
    let mut s = Session::new();
    let (_, mut v) = loaded(&mut s, &[Some(5.0)]);
    v.dictionary_language = "en".into();
    assert!(!v.add_to_dictionary("word", "de"));
    assert_eq!(v.message, "The dictionary language differs from the captured recognition");
    v.review.dictionary.insert("word".into());
    assert!(!v.add_to_dictionary("Word", "en"), "already in the dictionary");
}

#[test]
fn rejecting_an_empty_page_changes_nothing() {
    let mut s = Session::new();
    let (_, mut v) = blank_review(&mut s, vec![vec![]]);
    assert!(!v.reject_page(0));
    assert!(v.review.history.is_empty());
}

#[test]
fn walking_back_without_a_listed_selection_starts_from_the_last_uncertain_word() {
    let mut s = Session::new();
    let (_, mut v) = loaded(&mut s, &[Some(5.0), Some(95.0), Some(5.0)]);
    assert!(v.goto_uncertain(false));
    assert_eq!(v.selected, Some((0, 2)), "nothing selected: the last one");
    v.select((0, 1)); // a confident word is not in the list
    assert!(v.goto_uncertain(false));
    assert_eq!(v.selected, Some((0, 2)));
}

#[test]
fn accepting_after_every_page_was_accepted_ends_the_review() {
    let mut s = Session::new();
    let (_, mut v) = blank_review(&mut s, vec![vec![word_at("one", 72.0)]]);
    assert_eq!(v.accept_page(&mut s, 0), Ok(1));
    assert_eq!(v.accept(&mut s), Ok(0), "nothing is left to write");
    assert_eq!(v.phase, Phase::Idle);
}

#[test]
fn cancel_reaches_a_running_worker_and_is_ignored_otherwise() {
    let progress = Arc::new(Mutex::new(ocr_ui::OcrProgress::default()));
    let mut v = OcrVerify { phase: Phase::Running, progress: Some(progress.clone()), ..Default::default() };
    v.cancel();
    assert!(v.cancelled);
    assert!(progress.lock().expect("progress").cancel);
    let mut no_worker = OcrVerify { phase: Phase::Running, ..Default::default() };
    no_worker.cancel();
    assert!(no_worker.cancelled);
    let mut idle = OcrVerify::default();
    idle.cancel();
    assert!(!idle.cancelled);
    // Nothing to cancel: nothing happens.
    idle.cancel_reread();
    assert!(idle.reread.is_none());
}

#[test]
fn rereads_and_runs_are_refused_outside_their_phase() {
    let (mut app, _) = app_review(vec![vec![word("one", Some(95.0))]]);
    app.ocr_verify.phase = Phase::Running;
    with_state(&mut app, |v, app| v.start_reread(app, 0, None));
    assert!(app.ocr_verify.reread.is_none(), "never under a run");
    with_state(&mut app, OcrVerify::start_run);
    assert!(app.ocr_verify.progress.is_none(), "a second run is not started");
    app.ocr_verify.reread = Some(Reread { page: 0, region: None, progress: Arc::new(Mutex::new(RereadProgress::default())) });
    with_state(&mut app, OcrVerify::poll_reread);
    assert!(app.ocr_verify.reread.is_some(), "not polled outside the review");
}

#[test]
fn polls_without_a_window_ask_for_no_repaint() {
    let (mut app, _) = app_review(vec![vec![word("one", Some(95.0))]]);
    assert!(app.ctx.is_none());
    app.ocr_verify.reread = Some(Reread { page: 0, region: None, progress: Arc::new(Mutex::new(RereadProgress::default())) });
    with_state(&mut app, OcrVerify::poll_reread);
    assert!(app.ocr_verify.reread.is_some(), "still reading");
    app.ocr_verify.reread = None;
    let progress = Arc::new(Mutex::new(ocr_ui::OcrProgress { done: 0, total: 2, ..Default::default() }));
    app.ocr_verify.phase = Phase::Running;
    app.ocr_verify.progress = Some(progress);
    with_state(&mut app, OcrVerify::poll);
    assert_eq!(app.ocr_verify.message, "Recognizing text… page 1 of 2");
}

#[test]
fn a_finished_page_reread_replaces_the_words_and_a_vanished_page_is_said() {
    let (mut app, _) = app_review(vec![vec![word("one", Some(95.0))]]);
    app.ocr_verify.reread = Some(finished_reread(None, Ok(vec![word("two", Some(95.0)), word("three", Some(95.0))])));
    with_state(&mut app, OcrVerify::poll_reread);
    assert_eq!(app.ocr_verify.text_of((0, 1)), Some("three"));
    assert!(app.ocr_verify.message.contains("The page was read again"), "{}", app.ocr_verify.message);
    assert!(toast(&mut app).contains("read again"));

    let mut gone = finished_reread(None, Ok(vec![word("late", Some(95.0))]));
    gone.page = 5;
    app.ocr_verify.reread = Some(gone);
    with_state(&mut app, OcrVerify::poll_reread);
    assert!(toast(&mut app).contains("the page is gone"));
}

#[test]
fn an_inline_region_reread_lands_as_a_result() {
    let (mut app, _) = app_review(vec![vec![word("one", Some(95.0))]]);
    app.ocr_draft.engine = EngineChoice::Ocrs;
    with_state(&mut app, |v, app| v.start_reread(app, 0, Some([4.0, 4.0, 300.0, 200.0])));
    let reread = app.ocr_verify.reread.as_ref().expect("in flight");
    // Inline, the worker is done: with models it found no text on the blank page, without
    // them it failed to start the engine. Either way the words are not replaced.
    assert!(reread.progress.lock().expect("progress").result.as_ref().is_some_and(Result::is_err));
    with_state(&mut app, OcrVerify::poll_reread);
    assert_eq!(app.ocr_verify.text_of((0, 0)), Some("one"));
}

#[test]
fn a_run_of_the_current_page_or_a_range_reads_those_pages() {
    for pages in [ocr_ui::OcrPages::Current, ocr_ui::OcrPages::Range] {
        let (mut app, _) = app_review(vec![vec![], vec![]]);
        app.ocr_draft.engine = EngineChoice::Ocrs;
        app.ocr_draft.pages = pages;
        app.ocr_draft.from = 2;
        app.ocr_draft.to = 2;
        with_state(&mut app, OcrVerify::start_run);
        assert_ne!(app.ocr_verify.phase, Phase::Running, "an inline run is over");
    }
}

#[test]
fn screen_intents_reach_the_review() {
    let (mut app, _) = app_review(vec![vec![word("one", Some(5.0))], vec![word("two", Some(5.0))]]);
    app.ocr_draft.engine = EngineChoice::Ocrs;
    app.ocr_verify.open = true;
    // Showing another page keeps no selection on it, and none was there.
    apply(&mut app, Intents { select_page: Some(1), ..Default::default() });
    assert_eq!(app.ocr_verify.current, 1);
    apply(&mut app, Intents { exit: true, ..Default::default() });
    assert!(!app.ocr_verify.open);

    // A region re-read with no region drawn does nothing; with one it runs (inline here).
    apply(&mut app, Intents { reocr_region: true, ..Default::default() });
    assert!(app.ocr_verify.reread.is_none());
    app.ocr_verify.region = Some([4.0, 4.0, 300.0, 200.0]);
    apply(&mut app, Intents { reocr_region: true, ..Default::default() });
    assert!(app.ocr_verify.reread.is_some());
    apply(&mut app, Intents { cancel_reread: true, ..Default::default() });
    assert!(app.ocr_verify.reread.as_ref().expect("in flight").progress.lock().expect("progress").cancel);
    app.ocr_verify.reread = None;
    apply(&mut app, Intents { reocr_page: true, ..Default::default() });
    assert!(app.ocr_verify.reread.is_some());
    app.ocr_verify.reread = None;

    // Rejecting an empty page is silent.
    assert!(app.ocr_verify.reject_page(1));
    toast(&mut app);
    apply(&mut app, Intents { reject_page: true, ..Default::default() });
    assert!(toast(&mut app).is_empty());

    apply(&mut app, Intents { cancel: true, ..Default::default() });
    assert!(!app.ocr_verify.cancelled, "nothing runs");
    apply(&mut app, Intents { run: true, ..Default::default() });
    assert_ne!(app.ocr_verify.phase, Phase::Running, "an inline run is over");
}

#[test]
fn a_page_accept_of_a_changed_document_is_said() {
    let (mut app, id) = app_review(vec![vec![word_at("one", 72.0)]]);
    app.session.apply(id, pdfcraft_engine::Edit::RotatePages { pages: vec![0], degrees: 90 }).expect("an edit");
    apply(&mut app, Intents { accept_page: true, ..Default::default() });
    assert!(toast(&mut app).contains("changed"));
}

#[test]
fn accept_outside_a_review_or_with_no_words_is_said_or_ignored() {
    let mut app = PdfCraftApp::new();
    with_state(&mut app, do_accept);
    assert!(toast(&mut app).is_empty(), "nothing to accept");
    app.ocr_draft.output_mode = OutputMode::EditableText;
    with_state(&mut app, do_accept);
    assert!(toast(&mut app).contains("not ready"));

    let (mut app, _) = app_review(vec![vec![word("one", Some(95.0))]]);
    assert!(app.ocr_verify.set_removed((0, 0), true));
    with_state(&mut app, do_accept);
    assert!(toast(&mut app).contains("no words"));
}

#[test]
fn an_accept_of_a_document_without_a_view_still_applies() {
    let mut app = PdfCraftApp::new();
    let text = app.session.create_from_text("t", "Recognize these scanned words").expect("fixture");
    let id = app.session.open("t.pdf", None, text, None).expect("fixture");
    let job = app.session.ocr_job(id, &[0], OcrSettings::default()).expect("fixture");
    let page = OcrPage { already_on_page: 0, page: 0, words: vec![word("w", Some(95.0))], skipped: None, notes: Vec::new() };
    app.ocr_verify.load(id, job.guard.clone(), vec![page]);
    with_state(&mut app, do_accept);
    assert_eq!(app.ocr_verify.phase, Phase::Idle);
}

#[test]
fn the_editable_copy_never_overwrites_its_source() {
    let dir = std::env::temp_dir().join(format!("pdfcraft-ocr-source-cov-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("fixture");
    // The document is named `t.pdf` but lives at `t_ocr.pdf`: its default output name is its own file.
    let source = dir.join("t_ocr.pdf");
    let mut app = PdfCraftApp::new();
    let text = app.session.create_from_text("t", "Recognize these scanned words").expect("fixture");
    std::fs::write(&source, text.as_slice()).expect("fixture");
    let id = app.session.open("t.pdf", Some(source.to_string_lossy().into_owned()), text, None).expect("fixture");
    let job = app.session.ocr_job(id, &[0], OcrSettings::default()).expect("fixture");
    let page = OcrPage { already_on_page: 0, page: 0, words: vec![word("w", Some(95.0))], skipped: None, notes: Vec::new() };
    app.ocr_verify.load(id, job.guard.clone(), vec![page]);
    app.ocr_draft.output_mode = OutputMode::EditableText;
    let before = std::fs::read(&source).expect("fixture");

    app.export_dir_override = Some(dir.to_string_lossy().into_owned());
    with_state(&mut app, do_accept);
    assert!(toast(&mut app).contains("source file"));
    app.export_dir_override = None;
    app.pick_override = Some(vec![source.to_string_lossy().into_owned()]);
    with_state(&mut app, do_accept);
    app.process_picked();
    assert!(toast(&mut app).contains("source file"));
    assert_eq!(std::fs::read(&source).expect("fixture"), before, "the source is untouched");
    assert_eq!(app.ocr_verify.phase, Phase::ReviewReady);

    // A new file beside it is not the source.
    let other = dir.join("new.pdf");
    app.pick_override = Some(vec![other.to_string_lossy().into_owned()]);
    with_state(&mut app, do_accept);
    app.process_picked();
    assert!(other.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_text_pane_says_why_a_page_has_no_words() {
    let (mut app, _) = app_review(vec![vec![], vec![word("one", None)]]);
    let ctx = egui::Context::default();
    let (_, out) = pane_frame(&mut app, &ctx, vec![], text_pane);
    assert!(painted(&out).iter().any(|t| t == tl!("OCR complete — no text recognized on this page.")));
    app.ocr_verify.pages[1].skipped = Some("this page was skipped".into());
    app.ocr_verify.current = 1;
    let (_, out) = pane_frame(&mut app, &ctx, vec![], text_pane);
    assert!(painted(&out).iter().any(|t| t == "this page was skipped"));
}

#[test]
fn the_inspector_says_when_the_selected_word_is_gone_and_adds_to_the_dictionary() {
    use egui::{Event::PointerMoved, PointerButton::Primary};
    let (mut app, _) = app_review(vec![vec![word("one", Some(5.0))]]);
    app.ocr_verify.selected = Some((0, 9));
    let ctx = egui::Context::default();
    let (_, out) = pane_frame(&mut app, &ctx, vec![], inspector);
    assert!(painted(&out).iter().any(|t| t == tl!("The selected word is gone; choose another")));

    app.ocr_verify.select((0, 0));
    let (_, out) = pane_frame(&mut app, &ctx, vec![], inspector);
    let at = painted_at(&out, tl!("+ Dictionary"));
    pane_frame(&mut app, &ctx, vec![PointerMoved(at)], inspector);
    let (n, _) = pane_frame(&mut app, &ctx, vec![button(at, Primary, true), button(at, Primary, false)], inspector);
    assert!(n.dictionary_add);
}

#[test]
fn the_source_menu_rereads_and_rejects() {
    let (mut app, _) = app_review(vec![vec![word("one", None)]]);
    app.ocr_verify.region = Some([4.0, 4.0, 300.0, 200.0]);
    assert!(source_menu_pick(&mut app, tl!("Re-OCR this region")).reocr_region);
    assert!(source_menu_pick(&mut app, tl!("Re-OCR entire page")).reocr_page);
    assert!(source_menu_pick(&mut app, tl!("Reject entire page")).reject_page);
}

#[test]
fn a_drag_too_small_to_be_a_region_draws_none() {
    use egui::{Event::PointerMoved, PointerButton::Primary, pos2};
    let (mut app, _) = app_review(vec![vec![word("one", None)]]);
    let ctx = egui::Context::default();
    app.ctx = Some(ctx.clone());
    let (start, end) = (pos2(95.0, 43.0), pos2(125.0, 43.0));
    pane_frame(&mut app, &ctx, vec![PointerMoved(start)], source_pane);
    pane_frame(&mut app, &ctx, vec![button(start, Primary, true)], source_pane);
    pane_frame(&mut app, &ctx, vec![PointerMoved(end)], source_pane);
    pane_frame(&mut app, &ctx, vec![button(end, Primary, false)], source_pane);
    assert_eq!(app.ocr_verify.region, None, "a flat drag has no area");
}

#[test]
fn the_screen_shows_a_failure_a_skipped_page_and_every_engine_label() {
    let (mut app, _) = app_review(vec![vec![word("one", None)], vec![]]);
    app.ocr_verify.pages[1].skipped = Some("skipped for the test".into());
    app.ocr_verify.phase = Phase::RecoverableError;
    app.ocr_verify.message = "the run failed".into();
    app.ocr_draft.engine = EngineChoice::Tesseract;
    app.ocr_draft.strategy = MergeStrategy::ConfidenceWeighted;
    let mut h = review_screen(app);
    h.get_by_label("the run failed");
    h.state_mut().ocr_draft.engine = EngineChoice::Auto;
    h.run_steps(2);
}

#[test]
fn choosing_automatic_moves_a_primary_only_strategy_to_its_default() {
    let (mut app, _) = app_review(vec![vec![word("one", None)]]);
    app.ocr_draft.engine = EngineChoice::Ocrs;
    app.ocr_draft.strategy = MergeStrategy::PrimaryOnly;
    let mut h = review_screen(app);
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Engine").click();
    h.run_steps(2);
    h.get_by_label("Automatic").click();
    h.run_steps(2);
    // Automatic is enabled only where one of its engines can run.
    if pdfcraft_engine::ocr::engine_unavailable_reason(EngineChoice::Auto).is_none() {
        assert_eq!(h.state().ocr_draft.engine, EngineChoice::Auto);
        assert_eq!(h.state().ocr_draft.strategy, EngineChoice::Auto.default_strategy());
    }
}

#[test]
fn the_toolbar_runs_cancels_and_exits() {
    let (mut app, _) = app_review(vec![vec![word("one", None)]]);
    app.ocr_draft.engine = EngineChoice::Ocrs;
    let mut h = review_screen(app);
    h.get_by_label("Run OCR").click();
    h.run_steps(2);
    assert_ne!(h.state().ocr_verify.phase, Phase::Running, "an inline run is over");

    let progress = Arc::new(Mutex::new(ocr_ui::OcrProgress { total: 1, ..Default::default() }));
    h.state_mut().ocr_verify.phase = Phase::Running;
    h.state_mut().ocr_verify.progress = Some(progress.clone());
    h.run_steps(2);
    h.get_by_label("Cancel").click();
    h.run_steps(2);
    assert!(progress.lock().expect("progress").cancel, "the cancel reached the worker");
    h.state_mut().ocr_verify.phase = Phase::ReviewReady;
    h.state_mut().ocr_verify.progress = None;

    let reread = Arc::new(Mutex::new(RereadProgress::default()));
    h.state_mut().ocr_verify.reread = Some(Reread { page: 0, region: None, progress: reread.clone() });
    h.run_steps(2);
    h.get_by_label("Cancel re-read").click();
    h.run_steps(2);
    assert!(reread.lock().expect("progress").cancel);
    h.state_mut().ocr_verify.reread = None;
    h.run_steps(2);

    h.get_by_label("Exit").click();
    h.run_steps(2);
    assert!(!h.state().ocr_verify.open);
}
