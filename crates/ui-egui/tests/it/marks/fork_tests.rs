// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;

/// #2013: watermark text the standard fonts can't draw is named in the dialog, and OK waits.
#[test]
fn the_watermark_dialog_names_a_character_it_cannot_draw() {
    let mut h = harness();
    assert!(h.state_mut().execute("edit.watermark"));
    h.run_steps(2);
    h.state_mut().marks_draft.wm.text = "ΑΠΟΡΡΗΤΟ".into();
    h.run_steps(2);
    h.get_by_label_contains("can't draw “Α” (U+0391)");
    assert!(h.query_by(|n| n.label().as_deref() == Some("OK") && n.is_disabled()).is_some(), "OK waits for drawable text");
}
