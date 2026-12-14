//! Bookmark actions and finding a selected picture again after an edit.

use super::*;

/// One page with the same picture drawn twice, at (40, 260) and (140, 260).
fn two_pictures_pdf() -> Vec<u8> {
    pdfcraft_testkit::Pdf::new()
        .obj("<< /Type /Catalog /Pages 2 0 R >>")
        .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 300 400] >>")
        .obj("<< /Type /Page /Parent 2 0 R /Contents 4 0 R /Resources << /XObject << /Im0 5 0 R >> >> >>")
        .stream("", "q 60 0 0 60 40 260 cm /Im0 Do Q q 60 0 0 60 140 260 cm /Im0 Do Q")
        .stream("/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceRGB", [200u8, 30, 30])
        .build()
}

fn blank() -> PdfCraftApp {
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").unwrap();
    app.create_blank();
    app
}

#[test]
fn bookmarks_move_down_take_the_current_page_and_cut_nothing_missing() {
    let mut app = blank();
    use crate::panels::BmAction as A;
    app.bookmark_action(A::New);
    app.bookmark_action(A::Rename(vec![0], "First".into()));
    app.bookmark_action(A::New);
    app.bookmark_action(A::Rename(vec![1], "Second".into()));
    let titles = |app: &PdfCraftApp| app.session.get(app.views[0].id).unwrap().info.outline.iter().map(|b| b.title.clone()).collect::<Vec<_>>();
    assert_eq!(titles(&app), ["First", "Second"]);
    app.bookmark_action(A::MoveDown(vec![0]));
    assert_eq!(titles(&app), ["Second", "First"]);
    app.bookmark_action(A::SetToCurrentPage(vec![0]));
    assert_eq!(titles(&app), ["Second", "First"]);
    // A bookmark that isn't there is neither copied nor cut.
    app.bookmark_clipboard = None;
    app.bookmark_action(A::Cut(vec![7]));
    assert!(app.bookmark_clipboard.is_none());
    assert_eq!(titles(&app), ["Second", "First"]);
}

/// After an edit the selected picture is found again by its name when its object changed, and
/// dropped when two pictures share the name and object and neither has its place.
#[test]
fn a_selected_picture_is_found_again_by_name_or_dropped_when_ambiguous() {
    let mut app = PdfCraftApp::new();
    app.open_bytes("two.pdf", None, two_pictures_pdf()).unwrap();
    let images = app.session.get(app.views[0].id).unwrap().page_images(0);
    assert_eq!(images.len(), 2, "{images:?}");
    let view = &mut app.views[0];

    // The object changed: the one picture with that name is the selection.
    let one = vec![images[1].clone()];
    let mut moved = images[1].clone();
    moved.object = None;
    moved.rect = [0.0; 4];
    view.image_selection = Some(crate::edit_text_ui::ImageSelection::at(0, 1));
    re_resolve_image_selection(view, 0, &moved, false, &one);
    assert_eq!(view.image_selection.as_ref().map(|s| s.index), Some(0));

    // Two pictures of the same object, neither where it was: no telling which.
    let mut elsewhere = images[0].clone();
    elsewhere.rect = [1.0, 1.0, 2.0, 2.0];
    re_resolve_image_selection(view, 0, &elsewhere, false, &images);
    assert!(view.image_selection.is_none());

    // Nothing selected stays nothing selected.
    re_resolve_image_selection(view, 0, &elsewhere, false, &images);
    assert!(view.image_selection.is_none());
}
