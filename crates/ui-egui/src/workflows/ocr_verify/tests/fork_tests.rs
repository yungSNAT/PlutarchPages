use super::*;
use egui::accesskit::Role;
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

#[test]
fn undoing_a_suggestion_restores_the_word_and_its_correction_field() {
    let (mut app, id) = app_review(vec![vec![word("helo", Some(15.0))]]);
    app.ocr_verify.review.dictionary.insert("hello".into());
    let mut h = review_screen(app);
    h.get_by_label("helo").click();
    h.run_steps(2);
    h.get_by_label("hello").click_accesskit();
    h.run_steps(2);
    assert_eq!(h.state().ocr_verify.correction, "hello");
    h.get_by_label("Undo").click_accesskit();
    h.run_steps(2);
    assert_eq!(h.state().ocr_verify.text_of((0, 0)), Some("helo"));
    assert_eq!(h.state().ocr_verify.correction, "helo");
    assert_eq!(h.get_by_role(Role::TextInput).value().as_deref(), Some("helo"));
    h.get_by_label("Accept").click();
    h.run_steps(3);
    assert_eq!(page_text(&h.state().session, id, 0).trim(), "helo");
}

#[test]
fn repeated_undo_preserves_typed_text_even_when_it_matches_an_earlier_correction() {
    let (mut app, _) = app_review(vec![vec![word("original", None)]]);
    app.ocr_verify.select((0, 0));
    for text in ["draft", "final"] {
        apply(&mut app, Intents { correct: Some(text.into()), ..Default::default() });
    }
    let mut h = review_screen(app);
    h.get_by_role(Role::TextInput).focus();
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.run_steps(2);
    h.get_by_role(Role::TextInput).type_text("draft");
    h.run_steps(2);
    assert_eq!(h.state().ocr_verify.text_of((0, 0)), Some("final"));
    for restored in ["draft", "original"] {
        h.get_by_label("Undo").click_accesskit();
        h.run_steps(2);
        assert_eq!(h.state().ocr_verify.text_of((0, 0)), Some(restored));
        assert_eq!(h.get_by_role(Role::TextInput).value().as_deref(), Some("draft"));
    }
    h.get_by_role(Role::TextInput).focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
    assert_eq!(h.state().ocr_verify.text_of((0, 0)), Some("draft"));
    h.get_by_label("Undo").click_accesskit();
    h.run_steps(2);
    assert_eq!(h.get_by_role(Role::TextInput).value().as_deref(), Some("original"));
}

#[test]
fn undo_keeps_a_newer_draft_and_never_edits_another_selected_word() {
    let (mut app, _) = app_review(vec![vec![word("one", None), word("two", None)]]);
    let v = &mut app.ocr_verify;
    v.select((0, 0));
    assert!(v.correct((0, 0), "first"));
    v.correction = "unfinished".into();
    assert!(v.undo());
    assert_eq!(v.text_of((0, 0)), Some("one"));
    assert_eq!(v.correction, "unfinished");

    assert!(v.correct((0, 0), "two"));
    v.select((0, 1));
    assert!(v.undo());
    assert_eq!(v.correction, "two");
}

#[test]
fn undoing_a_reread_drops_the_selection_that_belonged_to_the_new_words() {
    let (mut app, _) = app_review(vec![vec![word("original", None)]]);
    let v = &mut app.ocr_verify;
    assert!(v.replace_page_words(0, vec![word("replacement", None)]));
    v.select((0, 0));
    assert!(v.undo());
    assert_eq!(v.text_of((0, 0)), Some("original"));
    assert_eq!(v.selected, None);
}

