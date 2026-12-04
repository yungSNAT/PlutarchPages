// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;

/// `/Direction /R2L` reaches the view from the file, and holds with the default view too: it says
/// how the book is bound, not how to show it.
#[test]
fn a_document_bound_on_the_right_opens_bound_on_the_right() {
    let right_bound = String::from_utf8_lossy(PAGES)
        .replace("/Pages 2 0 R >>", "/Pages 2 0 R /PageLayout /TwoPageLeft /ViewerPreferences << /Direction /R2L >> >>");
    let open = |file: &[u8], always: &str| {
        let mut app = crate::control::new_app();
        app.set_option(&egui::Context::default(), "language", "en").unwrap();
        app.set_option(&egui::Context::default(), "always-default-view", always).unwrap();
        app.open_bytes(&egui::Context::default(), "book.pdf", None, file.to_vec()).expect("opens");
        app.views[0].right_to_left
    };
    assert!(open(right_bound.as_bytes(), "off"));
    assert!(open(right_bound.as_bytes(), "on"));
    assert!(!open(PAGES, "off"));
}

/// Preferences ▸ Documents and view turns External converters on; the choice is saved with the
/// settings and loaded back, and the fork's last release's top-level key still loads
/// (PORT-LIST S2b, S2c).
#[test]
fn the_external_converters_preference_turns_on_and_survives_save_and_load() {
    let mut h = harness(&[]);
    assert!(!h.state().session.external_converters().enabled, "off by default");
    assert!(h.execute("app.preferences"));
    h.run_steps(3);
    choose_in_documents_preferences(&mut h, "Convert Office files, HTML files and web pages with installed programs");
    assert!(h.state().session.external_converters().enabled, "OK applies the toggle");
    let saved = h.state().settings_snapshot();
    assert_eq!(saved.signature.external_converters, Some(true));
    let mut app = crate::control::new_app();
    assert!(!app.session.external_converters().enabled);
    app.apply_settings(&saved);
    assert!(app.session.external_converters().enabled, "loaded back on");
    let (legacy, _) = pdfcraft_ui_egui::settings::import_json(r#"{"external_converters": true}"#);
    assert_eq!(legacy.signature.external_converters, Some(true), "the fork's last release kept the key top-level");
}
