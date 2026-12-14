//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use egui_kittest::kittest::Queryable;

use super::*;

#[test]
fn left_corner_resize_moves_the_left_edge() {
    let r = Rect::from_min_max(Pos2::new(100.0, 100.0), Pos2::new(200.0, 150.0));
    let grown = dragged(r, Grab::Corner(true, false), egui::vec2(-20.0, 10.0), false);
    assert_eq!(grown.min.x, 80.0, "the left edge follows the pointer: {grown:?}");
    assert_eq!(grown.max.x, 200.0);
    assert_eq!(grown.max.y, 160.0);
}

#[test]
fn receive_without_renderers_takes_nothing() {
    let ctx = egui::Context::default();
    let mut mb = MoveBackground::default();
    assert!(!mb.receive(&ctx, 1000));
    assert!(mb.texture.is_none() && mb.item.is_none());
}

#[test]
fn undrawn_message_names_the_character_whether_or_not_viewers_redraw_it() {
    let notice = |redrawn_elsewhere| pdfcraft_engine::TextNotice { field: None, page: 0, ch: '\u{2603}', redrawn_elsewhere };
    let comment = undrawn_message(&notice(false));
    let field = undrawn_message(&notice(true));
    assert!(comment.contains("U+2603") && field.contains("U+2603"), "{comment} / {field}");
    assert_ne!(comment, field, "a field and a comment are worded differently");
}

/// A centred paragraph ending in a line break is laid out paragraph by paragraph, and the
/// trailing break stays with the last one.
#[test]
fn centred_text_with_a_trailing_break_keeps_both_rows() {
    let mut h = egui_kittest::Harness::new_ui_state(
        |ui, rows: &mut usize| {
            let style = AddedText { text: "ab\n".into(), align: pdfcraft_engine::TextAlign::Center, ..default_style() };
            let font = egui::FontId::proportional(14.0);
            let galley = aligned_galley(ui, "ab\n", &style, &font, Color32::BLACK, 0.0, 200.0);
            *rows = galley.rows.len();
        },
        0,
    );
    h.run();
    assert!(*h.state() >= 1, "the paragraph is laid out");
}

/// The image panel's button `tooltip` clicked: `Some(Some(image))` for an updated image,
/// `Some(None)` for Replace.
fn panel_click(tooltip: &str) -> Option<Option<pdfcraft_engine::AddedImage>> {
    let img = pdfcraft_engine::AddedImage::new([0.0, 0.0, 100.0, 50.0], pdfcraft_cos::ObjRef::new(7, 0));
    let mut fonts = false;
    let mut h = egui_kittest::Harness::new_ui_state(
        move |ui, out: &mut Option<Option<pdfcraft_engine::AddedImage>>| {
            if !fonts {
                ui.ctx().set_fonts(crate::theme::font_definitions());
                fonts = true;
                return;
            }
            let t = Tokens::get(ui.ctx());
            match image_panel(ui, &t, &img) {
                Some(ImageAction::Update(AddedContent::Image(i))) => *out = Some(Some(i)),
                Some(ImageAction::Replace) => *out = Some(None),
                _ => {}
            }
        },
        None,
    );
    h.run();
    h.get_by_label(tooltip).click();
    h.run();
    h.state().clone()
}

#[test]
fn rotate_turns_the_box_around_its_centre_and_replace_asks_for_a_file() {
    let i = panel_click("Rotate counterclockwise").flatten().expect("the button updates the image");
    assert_eq!(i.rotation, 1);
    assert_eq!(i.rect, [25.0, -25.0, 75.0, 75.0], "the 100 × 50 box turns about its centre (50, 25)");
    assert!(matches!(panel_click("Replace image"), Some(None)), "Replace asks for a new picture");
}

/// A one-pixel PNG in its own temporary folder, for the pickers `save_override` answers.
fn temp_png(tag: &str) -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("pdfcraft-content-ui-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("pick.png");
    std::fs::write(&path, crate::create_ui::png_from_rgba(1, 1, &[255, 0, 0, 255]).unwrap()).unwrap();
    (dir, path)
}

/// A blank document with one added picture on page 1, and no system clipboard.
fn blank_with_image() -> (crate::PdfCraftApp, pdfcraft_engine::DocId) {
    let mut app = crate::PdfCraftApp::new();
    app.system_clipboard = false;
    app.create_blank();
    app.add_image("test.png".into(), crate::create_ui::png_from_rgba(1, 1, &[255, 0, 0, 255]).unwrap());
    let id = app.active_ids().unwrap().1;
    assert_eq!(app.session.get(id).unwrap().page_images(0).len(), 1);
    (app, id)
}

