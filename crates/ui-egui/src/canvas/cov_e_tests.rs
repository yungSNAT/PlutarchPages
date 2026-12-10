//! What a picked row of the page's menu does once the frame applies it, and the dialogs a frame
//! asks for (Set Page Boxes, the signature pad), driven through the frame's requests directly.

use super::*;

/// The app with one blank document of `pages` pages open and shown.
fn harness(pages: usize) -> egui_kittest::Harness<'static, PdfCraftApp> {
    let mut h = egui_kittest::Harness::builder().with_size(vec2(1400.0, 900.0)).build_eframe(move |cc| {
        crate::PdfCraftApp::install_runtime(&cc.egui_ctx);
        let mut app = PdfCraftApp::for_unit_tests();
        app.set_option(&cc.egui_ctx, "language", "en").unwrap();
        let bytes = app.session.create_blank(300.0, 400.0, pages).unwrap();
        app.open_bytes(&egui::Context::default(), "blank.pdf", None, bytes.as_ref().clone()).unwrap();
        app
    });
    h.run_steps(3);
    h
}

fn requests() -> FrameRequests {
    FrameRequests {
        open_props: None,
        field_props: None,
        field_menu: None,
        image_action: None,
        page_action: None,
        form_notice: None,
        copy_selected: false,
        recolour: None,
        remote_open: None,
        open_table: None,
        open_boxes: false,
        open_signature: None,
        form: Arc::new(Vec::new()),
        generation: 0,
    }
}

fn apply(h: &mut egui_kittest::Harness<'static, PdfCraftApp>, requests: FrameRequests) {
    let ctx = h.ctx.clone();
    apply_frame_requests(h.state_mut(), &ctx, 0, requests);
}

fn pick(h: &mut egui_kittest::Harness<'static, PdfCraftApp>, action: PageMenuAction) {
    apply(h, FrameRequests { page_action: Some(action), ..requests() });
}

fn dialogs(h: &egui_kittest::Harness<'static, PdfCraftApp>) -> usize {
    h.state().dialogs.open_dialogs().len()
}

#[test]
fn select_all_of_the_document_applies_only_while_scrolling_continuously() {
    let page = pdfcraft_render::PageInfo { width: 300.0, height: 400.0, label: String::new(), crop: [0.0, 0.0, 300.0, 400.0], rotation: 0 };
    let info = DocInfo { pages: vec![page], ..Default::default() };
    let mut v = DocView::new(DocId(1), &info, ViewDefaults::default(), false);
    v.session.all_text = true;
    v.view.continuous = true;
    assert!(v.all_text_active());
    v.view.continuous = false;
    assert!(!v.all_text_active(), "paged, the flag stays set but does not apply");
    v.session.all_text = false;
    v.view.continuous = true;
    assert!(!v.all_text_active());
}

#[test]
fn rotate_rows_turn_the_view_a_quarter_either_way() {
    let mut h = harness(1);
    pick(&mut h, PageMenuAction::RotateCW);
    assert_eq!(h.state().views[0].view.rotation, 90);
    pick(&mut h, PageMenuAction::RotateCCW);
    pick(&mut h, PageMenuAction::RotateCCW);
    assert_eq!(h.state().views[0].view.rotation, 270, "a quarter back from 0 wraps to 270");
}

#[test]
fn add_comment_opens_a_note_composer_where_the_menu_was_opened() {
    let mut h = harness(2);
    pick(&mut h, PageMenuAction::AddComment(1, [40.0, 60.0]));
    let composer = h.state().views[0].session.comments.composer.as_ref().expect("a composer");
    assert_eq!((composer.page, composer.at), (1, [40.0, 60.0]));
    assert!(matches!(composer.kind, crate::comments::ComposerKind::Note) && composer.text.is_empty() && composer.focus);
}

#[test]
fn delete_page_queues_the_deletion_of_that_page() {
    let mut h = harness(3);
    pick(&mut h, PageMenuAction::DeletePage(2));
    assert!(
        matches!(&h.state().views[0].session.pending_edit, Some(pdfcraft_engine::Edit::DeletePages { pages }) if pages == &vec![2]),
        "{:?}",
        h.state().views[0].session.pending_edit
    );
}

#[test]
fn export_selects_the_export_tool() {
    let mut h = harness(1);
    pick(&mut h, PageMenuAction::ExportPdf);
    assert_eq!(h.state().left, crate::LeftPanel::Tool("export"));
}

#[test]
fn document_properties_and_a_bookmark_open_their_dialogs() {
    let mut h = harness(1);
    let before = dialogs(&h);
    pick(&mut h, PageMenuAction::DocProperties);
    assert!(h.state().dialogs.open_dialogs().iter().any(|d| d.id == crate::dialogs::properties::properties_id()), "Properties opens");
    assert_eq!(dialogs(&h), before + 1);
}

#[test]
fn add_bookmark_adds_one_for_the_current_page() {
    let mut h = harness(2);
    pick(&mut h, PageMenuAction::AddBookmark);
    h.run_steps(2);
    let id = h.state().views[0].id;
    let outline = h.state().session.get(id).map(|d| d.info.outline.len());
    assert_eq!(outline, Some(1), "New bookmark adds one entry");
}

#[test]
fn paste_comments_without_copied_comments_says_to_copy_first() {
    let mut h = harness(1);
    h.state_mut().comment_clipboard = None;
    pick(&mut h, PageMenuAction::PasteComments(0, [10.0, 10.0]));
    assert_eq!(h.state().posted_notices.last(), Some(&craft::ui::notices::PostedNotice::new("Copy comments first")));
}

#[test]
fn set_page_boxes_and_the_signature_pad_open_when_the_frame_asks() {
    let mut h = harness(1);
    let before = dialogs(&h);
    apply(&mut h, FrameRequests { open_boxes: true, ..requests() });
    assert_eq!(dialogs(&h), before + 1, "Set Page Boxes opens");
    apply(&mut h, FrameRequests { open_signature: Some(true), ..requests() });
    assert_eq!(dialogs(&h), before + 2, "the initials pad opens over it");
}

#[test]
fn a_comment_copy_request_runs_copy_once() {
    let mut h = harness(1);
    h.state_mut().views[0].session.comments.copy_request = true;
    apply(&mut h, requests());
    assert!(!h.state().views[0].session.comments.copy_request, "the request is taken");
    assert!(h.state().comment_clipboard.is_none(), "no comment was selected: nothing is copied");
}