#[test]
fn undo_walks_back_word_and_page_marks_in_order() {
    let (app, _) = app_review(vec![vec![word("one", Some(12.0))], vec![word("two", Some(18.0))]]);
    let mut h = review_screen(app);
    h.get_by_label("Next uncertain").click();
    h.run_steps(3);
    assert_eq!(h.state().ocr_verify.selected, Some((0, 0)));
    for label in ["Verified", "Verified", "Page verified", "Page verified"] {
        h.get_by_label(label).click_accesskit();
        h.run_steps(2);
    }
    for (word, page) in [(false, true), (false, false), (true, false), (false, false)] {
        h.get_by_label("Undo").click_accesskit();
        h.run_steps(2);
        let review = &h.state().ocr_verify.review;
        assert_eq!(review.verified.contains(&(0, 0)), word);
        assert_eq!(review.verified_pages.contains(&0), page);
    }
    h.get_by_label("Previous uncertain").click();
    h.run_steps(2);
    assert_eq!(h.state().ocr_verify.selected, Some((1, 0)));
    h.get_by_label("Page 1 · 1").click();
    h.run_steps(2);
    assert_eq!(h.state().ocr_verify.current, 0);
    assert_eq!(h.state().ocr_verify.selected, None);
    h.get_by_label("Reject").click();
    h.run_steps(2);
    assert_eq!(h.state().ocr_verify.phase, Phase::Idle);
}

#[test]
fn review_settings_expose_their_names_and_apply_the_chosen_options() {
    let (mut app, _) = app_review(vec![vec![word("one", None)]]);
    app.ocr_draft.language = "unknown".into();
    app.ocr_draft.strategy = MergeStrategy::PrimaryOnly;
    app.ocr_draft.output_mode = OutputMode::Searchable;
    let mut h = review_screen(app);
    h.get_by_role_and_label(Role::SpinButton, "From");
    h.get_by_role_and_label(Role::SpinButton, "to");
    h.get_by_role_and_label(Role::ComboBox, "Engine").click();
    h.run_steps(2);
    h.get_by_label("Automatic");
    h.get_by_label("Tesseract");
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    for (setting, option) in [("Document language", "English"), ("Combine engines", "ROVER vote"), ("Output", "Editable text")] {
        h.get_by_role_and_label(Role::ComboBox, setting).click();
        h.run_steps(2);
        h.get_by_label(option).click();
        h.run_steps(2);
    }
    assert_eq!(h.state().ocr_draft.language, "en");
    assert_eq!(h.state().ocr_draft.strategy, MergeStrategy::RoverVote);
    assert_eq!(h.state().ocr_draft.output_mode, OutputMode::EditableText);
    h.get_by_role_and_label(Role::ComboBox, "Output").click();
    h.run_steps(2);
    h.get_by_label("Searchable Image (Exact)").click();
    h.run_steps(2);
    assert_eq!(h.state().ocr_draft.output_mode, OutputMode::Searchable);
}

fn source_frame(app: &mut PdfCraftApp, ctx: &egui::Context, events: Vec<egui::Event>) -> (Intents, egui::FullOutput) {
    // The 612 by 792 page fits at half scale with a 50 point margin on each side, above the 54
    // points kept for the legend and the message row.
    let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(406.0, 450.0)));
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

/// The room for the legend follows its height, which depends on the width: after a resize the
/// screen draws until it knows the new height, and then rests.
#[test]
fn the_screen_rests_once_the_legend_is_measured() {
    let (app, _) = app_review(vec![vec![word("one", None)]]);
    let mut h = review_screen(app);
    for width in [480.0, 1500.0] {
        h.set_size(egui::vec2(width, 950.0));
        h.run_steps(8);
        let delay = h.output().viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        assert!(delay > std::time::Duration::ZERO, "{width} wide: the screen keeps asking for frames");
    }
}

/// A failed run's message is drawn in the danger colour, any other in the muted one. The light
/// theme draws both alike, so this looks at the dark one.
#[test]
fn only_an_error_message_is_drawn_as_one() {
    const MESSAGE: &str = "The page stays as it was";
    let (mut app, _) = app_review(vec![vec![word("one", None)]]);
    app.ocr_verify.message = MESSAGE.into();
    let mut h = review_screen(app);
    let colour = |h: &Harness<'static, PdfCraftApp>| {
        let mut shapes = h.output().shapes.iter();
        shapes.find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == MESSAGE => Some(text.galley.job.sections[0].format.color),
            _ => None,
        })
    };
    crate::theme::apply(&h.ctx, crate::theme::ThemeKind::Dark);
    h.run_steps(1);
    let t = Tokens::get(&h.ctx);
    assert_ne!(t.text_muted, t.danger);
    assert_eq!(colour(&h), Some(t.text_muted));
    h.state_mut().ocr_verify.phase = Phase::RecoverableError;
    h.run_steps(1);
    assert_eq!(colour(&h), Some(t.danger));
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

