use super::*;

fn source_frame(app: &mut PdfCraftApp, ctx: &egui::Context, events: Vec<egui::Event>) -> (Intents, egui::FullOutput) {
    // The 612 by 792 page fits at half scale with a 50 point margin on each side.
    let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(406.0, 436.0)));
    let mut intent = Intents::default();
    let mut output = ctx.run_ui(egui::RawInput { screen_rect, events, ..Default::default() }, |ui| {
        source_pane(app, ui, &Tokens::get(ctx), &mut intent);
    });
    output.textures_delta.clear();
    (intent, output)
}

fn button(pos: egui::Pos2, button: egui::PointerButton, pressed: bool) -> egui::Event {
    egui::Event::PointerButton { pos, button, pressed, modifiers: egui::Modifiers::NONE }
}

#[test]
fn source_drag_keeps_the_press_point_and_clips_to_the_page() {
    use egui::{Event::PointerMoved, PointerButton::Primary, pos2};
    let (mut app, _) = app_review(vec![vec![word("one", None)]]);
    let ctx = egui::Context::default();
    app.ctx = Some(ctx.clone());
    let start = pos2(95.0, 43.0);
    let end = pos2(24.0, 100.0);
    source_frame(&mut app, &ctx, vec![PointerMoved(start)]);
    source_frame(&mut app, &ctx, vec![button(start, Primary, true)]);
    // A single move crosses the drag threshold and reaches the left margin.
    source_frame(&mut app, &ctx, vec![PointerMoved(end)]);
    source_frame(&mut app, &ctx, vec![button(end, Primary, false)]);
    assert_eq!(app.ocr_verify.region, Some([0.0, 86.0, 90.0, 200.0]));
    assert!(app.ocr_verify.drag.is_none());
}

#[test]
fn source_click_skips_removed_words_and_the_menu_can_accept_the_page() {
    use egui::{
        Event::PointerMoved,
        PointerButton::{Primary, Secondary},
        pos2,
    };
    let (mut app, _) = app_review(vec![vec![word("old", None), word("kept", None)]]);
    assert!(app.ocr_verify.set_removed((0, 0), true));
    let ctx = egui::Context::default();
    app.ctx = Some(ctx.clone());
    let pos = pos2(95.0, 43.0);
    source_frame(&mut app, &ctx, vec![PointerMoved(pos)]);
    let (click, _) = source_frame(&mut app, &ctx, vec![button(pos, Primary, true), button(pos, Primary, false)]);
    assert_eq!(click.select_word, Some((0, 1)));

    source_frame(&mut app, &ctx, vec![button(pos, Secondary, true), button(pos, Secondary, false)]);
    let (_, menu) = source_frame(&mut app, &ctx, vec![]);
    let accept = menu
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == tl!("Accept entire page") => Some(text.pos + text.galley.size() * 0.5),
            _ => None,
        })
        .expect("page action in the source menu");
    source_frame(&mut app, &ctx, vec![PointerMoved(accept)]);
    let (action, _) = source_frame(&mut app, &ctx, vec![button(accept, Primary, true), button(accept, Primary, false)]);
    assert!(action.accept_page);
    assert!(!action.reject_page);
}

#[test]
fn review_intents_correct_verify_and_restore_the_selected_word() {
    let (mut app, _) = app_review(vec![vec![word("teh", Some(18.0)), word("other", Some(34.0))]]);
    let first = (0, 0);
    let second = (0, 1);
    apply(&mut app, Intents { select_word: Some(first), correct: Some("the".into()), ..Default::default() });
    assert_eq!(app.ocr_verify.text_of(first), Some("the"));
    assert_eq!(app.ocr_verify.correction, "the");

    apply(&mut app, Intents { set_word_verified: Some(true), dictionary_add: true, ..Default::default() });
    assert!(app.ocr_verify.review.verified.contains(&first));
    assert!(app.ocr_verify.review.dictionary.contains("the"));
    apply(&mut app, Intents { next_uncertain: true, ..Default::default() });
    assert_eq!(app.ocr_verify.selected, Some(second));

    apply(&mut app, Intents { set_removed: Some(true), ..Default::default() });
    assert!(app.ocr_verify.is_removed(second));
    apply(&mut app, Intents { undo: true, ..Default::default() });
    assert!(!app.ocr_verify.is_removed(second));
    assert_eq!(app.ocr_verify.text_of(second), Some("other"));

    apply(&mut app, Intents { prev_uncertain: true, ..Default::default() });
    assert_eq!(app.ocr_verify.selected, Some(second));
}

#[test]
fn review_intents_clear_restore_and_apply_only_the_current_page() {
    let (mut app, id) = app_review(vec![vec![word("first", Some(95.0))], vec![word("second", Some(95.0))]]);
    app.ocr_verify.select((0, 0));
    apply(&mut app, Intents { select_page: Some(1), toggle_page_verified: true, ..Default::default() });
    assert_eq!(app.ocr_verify.current, 1);
    assert_eq!(app.ocr_verify.selected, None);
    assert!(app.ocr_verify.review.verified_pages.contains(&1));

    apply(&mut app, Intents { reject_page: true, ..Default::default() });
    assert!(app.ocr_verify.page(1).expect("current page").words.is_empty());
    assert_eq!(app.ocr_verify.text_of((0, 0)), Some("first"));
    assert!(toast(&mut app).contains("were cleared"));

    apply(&mut app, Intents { undo: true, ..Default::default() });
    assert_eq!(app.ocr_verify.text_of((1, 0)), Some("second"));

    apply(&mut app, Intents { accept_page: true, ..Default::default() });
    assert!(toast(&mut app).contains("one undoable step"));
    apply(&mut app, Intents { accept_page: true, ..Default::default() });
    assert!(toast(&mut app).is_empty());
    assert!(page_text(&app.session, id, 0).is_empty());
    assert_eq!(page_text(&app.session, id, 1).matches("second").count(), 1);
}
