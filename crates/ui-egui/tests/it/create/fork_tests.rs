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

fn web_page_harness(converters_on: bool) -> Harness<'static, pdfcraft_ui_egui::PdfCraftApp> {
    let mut h = Harness::builder().with_size(egui::vec2(1200.0, 800.0)).build_eframe(|cc| {
        crate::support::install_runtime(&cc.egui_ctx);
        let mut app = crate::control::new_app();
        app.set_option(&cc.egui_ctx, "language", "en").unwrap();
        app
    });
    h.run_steps(2);
    let mut converters = h.state().session.external_converters().clone();
    converters.enabled = converters_on;
    h.state_mut().session.set_external_converters(converters);
    h
}

/// With the converters on the dialog warns about the pages it will open, and asking again
/// replaces the dialog on screen instead of stacking a second one.
#[test]
fn the_web_page_dialog_warns_when_converters_are_on_and_a_second_ask_replaces_it() {
    let mut h = web_page_harness(true);
    assert!(h.execute("create.web_page"));
    h.run_steps(3);
    h.get_by_label_contains("Open only pages you trust");
    assert!(h.query_by_label_contains("External converters are off").is_none());
    assert!(h.execute("create.web_page"));
    h.run_steps(3);
    assert_eq!(h.query_all_by_role_and_label(Role::TextInput, "Web address (http or https)").count(), 1, "one dialog, not two");
}

/// Cancel closes the dialog without starting anything.
#[test]
fn cancelling_the_web_page_dialog_starts_no_conversion() {
    let mut h = web_page_harness(true);
    assert!(h.execute("create.web_page"));
    h.run_steps(3);
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert!(!crate::support::dialog_open(&h), "Cancel closes the dialog");
    assert!(crate::support::shown_notice(&h).is_none(), "nothing was started");
}