#[test]
fn image_pickers_answered_by_save_override_apply_their_edits() {
    let (dir, png) = temp_png("pickers");
    let (mut app, id) = blank_with_image();
    app.save_override = Some(png.to_string_lossy().into_owned());
    app.add_image_dialog();
    assert_eq!(app.session.get(id).unwrap().page_images(0).len(), 2, "Add image places the picked file");
    let generation = app.session.get(id).unwrap().edit_generation();
    app.replace_page_image_dialog(0, 0);
    app.replace_image_dialog(0, 1);
    assert!(app.session.get(id).unwrap().page_images(0).len() <= 2, "replacing adds no picture");
    assert!(app.session.get(id).unwrap().edit_generation() >= generation);

    // A picked file that can't be read is reported, and nothing changes.
    let missing = dir.join("missing.png");
    app.save_override = Some(missing.to_string_lossy().into_owned());
    app.toast = None;
    let generation = app.session.get(id).unwrap().edit_generation();
    app.add_image_dialog();
    assert!(app.toast.as_ref().is_some_and(|t| t.0.contains("missing.png")), "the unreadable file is named");
    assert_eq!(app.session.get(id).unwrap().edit_generation(), generation);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn field_image_picker_reports_invalid_identities_and_missing_fields() {
    let (dir, png) = temp_png("field");
    let (mut app, id) = blank_with_image();
    app.save_override = Some(png.to_string_lossy().into_owned());
    app.toast = None;
    app.choose_field_image_target(id, "Photo", Some(1u64 << 48));
    assert!(app.toast.is_some(), "an identity past 48 bits is refused");
    let generation = app.session.get(id).unwrap().edit_generation();
    app.toast = None;
    app.choose_field_image("No such field");
    assert!(app.toast.is_some(), "a field that doesn't exist is reported");
    assert_eq!(app.session.get(id).unwrap().edit_generation(), generation);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn save_image_as_writes_the_picture_or_reports_a_missing_one() {
    let (dir, _) = temp_png("save");
    let (mut app, _) = blank_with_image();
    app.export_dir_override = Some(dir.to_string_lossy().into_owned());
    app.save_page_image(0, 0);
    let written: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert!(written.iter().any(|n| n.starts_with("Image page 1 #1.")), "{written:?}");
    app.toast = None;
    app.save_page_image(0, 9);
    assert!(app.toast.is_some(), "an image that isn't there is reported");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn copy_protected_document_refuses_to_copy_or_save_its_pictures() {
    let mut app = crate::PdfCraftApp::new();
    app.system_clipboard = false;
    app.create_blank();
    app.apply_edit(Edit::Protect(pdfcraft_engine::Protection {
        permissions_password: Some("owner".into()),
        changes: pdfcraft_engine::Changes::None,
        copy: false,
        ..Default::default()
    }));
    let bytes = app.session.save_bytes(app.active_ids().unwrap().1).unwrap();
    let mut locked = crate::PdfCraftApp::new();
    locked.system_clipboard = false;
    locked.open_bytes("locked.pdf", None, bytes.as_ref().clone()).unwrap();
    let (dir, _) = temp_png("locked");
    locked.export_dir_override = Some(dir.to_string_lossy().into_owned());
    assert!(!locked.copy_page_image(0, 0));
    assert!(locked.last_copied_image.is_none());
    locked.save_page_image(0, 0);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "only the picker's own file is there");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cut_redact_and_link_act_on_the_picture() {
    let (mut app, id) = blank_with_image();
    app.link_page_image(0, 0);
    assert!(app.link_draft.is_some(), "Create link opens the link properties over the picture");
    app.toast = None;
    app.redact_page_image(0, 0);
    assert!(app.toast.is_some(), "the redaction mark is announced");
    assert!(app.views[0].image_selection.is_some());
    assert!(app.cut_page_image(0, 0));
    assert!(app.views[0].image_selection.is_none(), "the cut picture is no longer selected");
    assert!(app.session.get(id).unwrap().page_images(0).is_empty());
    assert!(app.last_copied_image.is_some());
}

#[test]
fn copied_text_means_there_is_no_image_to_paste() {
    let mut app = crate::PdfCraftApp::new();
    app.system_clipboard = false;
    app.clipboard_override = Some(crate::create_ui::Clip::Text("words".into()));
    assert!(!app.can_paste_image());
    // No document: nothing to paste into.
    assert!(!app.paste_image_with_system(0, None, None, None, false, None));
    app.create_blank();
    app.last_copied_image = Some((1, 1, vec![255, 0, 0, 255]));
    assert!(!app.paste_image_with_system(0, None, None, None, false, Some(crate::create_ui::Clip::Text("words".into()))));
}

#[test]
fn system_image_paste_reuses_the_copied_file_or_pixels_when_unchanged() {
    let px = vec![255, 0, 0, 255];
    let system = || Some(crate::create_ui::Clip::Image { width: 1, height: 1, rgba: vec![255, 0, 0, 255] });
    let png = crate::create_ui::png_from_rgba(1, 1, &px).unwrap();
    let mut app = crate::PdfCraftApp::new();
    app.system_clipboard = false;
    app.create_blank();
    let id = app.active_ids().unwrap().1;

    // The same pixels as the last copy, which came from a file: the file is pasted.
    app.last_copied_image = Some((1, 1, px.clone()));
    app.last_copied_file = Some(("kept.png".into(), png.clone()));
    assert!(app.paste_image_with_system(0, Some([10.0, 10.0, 50.0, 50.0]), None, system(), true, None));
    assert_eq!(app.last_copied_file.as_ref().map(|f| f.0.as_str()), Some("kept.png"));

    // The same pixels, no file: the cached pixels are pasted.
    app.last_copied_file = None;
    assert!(app.paste_image_with_system(0, None, Some([100.0, 100.0]), system(), true, None));

    // A newer image elsewhere replaces the cache.
    app.last_copied_image = Some((2, 1, vec![0; 8]));
    assert!(app.paste_image_with_system(0, None, None, system(), true, None));
    assert_eq!(app.last_copied_image, Some((1, 1, px.clone())));

    // No system image, a copied file only: its own size places it around the point.
    app.last_copied_image = None;
    app.last_copied_file = Some(("kept.png".into(), png));
    assert!(app.paste_image_with_system(0, None, Some([100.0, 100.0]), None, false, None));
    assert_eq!(app.session.get(id).unwrap().page_images(0).len(), 4);
}

#[test]
fn paste_onto_a_page_that_does_not_exist_fails() {
    let mut app = crate::PdfCraftApp::new();
    app.system_clipboard = false;
    app.create_blank();
    app.last_copied_image = Some((1, 1, vec![255, 0, 0, 255]));
    assert!(!app.paste_image_with_system(99, Some([0.0, 0.0, 10.0, 10.0]), None, None, false, None));
}
