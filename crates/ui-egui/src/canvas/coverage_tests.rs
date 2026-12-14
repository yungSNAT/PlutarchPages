//! What the frame's page menu, picture menu and notices ask of the app, run through
//! `apply_frame_requests` and its neighbours without drawing the pages.

use super::*;

/// One page, 300 x 400 points, with a 60-point picture at (40, 260).
fn picture_pdf() -> Vec<u8> {
    pdfcraft_testkit::Pdf::new()
        .obj("<< /Type /Catalog /Pages 2 0 R >>")
        .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 300 400] >>")
        .obj("<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /XObject << /Im0 5 0 R >> >> >>")
        .stream("", "q 60 0 0 60 40 260 cm /Im0 Do Q")
        .stream("/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceRGB", [200u8, 30, 30])
        .build()
}

/// The centre of the picture, in page points.
const ON_PICTURE: [f64; 2] = [70.0, 290.0];

fn app() -> PdfCraftApp {
    let mut app = PdfCraftApp::new();
    app.system_clipboard = false;
    app.open_bytes("picture.pdf", None, picture_pdf()).unwrap();
    app
}

fn requests() -> FrameRequests {
    FrameRequests {
        open_props: None,
        field_props: None,
        field_menu: None,
        image_action: None,
        page_action: None,
        refused: None,
        open_signature: false,
        open_initials: false,
        open_boxes: false,
        open_table: None,
        form_notice: None,
        copy_selected: false,
        copy_comments: false,
        paste_comments_at: None,
        comment_notice: None,
        recolour: None,
        remote_open: None,
        form: Arc::new(Vec::new()),
        generation: 0,
        avail: Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0)),
    }
}

fn apply(app: &mut PdfCraftApp, requests: FrameRequests) {
    let ctx = egui::Context::default();
    let mut requests = Some(requests);
    ctx.run_ui(egui::RawInput::default(), |ui| {
        if let Some(requests) = requests.take() {
            apply_frame_requests(app, 0, ui, requests);
        }
    })
    .drop_without_applying_deltas();
}

fn page_action(app: &mut PdfCraftApp, action: PageMenuAction) {
    apply(app, FrameRequests { page_action: Some(action), ..requests() });
}

fn image_action(app: &mut PdfCraftApp, action: crate::edit_text_ui::ImageAction) {
    apply(app, FrameRequests { image_action: Some(action), ..requests() });
}

#[test]
fn page_menu_tools_and_views_are_applied() {
    let mut app = app();
    for (action, tool) in [
        (PageMenuAction::SelectTool, QuickTool::Select),
        (PageMenuAction::HandTool, QuickTool::Hand),
        (PageMenuAction::MarqueeZoom, QuickTool::MarqueeZoom),
        (PageMenuAction::TakeSnapshot, QuickTool::Snapshot),
        (PageMenuAction::AddText, QuickTool::AddText),
    ] {
        page_action(&mut app, action);
        assert_eq!(app.quick_tool, tool);
    }
    let rotation = app.views[0].rotation;
    page_action(&mut app, PageMenuAction::RotateCW);
    assert_ne!(app.views[0].rotation, rotation);
    page_action(&mut app, PageMenuAction::RotateCCW);
    assert_eq!(app.views[0].rotation, rotation);

    page_action(&mut app, PageMenuAction::AddComment(0, [10.0, 20.0]));
    assert!(app.views[0].comments.composer.as_ref().is_some_and(|c| c.page == 0 && c.at == [10.0, 20.0]));
    page_action(&mut app, PageMenuAction::DeletePage(0));
    assert!(matches!(&app.views[0].pending_edit, Some(pdfcraft_engine::Edit::DeletePages { pages }) if pages == &[0]));
    app.views[0].pending_edit = None;
    page_action(&mut app, PageMenuAction::Find);
    assert!(app.views[0].find.is_some());
    page_action(&mut app, PageMenuAction::DocProperties);
    assert_eq!(app.dialog, Some(crate::Dialog::Properties(crate::PropsTab::Description)));
    app.dialog = None;
    page_action(&mut app, PageMenuAction::ExportPdf);
    page_action(&mut app, PageMenuAction::AddBookmark);
    page_action(&mut app, PageMenuAction::PasteComments(0, [10.0, 20.0]));
    assert!(app.toast.is_some(), "nothing to paste is said");
}

/// Copy in the page's menu copies the picture under the menu when nothing is selected.
#[test]
fn page_menu_copy_takes_the_picture_under_the_menu() {
    let mut app = app();
    assert!(app.session.get(app.views[0].id).unwrap().page_image_at(0, ON_PICTURE).is_some());
    app.views[0].comments.context_at = Some((0, ON_PICTURE));
    page_action(&mut app, PageMenuAction::Copy);
    assert!(app.last_copied_image.is_some() || app.toast.is_some(), "the picture is copied or why not is said");
}

