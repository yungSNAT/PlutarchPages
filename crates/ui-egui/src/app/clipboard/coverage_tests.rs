//! Whether the system clipboard still holds the objects copied in Edit a PDF, and the reasons
//! Paste comments gives for doing nothing.

use super::*;

fn restricted() -> PdfCraftApp {
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").unwrap();
    app.system_clipboard = false;
    app.create_blank();
    app.views[0].organize = false;
    assert!(app.apply_edit(pdfcraft_engine::Edit::Protect(pdfcraft_engine::Protection {
        permissions_password: Some("owner".into()),
        ..Default::default()
    })));
    let bytes = app.session.save_bytes(app.views[0].id).unwrap();
    let mut restricted = PdfCraftApp::new();
    restricted.set_option("language", "en").unwrap();
    restricted.system_clipboard = false;
    restricted.open_bytes("restricted.pdf", None, bytes.as_ref().clone()).unwrap();
    restricted
}

#[test]
fn the_clipboard_mark_tells_a_copy_from_something_copied_since() {
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").unwrap();
    let image = std::sync::Arc::new(egui::ColorImage::filled([2, 1], egui::Color32::RED));
    let rgba: Vec<u8> = image.pixels.iter().flat_map(egui::Color32::to_srgba_unmultiplied).collect();

    // Nothing was marked: any picture, and any text but copied comments, is taken as the copy.
    app.object_clip_mark = ObjectClipMark::None;
    assert!(app.pastes_objects(&[ClipboardPaste::Text("plain words".into())]));
    assert!(app.pastes_objects(&[ClipboardPaste::Image(image.clone())]));

    // A picture is recognised by its pixels.
    app.object_clip_mark = ObjectClipMark::Picture(picture_hash(2, 1, &rgba));
    assert!(app.pastes_objects(&[ClipboardPaste::Image(image.clone())]));
    app.object_clip_mark = ObjectClipMark::Picture(picture_hash(1, 2, &rgba));
    assert!(!app.pastes_objects(&[ClipboardPaste::Image(image)]));
    assert!(!app.pastes_objects(&[ClipboardPaste::Text("plain words".into())]));
}

#[test]
fn paste_comments_explains_why_nothing_was_pasted() {
    let mut app = PdfCraftApp::new();
    app.set_option("language", "en").unwrap();
    app.system_clipboard = false;
    app.create_blank();
    app.comment_clipboard = None;
    assert!(!app.paste_comments(0, None, None));
    assert_eq!(app.toast.as_ref().map(|t| t.0.as_str()), Some("Copy comments first"));
    assert!(!app.paste_comments(0, Some("just some words".into()), None));
    assert_eq!(app.toast.as_ref().map(|t| t.0.as_str()), Some("The clipboard holds no comments"));

    let mut restricted = restricted();
    assert!(!restricted.paste_comments(0, Some("just some words".into()), None));
    assert_eq!(restricted.toast.as_ref().map(|t| t.0.as_str()), Some("The document's security settings don't allow this change"));
}
