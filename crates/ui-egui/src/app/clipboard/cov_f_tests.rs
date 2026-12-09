//! Copy and Cut on the canvas when the canvas does not own them.

use crate::PdfCraftApp;

fn blank() -> PdfCraftApp {
    let mut app = PdfCraftApp::for_unit_tests();
    app.create_blank();
    app
}

/// Organize Pages takes Copy and Cut for its pages: the canvas copies nothing.
#[test]
fn organize_view_leaves_copy_and_cut_to_the_page_grid() {
    let ctx = egui::Context::default();
    let mut app = blank();
    app.views[0].organize = true;
    assert!(!app.copy_from_canvas(&ctx, 0));
    assert!(!app.cut_from_canvas(&ctx, 0));
    assert_eq!(app.session.get(app.views[0].id).unwrap().info.pages.len(), 1);
}

/// Cut with nothing selected cuts nothing and leaves the document as it was.
#[test]
fn cut_with_nothing_selected_does_nothing() {
    let ctx = egui::Context::default();
    let mut app = blank();
    let generation = app.session.get(app.views[0].id).unwrap().edit_generation();
    assert!(!app.cut_from_canvas(&ctx, 0));
    assert_eq!(app.session.get(app.views[0].id).unwrap().edit_generation(), generation);
    // A view that does not exist cuts nothing either.
    assert!(!app.cut_from_canvas(&ctx, 7));
}

#[test]
fn pastes_objects_and_empty_comment_paste_branches() {
    use super::{ClipboardImage, ObjectClipMark};
    let ctx = egui::Context::default();
    let mut app = blank();
    let img = ClipboardImage { width: 1, height: 1, rgba: vec![0, 0, 0, 255] };
    app.object_clip_mark = ObjectClipMark::None;
    assert!(app.pastes_objects(Some("plain"), Some(&img)));
    app.object_clip_mark = ObjectClipMark::Picture(0);
    assert!(!app.pastes_objects(Some("plain"), None));
    let _ = app.pastes_objects(None, Some(&img));
    app.comment_clipboard = None;
    assert!(!app.paste_comment_text(&ctx, 0, "   ".into()));
}

#[test]
fn put_text_error_and_switch_mode_and_comment_props_dialog() {
    use craft::platform::clipboard::{Clipboard, ClipboardError, EventClipboard};
    let ctx = egui::Context::default();
    let mut app = blank();
    app.clipboard = Clipboard::new(EventClipboard::new(|| 0, |_| Err(ClipboardError::NoFormat)));
    assert!(!app.put_text("hello"));

    // Entering Read mode while EditText is active puts EditText down (commands.rs:162).
    app.quick_tool = crate::QuickTool::EditText;
    app.switch_mode(&ctx, crate::Mode::Read, false);
    assert_eq!(app.mode, crate::Mode::Read);

    // `dialog comment-props` with a selected comment opens comment properties (control.rs:561).
    let shape = pdfcraft_engine::Shape::Rectangle { rect: [10.0, 10.0, 50.0, 50.0] };
    let style = pdfcraft_engine::Style::default_for(&shape);
    let note = pdfcraft_engine::NewAnnotation { page: 0, shape, style, contents: "note".into(), author: "a".into() };
    assert!(app.apply_edit(&ctx, pdfcraft_engine::Edit::AddAnnotation(note)));
    app.views[0].session.comments.select_only((0, 0));
    assert!(app.set_option(&ctx, "dialog", "comment-props").is_ok());
}