#[test]
fn picture_menu_actions_are_applied() {
    let mut app = app();
    image_action(&mut app, crate::edit_text_ui::ImageAction::DrawFreehand);
    assert_eq!(app.quick_tool, QuickTool::Comment(crate::comments::CommentTool::Ink));

    // Add comment opens a note at the picture's centre.
    image_action(&mut app, crate::edit_text_ui::ImageAction::AddComment(0, 0));
    let composer = app.views[0].comments.composer.as_ref().expect("a note is started");
    assert!((composer.at[0] - ON_PICTURE[0]).abs() < 1.0 && (composer.at[1] - ON_PICTURE[1]).abs() < 1.0, "{:?}", composer.at);
    app.views[0].comments.composer = None;
    image_action(&mut app, crate::edit_text_ui::ImageAction::AddComment(0, 9));
    assert!(app.views[0].comments.composer.is_none(), "no such picture");

    app.toast = None;
    image_action(&mut app, crate::edit_text_ui::ImageAction::CopyFile(0, 0));
    assert!(app.toast.is_some());
    image_action(&mut app, crate::edit_text_ui::ImageAction::Paste(0, None));
}

#[test]
fn dialogs_notices_and_comment_requests_are_applied() {
    let mut app = app();
    apply(&mut app, FrameRequests { open_initials: true, ..requests() });
    assert_eq!(app.dialog, Some(crate::Dialog::Signature));
    apply(&mut app, FrameRequests { open_boxes: true, ..requests() });
    assert_eq!(app.dialog, Some(crate::Dialog::PageBoxes));
    assert_eq!(app.boxes_draft.range, crate::pageboxes::Range::Current);
    app.dialog = None;

    for notice in [crate::forms_ui::FormNotice::Security, crate::forms_ui::FormNotice::NoAction("Go".into())] {
        app.toast = None;
        apply(&mut app, FrameRequests { form_notice: Some(notice), ..requests() });
        assert!(app.toast.is_some());
    }
    app.toast = None;
    apply(&mut app, FrameRequests { comment_notice: Some("Select a comment first"), ..requests() });
    assert!(app.toast.is_some());
    app.toast = None;
    app.views[0].redaction_refused = true;
    apply(&mut app, requests());
    assert!(app.toast.is_some() && !app.views[0].redaction_refused);

    // Requests for a comment that isn't there change nothing.
    app.views[0].comments.default_request = Some((0, 0));
    apply(&mut app, FrameRequests { open_props: Some((0, 0)), recolour: Some([1.0, 0.0, 0.0]), copy_comments: true, ..requests() });
    assert!(app.views[0].comments.default_request.is_none());
}

#[test]
fn notices_for_a_tab_that_has_gone_change_nothing() {
    let mut app = PdfCraftApp::new();
    for notice in [Notice::Unlock, Notice::Close, Notice::LockSignatures] {
        apply_notice(&mut app, 3, Some(notice));
    }
    assert!(app.unlock_prompt.is_none());
    apply_notice(&mut app, 3, Some(Notice::Signatures));
    assert_eq!(app.right, Some(RightPanel::Signatures));
}

#[test]
fn names_and_empty_rows() {
    assert_eq!(display_token(PageLayout::TwoUp, true), "two-up");
    let defaults = ViewDefaults { fit: Fit::Page, ..ViewDefaults::default() };
    assert_eq!(defaults.zoom_name(), "fit-page");
    let app = app();
    assert!(shown_row(&app.views[0], &[]).is_empty());
}

/// A JavaScript link is run elsewhere: following it here does nothing.
#[test]
fn a_script_link_is_not_followed_here() {
    let mut app = app();
    assert!(follow_link(&mut app, 0, Some(LinkTarget::JavaScript("app.alert(1)".into()))).is_none());
    assert!(app.toast.is_none());
}

/// A zoom that changes just after a find step keeps the match where it was.
#[test]
fn a_zoom_after_a_find_step_anchors_on_the_match() {
    let mut app = app();
    let view = &mut app.views[0];
    view.shown = true;
    view.zoom_anchor = None;
    view.goto = None;
    view.goto_point = None;
    view.find_hold = Some((0, 0.25, 0.75));
    view.zoom = 2.0;
    anchor_zoom_change(view, vec2(800.0, 600.0), 1.0);
    assert_eq!(view.zoom_anchor, Some((0, 0.25, 0.75, vec2(400.0, 300.0))));
}

