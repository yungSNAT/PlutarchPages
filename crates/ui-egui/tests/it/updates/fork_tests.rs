// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;

/// A check result that is closed from outside (Escape) is consumed as Close: it does not come
/// back while the updater's status is still showing.
#[test]
fn a_check_result_closed_from_outside_stays_closed() {
    let mut h = harness(Ok(None));
    assert!(h.execute("help.check_updates"));
    settle(&mut h);
    assert!(h.state().dialogs.is_open::<UpdateCheckDialog>());
    h.key_press(egui::Key::Escape);
    h.run_steps(4);
    assert!(!update_dialog_open(&h), "Escape closes the result");
    h.run_steps(4);
    assert!(!update_dialog_open(&h), "and it does not reopen");
}

/// A result dialog still on the host after the updater has gone idle is closed.
#[test]
fn a_result_dialog_left_after_the_updater_is_idle_is_closed() {
    let mut h = harness(Ok(None));
    h.run_steps(2);
    h.state_mut().dialogs.open(UpdateCheckDialog::new("1.0.0"));
    assert!(h.state().dialogs.is_open::<UpdateCheckDialog>());
    h.run_steps(4);
    assert!(!update_dialog_open(&h), "nothing to report, nothing shown");
}