#[test]
fn recoverable_error_message_uses_the_danger_colour() {
    let (mut app, _) = app_review(vec![vec![word("scan", Some(50.0))]]);
    app.ocr_verify.phase = Phase::RecoverableError;
    app.ocr_verify.message = "OCR stopped".into();
    let h = review_screen(app);
    assert!(h.query_by_label("OCR stopped").is_some());
    let danger = crate::theme::Tokens::get(&h.ctx).danger;
    let painted_danger = h.output().shapes.iter().any(|s| match &s.shape {
        egui::Shape::Text(t) => t.galley.job.sections.iter().any(|sec| sec.format.color == danger) && t.galley.text() == "OCR stopped",
        _ => false,
    });
    assert!(painted_danger, "recoverable OCR errors paint with Tokens::danger");
}

/// The inspector's enlarged crop shows the selected word with its margin, up to the page's edge, at
/// the size its limits (90 points high, 3 times the preview) give it, above the word's facts.
#[test]
fn the_word_crop_shows_the_selected_word_enlarged() {
    use egui::{Rect, pos2, vec2};
    let mut corner = word("corner", Some(50.0));
    (corner.origin, corner.up) = ([4.0, 780.0], [0.0, 8.0]);
    let (mut app, _) = app_review(vec![vec![word("middle", Some(50.0)), corner]]);
    app.ocr_verify.select((0, 0));
    let mut h = review_screen(app);
    // The preview is drawn once the app knows its context.
    h.state_mut().ctx = Some(h.ctx.clone());
    // What of the 612 x 792 page each crop shows, in points from its top left corner.
    for (key, part, size) in [
        ((0, 0), Rect::from_min_max(pos2(52.0, 72.8), pos2(132.0, 99.2)), vec2(272.7, 90.0)),
        ((0, 1), Rect::from_min_max(pos2(0.0, 0.0), pos2(64.0, 16.8)), vec2(282.4, 74.1)),
    ] {
        h.state_mut().ocr_verify.select(key);
        h.run_steps(3);
        let preview = h.state().ocr_verify.preview.as_ref().and_then(|p| p.texture.as_ref()).expect("the page is rendered").id();
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        // An image is a mesh of its 4 corners, the first top left and the last bottom right.
        let crops: Vec<(Rect, Rect)> = (h.output().shapes.iter())
            .filter_map(|s| match &s.shape {
                egui::Shape::Mesh(m) if m.texture_id == preview => {
                    let (a, b) = (m.vertices.first()?, m.vertices.last()?);
                    Some((Rect::from_min_max(a.pos, b.pos).intersect(s.clip_rect), Rect::from_min_max(a.uv, b.uv)))
                }
                _ => None,
            })
            .filter(|(_, uv)| *uv != whole)
            .collect();
        let [(at, uv)] = crops[..] else { panic!("one crop of the page is drawn: {crops:?}") };
        let shown = Rect::from_min_max(pos2(uv.left() * 612.0, uv.top() * 792.0), pos2(uv.right() * 612.0, uv.bottom() * 792.0));
        assert!((shown.min - part.min).length() < 0.2 && (shown.max - part.max).length() < 0.2, "{key:?}: {shown:?} of the page");
        assert!((at.size() - size).length() < 0.5, "{key:?}: drawn {:?}", at.size());
        let facts = h.get_by_label_contains(" · ocrs · ").rect();
        assert!((at.left() - facts.left()).abs() < 1.0 && (0.0..20.0).contains(&(facts.top() - at.bottom())), "{key:?}: {at:?} above {facts:?}");
    }
}
