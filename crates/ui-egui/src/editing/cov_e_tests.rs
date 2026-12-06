//! A page edit that shifts pages drops a composer on the moved pages; Paste after with nothing
//! copied says so.

use crate::PdfCraftApp;

fn harness(pages: usize) -> egui_kittest::Harness<'static, PdfCraftApp> {
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_eframe(move |cc| {
        PdfCraftApp::install_runtime(&cc.egui_ctx);
        let mut app = PdfCraftApp::for_unit_tests();
        app.set_option(&cc.egui_ctx, "language", "en").unwrap();
        let bytes = app.session.create_blank(300.0, 400.0, pages).unwrap();
        app.open_bytes(&egui::Context::default(), "blank.pdf", None, bytes.as_ref().clone()).unwrap();
        app
    });
    h.run_steps(3);
    h
}

fn note(page: usize) -> crate::comments::Composer {
    crate::comments::Composer { page, at: [10.0, 10.0], kind: crate::comments::ComposerKind::Note, text: String::new(), focus: true }
}

#[test]
fn a_note_being_written_on_a_shifted_page_is_dropped_and_one_before_it_kept() {
    let mut h = harness(3);
    let view = &mut h.state_mut().views[0];
    view.session.comments.composer = Some(note(0));
    super::clear_shifted_page_comment_state(view, 1);
    assert!(view.session.comments.composer.is_some(), "page 1 is before the shift");
    view.session.comments.composer = Some(note(2));
    super::clear_shifted_page_comment_state(view, 1);
    assert!(view.session.comments.composer.is_none(), "page 3 moved");
}

#[test]
fn paste_after_with_no_pages_copied_says_to_copy_first() {
    let mut h = harness(2);
    h.state_mut().page_clipboard = None;
    h.state_mut().views[0].pending_action = Some(crate::canvas::ViewAction::PastePages);
    h.run_steps(2);
    assert!(h.state().views[0].pending_action.is_none(), "the action is taken");
    let cards = craft::ui::runtime::toast::cards(&h.ctx, &craft::ui::runtime::env::WindowKey::main());
    let said =
        cards.iter().any(|card| card.toast.title.iter().chain(std::iter::once(&card.toast.message)).any(|t| t.as_str() == "Copy or cut pages first"));
    assert!(said, "the user is told why nothing was pasted");
}
