// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;

/// #2013: watermark text the standard fonts can't draw is named in the dialog, and OK waits.
#[test]
fn the_watermark_dialog_names_a_character_it_cannot_draw() {
    let mut h = harness();
    assert!(h.execute("edit.watermark"));
    h.run_steps(2);
    // The dialog reads its draft back from its fields each pass, so the text goes in as a field.
    set_field(&mut h, MarkKind::Watermark, "wm.text", json!("ΑΠΟΡΡΗΤΟ"));
    h.run_steps(2);
    h.get_by_label_contains("can't draw “Α” (U+0391)");
    assert!(h.query_by(|n| n.label().as_deref() == Some("OK") && n.is_disabled()).is_some(), "OK waits for drawable text");
}
