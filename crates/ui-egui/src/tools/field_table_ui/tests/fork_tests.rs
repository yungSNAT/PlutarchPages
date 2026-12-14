//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use egui_kittest::kittest::Queryable;

use super::*;

/// The stepper's minus and plus buttons move by the step and stop at the range's ends.
#[test]
fn stepper_buttons_move_by_the_step_within_the_range() {
    let mut h = egui_kittest::Harness::new_ui_state(
        |ui, value: &mut f64| {
            let _ = stepper(ui, value, 0.0..=10.0, 4.0, " pt");
        },
        5.0,
    );
    h.run();
    h.get_by_label("+").click();
    h.run();
    assert_eq!(*h.state(), 9.0);
    h.get_by_label("+").click();
    h.run();
    assert_eq!(*h.state(), 10.0, "held to the top of the range");
    for _ in 0..3 {
        h.get_by_label("-").click();
        h.run();
    }
    assert_eq!(*h.state(), 0.0, "held to the bottom of the range");
}

#[test]
fn column_labels_count_from_one() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    assert_eq!(column_label(0), "Column 1");
    assert_eq!(column_label(usize::MAX), format!("Column {}", usize::MAX), "the count saturates");
}