#[test]
fn files_picked_contents_and_attach_and_eframe_lifecycle() {
    use craft::host::Picked;
    use eframe::App as _;
    let ctx = egui::Context::default();
    let mut app = blank();
    let pdf_bytes = app.session.get(app.views[0].id).unwrap().bytes.to_vec();
    app.open_picked_then(&ctx, Picked::Contents(vec![("ok.pdf".into(), pdf_bytes)]), "view.zoom_in");
    app.open_picked_then(&ctx, Picked::Contents(vec![("bad.pdf".into(), b"not a pdf".to_vec())]), "view.zoom_in");
    app.attach_file_dialog();
    app.on_exit(None);

    struct DummyStorage;
    impl eframe::Storage for DummyStorage {
        fn get_string(&self, _key: &str) -> Option<String> {
            None
        }
        fn set_string(&mut self, _key: &str, _value: String) {}
        fn remove_string(&mut self, _key: &str) {}
        fn flush(&mut self) {}
    }
    app.save(&mut DummyStorage);

    // Already-open path hits Focused branches in open_path_then (files.rs:904) and reopen_path (files.rs:1007).
    let tmp = std::env::temp_dir().join(format!("pp-cov-open-{}.pdf", std::process::id()));
    let pdf_bytes = app.session.get(app.views[0].id).unwrap().bytes.to_vec();
    std::fs::write(&tmp, &pdf_bytes).unwrap();
    let path_str = tmp.to_string_lossy().into_owned();
    app.open_bytes(&ctx, "pp-cov.pdf", Some(path_str.clone()), pdf_bytes).unwrap();
    let _ = app.open_path_then(&ctx, &path_str, Some("view.read_mode"));
    app.reopen_path(&path_str, pdfcraft_render::RemoteDestination::Named("top".into()), false);
    let _ = std::fs::remove_file(&tmp);
}

#[test]
fn clipboard_drain_text_copies_and_malformed_image_paste() {
    use craft::platform::clipboard::{Clipboard, EventClipboard, Flavor};
    let ctx = egui::Context::default();
    let mut app = blank();
    let written = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Vec<Flavor>>::new()));
    let rec = written.clone();
    app.clipboard = Clipboard::new(EventClipboard::new(
        || 0,
        move |flavors| {
            rec.lock().unwrap().push(flavors.to_vec());
            Ok(0)
        },
    ));
    // Malformed image (0x0 dimensions) triggers notify_error (clipboard.rs:220).
    let empty_img = egui::ColorImage { size: [0, 0], source_size: egui::Vec2::ZERO, pixels: Vec::new() };
    let mut pasted = craft::ui::runtime::commands::ClipContent::default();
    pasted.image = Some(empty_img.into());
    app.paste_from_clipboard_with(&ctx, 0, Some(&pasted));

    // Switch from Edit mode with EditText active into Read mode puts down edit text (commands.rs:162).
    app.mode = crate::Mode::Edit;
    app.quick_tool = crate::QuickTool::EditText;
    app.switch_mode(&ctx, crate::Mode::Read, false);

    // Drain a completed background text copy for an open document (clipboard.rs:119-123).
    let doc_id = app.views[0].id;
    app.text_copies.submit(doc_id, craft::host::queue::Priority::BACKGROUND, |_| "copied page text".to_owned());
    for _ in 0..50 {
        app.drain_text_copies(&ctx);
        if !written.lock().unwrap().is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(!written.lock().unwrap().is_empty(), "drain_text_copies should write to clipboard");
    // Empty background text copy skips put_text cleanly.
    let before = written.lock().unwrap().len();
    app.text_copies.submit(doc_id, craft::host::queue::Priority::BACKGROUND, |_| String::new());
    for _ in 0..20 {
        app.drain_text_copies(&ctx);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(written.lock().unwrap().len(), before);

    // Poll async pending opens including conversion + `then` command (files.rs:220, 291, 293, 298-300).
    let tmp_txt = std::env::temp_dir().join(format!("pp-cov-open-{}.txt", std::process::id()));
    std::fs::write(&tmp_txt, "plain text to convert").unwrap();
    let _ = app.open_path_then(&ctx, &tmp_txt.to_string_lossy(), Some("view.zoom_in"));
    let tmp_bad_png = std::env::temp_dir().join(format!("pp-cov-bad-{}.png", std::process::id()));
    std::fs::write(&tmp_bad_png, b"not a valid png").unwrap();
    let _ = app.open_path_then(&ctx, &tmp_bad_png.to_string_lossy(), Some("view.zoom_in"));
    for _ in 0..200 {
        app.poll_pending_opens(&ctx);
        if app.pending_opens.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let _ = std::fs::remove_file(&tmp_txt);
    let _ = std::fs::remove_file(&tmp_bad_png);
}
