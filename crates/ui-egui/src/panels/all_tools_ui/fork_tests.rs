// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;

/// A tool that works today shows its badge, in platinum on the badge's fill.
#[test]
fn a_ready_tool_shows_its_badge_in_platinum() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let g = ToolGroup { badge: Some("Optional"), availability: Availability::Ready, ..*catalog::group("organize").expect("catalogue group") };
    let mut fonts = false;
    let mut h = egui_kittest::Harness::new_ui(move |ui| {
        // The app's fonts (the semibold badge) take effect from the next frame.
        if !fonts {
            ui.ctx().set_fonts(theme::font_definitions());
            fonts = true;
            return;
        }
        let t = Tokens::get(ui.ctx());
        let _ = tile(ui, &t, &g, &[]);
    });
    h.run_steps(2);
    let badge = h
        .output()
        .shapes
        .iter()
        .any(|c| matches!(&c.shape, egui::Shape::Text(t) if t.galley.text() == "Optional" && t.fallback_color == theme::PLATINUM));
    assert!(badge, "the badge is drawn in platinum");
}