/// Replace with a query typed focuses the Replace field; an empty query finds nothing and a
/// step with no matches stays where it is.
#[test]
fn find_state_without_matches() {
    let mut app = app();
    let view = &mut app.views[0];
    view.open_find();
    view.find.as_mut().unwrap().query = "red".into();
    view.open_replace();
    assert!(view.find.as_ref().unwrap().focus_replace);
    view.find.as_mut().unwrap().query = "  ".into();
    view.rerun_find();
    assert!(view.find.as_ref().unwrap().matches.is_empty());
    view.find_step(true);
    assert_eq!(view.find.as_ref().unwrap().current, None);
}

/// Thumbnails past the last page are not asked for; with the demand full, a visible page takes
/// the place of a prefetch.
#[test]
fn thumbnail_demand_is_bounded_and_visible_pages_come_first() {
    let mut app = app();
    let view = &mut app.views[0];
    view.need_thumbnail(view.page_count, true);
    assert!(view.thumb_demand.is_empty());
    view.page_count = cache::MAX_THUMB_DEMAND + 2;
    for page in 0..cache::MAX_THUMB_DEMAND {
        view.need_thumbnail(page, false);
    }
    view.need_thumbnail(cache::MAX_THUMB_DEMAND, false);
    assert!(!view.thumb_demand.contains_key(&cache::MAX_THUMB_DEMAND), "a prefetch waits");
    view.need_thumbnail(cache::MAX_THUMB_DEMAND + 1, true);
    assert_eq!(view.thumb_demand.get(&(cache::MAX_THUMB_DEMAND + 1)), Some(&true));
    assert_eq!(view.thumb_demand.len(), cache::MAX_THUMB_DEMAND);
}

/// A form button's actions that need no script engine.
#[test]
fn push_button_actions_reset_page_show_layers_and_explain() {
    use pdfcraft_engine::form_scripts::{ButtonAction as B, LayerOp as Op};
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").unwrap();
    app.open_bytes("three.pdf", None, tests_pdf(&["One", "Two", "Three"])).unwrap();
    for exclude in [false, true] {
        app.views[0].pending_edit = None;
        area::run_button(&mut app, 0, "Reset", 1, B::Reset { fields: vec!["name".into()], exclude });
        assert!(matches!(app.views[0].pending_edit, Some(Edit::ResetForm { names: Some(_) })));
    }
    app.views[0].pending_edit = None;
    area::run_button(&mut app, 0, "Last", 1, B::Named("LastPage".into()));
    assert_eq!(app.views[0].current, 2);
    area::run_button(&mut app, 0, "Back", 1, B::Named("PrevPage".into()));
    assert_eq!(app.views[0].current, 1);
    area::run_button(&mut app, 0, "First", 1, B::Named("FirstPage".into()));
    assert_eq!(app.views[0].current, 0);
    area::run_button(&mut app, 0, "Go", 1, B::GoTo(99));
    assert_eq!(app.views[0].current, 2, "clamped to the last page");
    area::run_button(&mut app, 0, "Layers", 1, B::SetLayers { changes: vec![(Op::Off, (90, 0)), (Op::Toggle, (91, 0))], preserve_rb: false });
    area::run_button(&mut app, 0, "Hello", 1, B::Alert("Hello there".into()));
    assert!(app.toast.as_ref().is_some_and(|t| t.0.contains("Hello there")));
    area::run_button(&mut app, 0, "Send", 1, B::Submit("https://example.invalid/form".into()));
    assert!(app.toast.as_ref().is_some_and(|t| t.0.contains("https://example.invalid/form")));
}

fn tests_pdf(lines: &[&str]) -> Vec<u8> {
    let mut pdf = pdfcraft_testkit::Pdf::new().obj("<< /Type /Catalog /Pages 2 0 R >>").obj(format!(
        "<< /Type /Pages /Count {} /Kids [{}] >>",
        lines.len(),
        (0..lines.len()).map(|i| format!("{} 0 R", 3 + 2 * i)).collect::<Vec<_>>().join(" ")
    ));
    for (i, line) in lines.iter().enumerate() {
        pdf = pdf
            .obj(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents {} 0 R >>", 4 + 2 * i))
            .stream("", format!("BT 72 700 Td ({line}) Tj ET"));
    }
    pdf.build()
}

/// The view history keeps the last 200 places.
#[test]
fn the_view_history_is_capped() {
    let mut app = PdfCraftApp::new();
    app.open_bytes("three.pdf", None, tests_pdf(&["One", "Two", "Three"])).unwrap();
    let view = &mut app.views[0];
    for step in 0..205 {
        view.go_to_page(step % 2);
    }
    assert_eq!(view.back.len(), 200);
}
