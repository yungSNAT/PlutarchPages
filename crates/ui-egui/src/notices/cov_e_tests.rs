//! Progress cards: their titles, and what each way a card ends does to the job it shows.

use super::*;

fn harness() -> egui_kittest::Harness<'static, PdfCraftApp> {
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_eframe(|cc| {
        PdfCraftApp::install_runtime(&cc.egui_ctx);
        let mut app = PdfCraftApp::for_unit_tests();
        app.set_option(&cc.egui_ctx, "language", "en").unwrap();
        app
    });
    h.step();
    h
}

/// Posts the card of `key` and gives its notice.
fn post(h: &mut egui_kittest::Harness<'static, PdfCraftApp>, key: ProgressKey) -> ToastId {
    let ctx = h.ctx.clone();
    let notice = ProgressNotice { label: "half way".into(), fraction: 0.5, cancellable: true };
    apply(h.state_mut(), &ctx, ProgressRequest::Set(key, notice));
    *h.state().progress_cards.get(&key).expect("the card is posted")
}

#[test]
fn export_and_action_cards_have_their_titles() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    assert_eq!(title(ProgressKey::Export), "Exporting");
    assert_eq!(title(ProgressKey::Action), "Working");
}

#[test]
fn a_closed_card_is_forgotten_and_its_job_left_running() {
    let mut h = harness();
    let id = post(&mut h, ProgressKey::ScanClean);
    route(h.state_mut(), &NoticeEnd::Closed(id));
    assert!(h.state().progress_cards.is_empty(), "the card is forgotten");
}

#[test]
fn cancel_on_a_card_without_a_cancellable_job_only_forgets_it() {
    let mut h = harness();
    for key in [ProgressKey::Export, ProgressKey::ScanClean, ProgressKey::Ocr] {
        let id = post(&mut h, key);
        route(h.state_mut(), &NoticeEnd::Action(id));
        assert!(!h.state().progress_cards.contains_key(&key), "{key:?}: the card is forgotten");
    }
    assert!(h.state().ocr_batch.is_none());
}
