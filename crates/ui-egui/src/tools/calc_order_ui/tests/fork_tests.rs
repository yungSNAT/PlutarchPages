//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use egui_kittest::kittest::Queryable;

use super::*;

#[test]
fn a_row_tooltip_explains_every_issue_on_its_own_line() {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let said = explained(&[
        CalculationIssue::MissingField { field: "lost".into() },
        CalculationIssue::RunsTooEarly { field: "sub".into() },
        CalculationIssue::Cycle { fields: vec!["a".into(), "b".into()] },
        CalculationIssue::NotInOrder,
        CalculationIssue::BuiltNames,
    ]);
    let lines: Vec<&str> = said.lines().collect();
    assert_eq!(lines.len(), 5, "{said}");
    assert!(lines[0].contains("lost") && lines[1].contains("sub") && lines[2].contains("a, b"), "{said}");
}

#[test]
fn the_dark_palette_has_its_own_step_colours() {
    let (dark, light) = (Palette::new(true), Palette::new(false));
    assert_ne!(dark.step(Tone::Ok), light.step(Tone::Ok));
    assert_ne!(dark.step(Tone::Late), dark.step(Tone::Loop));
    assert_eq!(dark.step(Tone::Missing), dark.step(Tone::Loop));
}

/// The cards' text for `order`, as drawn in a headless frame.
fn card_texts(order: CalculationOrder) -> egui_kittest::Harness<'static> {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut fonts = false;
    let mut h = egui_kittest::Harness::new_ui(move |ui| {
        // The app's fonts (the semibold card titles) take effect from the next frame.
        if !fonts {
            ui.ctx().set_fonts(crate::theme::font_definitions());
            fonts = true;
            return;
        }
        let t = Tokens::get(ui.ctx());
        let _ = cards(ui, &t, &Palette::new(true), &order, true, true);
    });
    h.run();
    h
}

#[test]
fn crowded_cards_count_what_they_do_not_list() {
    let broken = |name: &str| {
        field(name, &[], vec![CalculationIssue::MissingField { field: "gone".into() }, CalculationIssue::RunsTooEarly { field: "later".into() }])
    };
    let mut order = CalculationOrder::default();
    order.fields = vec![broken("a"), broken("b"), broken("c"), broken("d"), broken("e")];
    order.fields[4].listed = false;
    order.extra = vec!["stale".into(), "old".into()];
    let h = card_texts(order);
    h.get_by_label_contains("2 more formulas read missing fields");
    h.get_by_label_contains("2 more fields calculate too early");
    h.get_by_label_contains("e is missing from the order saved in the PDF");
    h.get_by_label_contains("2 entries that calculate nothing");
}

#[test]
fn an_order_that_only_needs_tidying_says_so_and_a_self_loop_reads_itself() {
    let mut order = CalculationOrder::default();
    order.fields = vec![field("x", &["x"], vec![CalculationIssue::Cycle { fields: vec!["x".into()] }])];
    order.extra = vec!["stale".into()];
    let h = card_texts(order);
    h.get_by_label_contains("The order saved in the PDF needs tidying");
    h.get_by_label_contains("x reads its own value");
}
