// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;

/// Files dragged over the Organize grid draw a platinum "+" below and right of the pointer.
#[test]
#[ignore = "dropped at the 97d53c47 merge (PORT-LIST F8): the Organize grid is craft's tile grid, which marks the insert gap and draws no + by the pointer"]
fn files_dragged_over_the_grid_show_a_plus_by_the_pointer() {
    let mut h = organize();
    let p = h.get_by_label("Page 2").rect().center();
    h.input_mut().hovered_files.push(egui::HoveredFile::default());
    h.hover_at(p);
    h.run_steps(2);
    let at = p + egui::vec2(16.0, 16.0);
    let platinum = pdfcraft_ui_egui::palette::PLATINUM;
    let strokes = h
        .output()
        .shapes
        .iter()
        .filter(|c| {
            matches!(&c.shape, egui::Shape::LineSegment { points, stroke }
                if stroke.color == platinum && points[0].lerp(points[1], 0.5).distance(at) < 0.5)
        })
        .count();
    assert_eq!(strokes, 2, "both strokes of the + are drawn");
}
