// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;

/// A key in the macOS Keychain asks for no file password and says the system may ask to allow
/// its use, as a Windows store key does; off macOS signing with it says where it works.
#[test]
fn a_keychain_identity_does_not_ask_for_a_file_password() {
    let mut h = harness(dir());
    let ctx_h = h.ctx.clone();
    h.state_mut().start_signing(&ctx_h, 0, None, None, None);
    h.state_mut().digital_ids.push(pdfcraft_ui_egui::DigitalIdEntry {
        path: "keychain:No Such Signer".into(),
        name: "Keychain signer".into(),
        issuer: "Test issuer".into(),
        email: String::new(),
        expires: "2030.01.01".into(),
        unusable: None,
    });
    let draft = h.state_mut().sign_draft.as_mut().unwrap();
    draft.step = SignStep::Choose;
    draft.selected = Some(0);
    h.run_steps(3);
    h.get_by_label("Continue").click();
    h.run_steps(3);
    assert_eq!(h.query_all_by_label("Digital ID password").count(), 0);
    h.get_by_label("The key is in the macOS Keychain, which may ask to allow PlutarchPages to use it.");
}
