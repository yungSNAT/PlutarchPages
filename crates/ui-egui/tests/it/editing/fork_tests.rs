// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;

/// A file named on the command line with open parameters (`a.pdf#page=2`) is that file: the last
/// session does not open it a second time behind the command line's tab (PORT-LIST B3).
#[test]
fn a_command_line_file_with_open_parameters_is_skipped_by_the_last_session() {
    let dir = TempPdfs::new("skip-split");
    let a = dir.file("a.pdf", 2);
    let mut app = crate::control::new_app();
    app.open_path(&a);
    app.reopen_last_session = true;
    let settings = app.settings_snapshot();
    let mut later = crate::control::new_app();
    later.apply_settings(&settings);
    later.reopen_last_files(&[format!("{a}#page=2")]);
    assert!(later.views.is_empty(), "a.pdf opens from the command line, not from the session");
}

/// Sets a field of the open dialog as `ui.dialog.set` does, then lets the dialog redraw.
fn try_dialog_field(h: &mut Harness<'static, PdfCraftApp>, field: &str, value: serde_json::Value) -> Result<(), String> {
    let ctx = h.ctx.clone();
    let id = h.state().dialogs.open_dialogs().last().expect("a dialog is open").id;
    let set = h.state_mut().dialogs.set_json_field(&ctx, id, field, value);
    h.run_steps(3);
    set
}

fn set_dialog_field(h: &mut Harness<'static, PdfCraftApp>, field: &str, value: serde_json::Value) {
    try_dialog_field(h, field, value).unwrap_or_else(|e| panic!("{field}: {e}"));
}

fn split_enabled(h: &Harness<'static, PdfCraftApp>) -> bool {
    !h.get_all_by_label("Split").last().unwrap().accesskit_node().is_disabled()
}

/// Split offers to split only when its plan makes more than one file, and a way this document
/// cannot split by (no selection, no bookmarks) falls back to pages per file (PORT-LIST F20).
#[test]
fn split_offers_a_plan_only_when_the_document_can_split() {
    let mut h = organize(4);
    assert!(h.execute("page.split"));
    h.run_steps(3);
    set_dialog_field(&mut h, "mode", serde_json::json!("pages"));
    set_dialog_field(&mut h, "pages", serde_json::json!(4));
    h.get_by_label_contains("Creates 1 file from 4 pages");
    assert!(!split_enabled(&h), "one file is no split");
    set_dialog_field(&mut h, "pages", serde_json::json!(2));
    h.get_by_label_contains("Creates 2 files from 4 pages");
    assert!(split_enabled(&h));
    for unavailable in ["selection", "bookmarks"] {
        // Refused as a disabled choice, or taken and put back to pages: either way, no plan by it.
        let _ = try_dialog_field(&mut h, "mode", serde_json::json!(unavailable));
        h.get_by_label_contains("Creates 2 files from 4 pages");
        assert!(split_enabled(&h), "{unavailable} falls back to pages per file");
    }
    set_dialog_field(&mut h, "mode", serde_json::json!("size"));
    h.get_by_label_contains("Each file holds as many of the 4 pages as fit");
    assert!(split_enabled(&h), "the parts' sizes decide the count");
    h.get_by_label("Cancel").click();
    h.run_steps(3);

    let ctx = h.ctx.clone();
    h.state_mut()
        .apply_edit(&ctx, pdfcraft_engine::Edit::AddBookmark { parent: vec![], index: 0, title: "Part two".into(), page: 2, left: None, top: None });
    assert!(h.execute("page.split"));
    h.run_steps(3);
    set_dialog_field(&mut h, "mode", serde_json::json!("bookmarks"));
    h.get_by_label_contains("Creates 2 files from 4 pages");
    assert!(split_enabled(&h), "a bookmark after page 1 makes 2 parts");
}

/// Six portrait pages with page 4 turned a quarter, so it is landscape, and Rotate Pages open.
fn rotate_dialog() -> Harness<'static, PdfCraftApp> {
    let mut h = harness(6, |app| {
        assert!(app.apply_edit(&egui::Context::default(), pdfcraft_engine::Edit::RotatePages { pages: vec![3], degrees: 90 }));
    });
    assert!(h.execute("page.rotate_dialog"));
    h.run_steps(3);
    h
}

fn page_rotations(h: &Harness<'static, PdfCraftApp>) -> Vec<u16> {
    let s = h.state();
    s.session.get(s.views[0].id).unwrap().info.pages.iter().map(|p| p.rotation).collect()
}

/// Rotate Pages applies its direction to the range, then keeps only the pages that match the
/// even or odd and orientation filters (#315, ported to the hosted dialog).
#[test]
fn rotate_pages_applies_direction_range_and_filters() {
    let mut h = rotate_dialog();
    set_dialog_field(&mut h, "direction", serde_json::json!("270"));
    let range = craft::pages::PageRange {
        scope: craft::pages::PageScope::Range,
        from: 2,
        to: Some(5),
        subset: craft::pages::Subset::Even,
        ..Default::default()
    };
    set_dialog_field(&mut h, "pages", serde_json::to_value(range).unwrap());
    set_dialog_field(&mut h, "orientation", serde_json::json!("portrait"));
    h.get_by_label("OK").click();
    h.run_steps(3);
    assert!(h.state().dialogs.open_dialogs().is_empty());
    // Page 4 is landscape, page 6 is outside the range and the odd pages are filtered out.
    assert_eq!(page_rotations(&h), [0, 270, 0, 90, 0, 0]);
}

/// Cancel closes Rotate Pages and leaves the document as it was (#315, ported to the hosted dialog).
#[test]
fn cancelling_rotate_pages_leaves_the_document_untouched() {
    let mut h = rotate_dialog();
    set_dialog_field(&mut h, "direction", serde_json::json!("180"));
    let odd = craft::pages::PageRange { scope: craft::pages::PageScope::All, subset: craft::pages::Subset::Odd, ..Default::default() };
    set_dialog_field(&mut h, "pages", serde_json::to_value(odd).unwrap());
    set_dialog_field(&mut h, "orientation", serde_json::json!("landscape"));
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert!(h.state().dialogs.open_dialogs().is_empty());
    assert_eq!(page_rotations(&h), [0, 0, 0, 90, 0, 0]);
}
