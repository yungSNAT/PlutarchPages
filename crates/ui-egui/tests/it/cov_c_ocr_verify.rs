//! The OCR Verify screen's review bar, narrow layout and source page: clicks, drags and the page's
//! context menu, with a recognition loaded directly (no OCR models).

use crate::support::AppHarness as _;
use egui::{Event, PointerButton, Pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use pdfcraft_engine::ocr::{OcrPage, OcrSettings, PlacedWord};
use pdfcraft_engine::{Session, export};
use pdfcraft_ui_egui::{PdfCraftApp, Phase};

/// A one-page PDF that is only a picture of a sentence.
fn scan() -> Vec<u8> {
    let mut s = Session::new();
    let text = s.create_from_text("t", "Check these scanned words").unwrap();
    let id = s.open("text.pdf", None, text, None).unwrap();
    let png = export::Exporter::new(s.get(id).unwrap()).png(0, 150.0).unwrap();
    s.create_from_images(&[("scan.png".into(), png)]).unwrap().to_vec()
}

/// The verify screen at `width` points, reviewing one uncertain word that covers the whole page.
fn reviewing(width: f32) -> Harness<'static, PdfCraftApp> {
    let h = reviewing_pages(width, |word| vec![OcrPage { already_on_page: 0, page: 0, words: vec![word], skipped: None, notes: Vec::new() }]);
    assert_eq!(h.state().ocr_verify.phase, Phase::ReviewReady);
    h
}

/// The verify screen at `width` points, reviewing the pages `pages` makes from a word covering page 1.
fn reviewing_pages(width: f32, pages: impl FnOnce(PlacedWord) -> Vec<OcrPage>) -> Harness<'static, PdfCraftApp> {
    let mut h = Harness::builder().with_size(egui::vec2(width, 900.0)).build_eframe(|cc| {
        crate::support::install_runtime(&cc.egui_ctx);
        let mut app = crate::control::new_app();
        app.open_bytes(&egui::Context::default(), "scan.pdf", None, scan()).unwrap();
        app
    });
    h.run_steps(4);
    assert!(h.execute("ocr.correct"));
    h.run_steps(3);
    {
        let app = h.state_mut();
        let id = app.active_ids().unwrap().1;
        let info = &app.session.get(id).unwrap().info.pages[0];
        let (w, h) = (f64::from(info.width), f64::from(info.height));
        let word = PlacedWord {
            joined: false,
            text: "Chek".into(),
            origin: [0.0, 0.0],
            across: [w, 0.0],
            up: [0.0, h],
            confidence: Some(40.0),
            source: "ocrs".into(),
        };
        let job = app.session.ocr_job(id, &[0], OcrSettings::default()).unwrap();
        app.ocr_verify.load(id, job.guard.clone(), pages(word));
    }
    h.run_steps(3);
    h
}

/// The source page canvas on screen.
fn source_page(h: &Harness<'static, PdfCraftApp>) -> egui::Rect {
    h.get_all_by_label("Source page").map(|n| n.rect()).max_by(|a, b| a.area().total_cmp(&b.area())).expect("the source page")
}

fn press(h: &mut Harness<'static, PdfCraftApp>, pos: Pos2, button: PointerButton, pressed: bool) {
    h.event(Event::PointerMoved(pos));
    h.event(Event::PointerButton { pos, button, pressed, modifiers: egui::Modifiers::NONE });
    h.run_steps(2);
}

fn context_menu_pick(h: &mut Harness<'static, PdfCraftApp>, row: &str) {
    let at = source_page(h).center();
    press(h, at, PointerButton::Secondary, true);
    press(h, at, PointerButton::Secondary, false);
    crate::support::menu_row(h, row).click();
    h.run_steps(3);
}

#[test]
fn the_narrow_review_bar_walks_marks_and_exits() {
    let mut h = reviewing(900.0);
    // The bar's controls are clicked by their accessibility actions, as `fork_tests.rs` does: in
    // this narrow layout a pointer click at Next uncertain's rectangle does not reach the button.
    h.get_by_label("Next uncertain").click_accesskit();
    h.run_steps(2);
    assert_eq!(h.state().ocr_verify.selected, Some((0, 0)));
    h.get_by_label("Previous uncertain").click_accesskit();
    h.run_steps(2);
    assert_eq!(h.state().ocr_verify.selected, Some((0, 0)), "the only uncertain word stays chosen");
    h.get_by_label("Page verified").click_accesskit();
    h.run_steps(2);
    assert!(h.state().ocr_verify.review.verified_pages.contains(&0), "the checkbox marks the page");
    h.get_by_label("Exit").click_accesskit();
    h.run_steps(3);
    assert!(!h.state().ocr_verify.open, "Exit closes the screen");
    assert_eq!(h.state().ocr_verify.phase, Phase::ReviewReady, "and keeps the review to come back to");
}

#[test]
fn a_click_on_the_page_picks_its_word_and_a_drag_draws_a_region() {
    let mut h = reviewing(1400.0);
    let page = source_page(&h);
    let centre = page.center();
    press(&mut h, centre, PointerButton::Primary, true);
    press(&mut h, centre, PointerButton::Primary, false);
    assert_eq!(h.state().ocr_verify.selected, Some((0, 0)), "the word under the click");
    assert_eq!(h.state().ocr_verify.region, None, "a click draws no region");

    let from = centre - egui::vec2(60.0, 60.0);
    press(&mut h, from, PointerButton::Primary, true);
    h.event(Event::PointerMoved(from + egui::vec2(30.0, 30.0)));
    h.run_steps(1);
    h.event(Event::PointerMoved(centre));
    h.run_steps(1);
    press(&mut h, centre, PointerButton::Primary, false);
    let region = h.state().ocr_verify.region.expect("the drag draws a region");
    assert!(region[2] > region[0] && region[3] > region[1], "{region:?}");
}

#[test]
fn the_page_menu_rejects_the_page() {
    let mut h = reviewing(1400.0);
    context_menu_pick(&mut h, "Reject entire page");
    let toast = crate::support::shown_notice(&h).unwrap_or_default();
    assert!(toast.contains("cleared"), "{toast}");
}

#[test]
fn the_page_menu_accepts_the_page() {
    let mut h = reviewing(1400.0);
    context_menu_pick(&mut h, "Accept entire page");
    let toast = crate::support::shown_notice(&h).unwrap_or_default();
    assert!(toast.contains("one undoable step"), "{toast}");
}

#[test]
fn the_inspector_marks_the_chosen_word_verified() {
    let mut h = reviewing(1400.0);
    h.get_by_label("Next uncertain").click();
    h.run_steps(2);
    assert!(!h.state().ocr_verify.is_verified((0, 0)));
    h.get_by_label("Verified").click();
    h.run_steps(2);
    assert!(h.state().ocr_verify.is_verified((0, 0)), "the inspector's checkbox verifies the word");
}

#[test]
fn a_page_with_no_words_says_so() {
    let h = reviewing_pages(1400.0, |_| vec![OcrPage { already_on_page: 0, page: 0, words: Vec::new(), skipped: None, notes: Vec::new() }]);
    assert!(h.query_by_label_contains("no text recognized on this page").is_some());
}

#[test]
fn a_skipped_page_shows_why() {
    let why = "The page already has text";
    let h = reviewing_pages(1400.0, |_| {
        vec![OcrPage { already_on_page: 0, page: 0, words: Vec::new(), skipped: Some(why.to_owned()), notes: Vec::new() }]
    });
    assert!(h.query_by_label(why).is_some(), "the recognized pane gives the reason");
    assert!(h.query_by_label_contains("skipped").is_some(), "the page list marks the page");
}
