// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;

/// Create ▸ From web page opens the address dialog with the converters' note, and OK starts the
/// conversion of the address typed (PORT-LIST S2d). External converters are off by default, so
/// starting it says so, naming the address.
#[test]
fn the_web_page_dialog_starts_a_conversion_of_the_address_given() {
    let mut h = Harness::builder().with_size(egui::vec2(1200.0, 800.0)).build_eframe(|cc| {
        crate::support::install_runtime(&cc.egui_ctx);
        let mut app = crate::control::new_app();
        app.set_option(&cc.egui_ctx, "language", "en").unwrap();
        app
    });
    h.run_steps(2);
    assert!(h.execute("create.web_page"));
    h.run_steps(3);
    assert!(crate::support::dialog_open(&h), "the dialog is open");
    h.get_by_label_contains("External converters are off. Turn them on in Preferences");
    let field = h.get_by_role_and_label(Role::TextInput, "Web address (http or https)");
    field.focus();
    field.type_text("https://example.com/report");
    h.run_steps(2);
    h.get_by_label("OK").click();
    h.run_steps(3);
    assert!(!crate::support::dialog_open(&h), "OK closes the dialog");
    let notice = crate::support::shown_notice(&h).expect("starting the conversion posts a notice");
    assert!(notice.contains("https://example.com/report") && notice.contains("External converters are off"), "{notice}");
}
