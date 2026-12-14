//! The Optimize dialog's rows and refusals: the compression and quality lists opened, a
//! discarded category taken back, the audit's graphics row, and runs with nothing to run on.

use super::*;

/// Draw `draw` for one frame with `events`, returning everything it painted.
fn frame(ctx: &egui::Context, events: Vec<egui::Event>, draw: &mut dyn FnMut(&mut egui::Ui)) -> egui::FullOutput {
    let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0)));
    let mut output = ctx.run_ui(egui::RawInput { screen_rect, events, ..Default::default() }, |ui| draw(ui));
    output.textures_delta.clear();
    output
}

/// Where a frame painted `label`, if it did.
fn painted_at(output: &egui::FullOutput, label: &str) -> Option<egui::Pos2> {
    output.shapes.iter().find_map(|shape| match &shape.shape {
        egui::Shape::Text(text) if text.galley.text() == label => Some(text.pos + text.galley.size() * 0.5),
        _ => None,
    })
}

/// Click what `draw` painted as `label`, then draw one more frame (where a popup opens).
fn click(ctx: &egui::Context, label: &str, draw: &mut dyn FnMut(&mut egui::Ui)) -> egui::FullOutput {
    use egui::{Event::PointerButton, Event::PointerMoved, PointerButton::Primary};
    let first = frame(ctx, Vec::new(), draw);
    let at = painted_at(&first, label).unwrap_or_else(|| panic!("{label} is drawn"));
    frame(ctx, vec![PointerMoved(at)], draw);
    let press = PointerButton { pos: at, button: Primary, pressed: true, modifiers: egui::Modifiers::NONE };
    let release = PointerButton { pos: at, button: Primary, pressed: false, modifiers: egui::Modifiers::NONE };
    frame(ctx, vec![press, release], draw);
    frame(ctx, Vec::new(), draw)
}

#[test]
fn the_summary_names_optimized_images_alone() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut r = OptimizeReport::default();
    r.optimize.images_resampled = 2;
    assert_eq!(summary(&r), "; 2 images optimized");
}

#[test]
fn the_compression_and_quality_lists_open() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut s = Settings::default().color;
    for compression in [Compression::Flate, Compression::Retain] {
        let ctx = egui::Context::default();
        s.compression = compression;
        let shown = if compression == Compression::Flate { tl!("ZIP") } else { tl!("Retain existing") };
        let popup = click(&ctx, shown, &mut |ui| image_row(ui, "colour", "Colour Images", &mut s));
        assert!(painted_at(&popup, "JPEG").is_some(), "the list is open");
    }
    let ctx = egui::Context::default();
    s.compression = Compression::Jpeg(60);
    let popup = click(&ctx, tl!("Medium"), &mut |ui| image_row(ui, "colour", "Colour Images", &mut s));
    assert!(painted_at(&popup, tl!("Maximum")).is_some(), "the qualities are listed");
}

#[test]
fn the_monochrome_compression_list_opens() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let ctx = egui::Context::default();
    let mut m = Settings::default().mono;
    m.compression = MonoCompression::Retain;
    frame(&ctx, Vec::new(), &mut |ui| mono_row(ui, &mut m));
    m.compression = MonoCompression::Jbig2;
    let popup = click(&ctx, tl!("JBIG2 (lossless)"), &mut |ui| mono_row(ui, &mut m));
    assert!(painted_at(&popup, tl!("CCITT Group 4")).is_some(), "the list is open");
}

#[test]
fn a_discarded_category_can_be_taken_back() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let ctx = egui::Context::default();
    let mut list = vec![Hidden::Metadata];
    click(&ctx, tl!("Document information"), &mut |ui| discard_box(ui, &mut list, Hidden::Metadata, "Document information"));
    assert!(list.is_empty());
}

#[test]
fn the_dialogs_cancel_asks_to_close() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let ctx = egui::Context::default();
    let mut d = OptimizeDraft::default();
    let mut answer = (false, false);
    let t = Tokens::get(&ctx);
    click(&ctx, tl!("Cancel"), &mut |ui| {
        let a = body(ui, &mut d, &t);
        answer.0 |= a.0;
        answer.1 |= a.1;
    });
    assert!(answer.1, "Cancel was clicked");
}

#[test]
fn the_audit_names_graphics_objects_apart_from_search_patterns() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let ctx = egui::Context::default();
    let rows = [pdfcraft_engine::optimize::SpaceUse { category: pdfcraft_engine::optimize::SpaceCategory::Patterns, bytes: 10, percent: 100.0 }];
    let t = Tokens::get(&ctx);
    let out = frame(&ctx, Vec::new(), &mut |ui| audit_table(ui, &rows, &t));
    assert!(painted_at(&out, tl!("Patterns (graphics objects)")).is_some());
}

#[test]
fn nothing_open_or_nothing_running_changes_nothing() {
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").unwrap();
    app.refresh_space_audit();
    assert!(app.space_audit.is_empty() && app.space_audit_of.is_none());
    app.cancel_optimize();
    assert!(app.optimize_run.is_none());

    // A document closed before its run starts: the failure is said.
    app.open_bytes("notes.txt", None, b"hello".to_vec()).unwrap();
    let (_, id) = app.active_ids().unwrap();
    app.session.close(id);
    app.run_optimize(id, OptimizeKind::Advanced, &Settings::default(), &[], None);
    assert!(app.optimize_run.is_none());
    assert!(app.toast.take().is_some_and(|t| !t.0.is_empty()));
}

#[test]
fn a_worker_that_died_holding_the_lock_ends_the_run() {
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").unwrap();
    app.open_bytes("notes.txt", None, b"hello".to_vec()).unwrap();
    let (_, doc) = app.active_ids().unwrap();
    let progress = Arc::new(Mutex::new(OptimizeProgress::default()));
    let held = progress.clone();
    let _ = std::thread::spawn(move || {
        let _lock = held.lock();
        panic!("the worker died");
    })
    .join();
    app.optimize_run = Some(OptimizeRun { doc, kind: OptimizeKind::Advanced, destination: None, progress });
    app.poll_optimize();
    assert!(app.optimize_run.is_none() && app.progress_notice.is_none());
    assert_eq!(app.toast.take().map(|t| t.0).as_deref(), Some("Couldn't optimize the file"));
}
