//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use egui_kittest::kittest::Queryable;

use super::*;

#[test]
fn every_handle_has_a_resize_cursor_along_its_axis() {
    assert_eq!(ImageHandle::TopRight.cursor_icon(), egui::CursorIcon::ResizeNeSw);
    assert_eq!(ImageHandle::BottomLeft.cursor_icon(), egui::CursorIcon::ResizeNeSw);
    assert_eq!(ImageHandle::TopCenter.cursor_icon(), egui::CursorIcon::ResizeVertical);
    assert_eq!(ImageHandle::BottomCenter.cursor_icon(), egui::CursorIcon::ResizeVertical);
}

#[test]
fn a_point_or_corner_that_is_not_finite_is_outside_every_quad() {
    let quad = [Pos2::new(0.0, 0.0), Pos2::new(10.0, 0.0), Pos2::new(10.0, 10.0), Pos2::new(0.0, 10.0)];
    assert!(quad_contains(quad, Pos2::new(5.0, 5.0)));
    assert!(!quad_contains(quad, Pos2::new(f32::NAN, 5.0)));
    let mut bad = quad;
    bad[2] = Pos2::new(f32::INFINITY, 10.0);
    assert!(!quad_contains(bad, Pos2::new(5.0, 5.0)));
}

/// A finite frame whose inverse overflows the press displacement: no resize.
#[test]
fn affine_resize_rejects_a_displacement_that_overflows_the_frame() {
    let frame = Matrix([1e-200, 0.0, 0.0, 1e200, 0.0, 0.0]);
    assert!(resize_affine_frame(frame, ImageHandle::TopRight, (1e200, 0.0), true).is_none());
}

/// A picture placed on a blank page, as the engine lists it.
fn placed_picture() -> pdfcraft_engine::PageImage {
    let mut app = crate::PdfCraftApp::new();
    app.system_clipboard = false;
    app.create_blank();
    app.add_image("test.png".into(), crate::create_ui::png_from_rgba(1, 1, &[255, 0, 0, 255]).unwrap());
    let id = app.active_ids().unwrap().1;
    app.session.get(id).unwrap().page_images(0).into_iter().next().expect("the added picture")
}

/// The picture context menu for `image`, after clicking `label` in it: the view and the action.
fn pick(image: pdfcraft_engine::PageImage, label: &str) -> (DocView, Option<ImageAction>) {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let info = DocInfo {
        pages: vec![pdfcraft_render::PageInfo { width: 300.0, height: 400.0, label: String::new(), crop: [0.0, 0.0, 300.0, 400.0], rotation: 0 }],
        ..Default::default()
    };
    let mut view = DocView::new(pdfcraft_engine::DocId(1), &info, crate::canvas::ViewDefaults::default());
    view.image_selection = Some(ImageSelection::at(0, 0));
    let images = vec![image];
    let mut h = egui_kittest::Harness::new_ui_state(
        move |ui, (view, action): &mut (DocView, Option<ImageAction>)| {
            ui.button("Page").context_menu(|ui| image_context_menu(ui, view, &images, 0, 0, true, action, None, 0));
        },
        (view, None),
    );
    h.run();
    h.get_by_label("Page").click_secondary();
    h.run();
    h.get_by_label(label).click();
    h.run();
    h.into_state()
}

#[test]
fn picture_menu_items_ask_for_their_actions() {
    for (label, want) in [
        ("Add a sticky note here", ImageAction::AddComment(0, 0)),
        ("Replace image", ImageAction::Replace(0, 0)),
        ("Save Image As…", ImageAction::Save(0, 0)),
        ("Draw freehand", ImageAction::DrawFreehand),
    ] {
        let (_, action) = pick(placed_picture(), label);
        assert_eq!(action, Some(want), "{label}");
    }
}

#[test]
fn picture_menu_turns_and_flips_through_pending_edits() {
    use pdfcraft_engine::ImageEdit as E;
    let (view, _) = pick(placed_picture(), "Rotate Counterclockwise");
    assert!(matches!(view.pending_edit, Some(Edit::EditPageImage { page: 0, index: 0, change: E::Rotate(3) })), "{:?}", view.pending_edit);
    let (view, _) = pick(placed_picture(), "Flip vertical");
    assert!(matches!(view.pending_edit, Some(Edit::EditPageImage { change: E::Flip { horizontal: false }, .. })), "{:?}", view.pending_edit);
}

#[test]
fn grouped_artwork_ungroups_from_the_menu() {
    let mut image = placed_picture();
    image.is_form = true;
    let (view, _) = pick(image, "Ungroup");
    assert!(view.image_selection.is_none(), "the group is no longer selected");
    assert!(matches!(view.pending_edit, Some(Edit::EditPageImage { change: pdfcraft_engine::ImageEdit::Ungroup, .. })), "{:?}", view.pending_edit);
}
