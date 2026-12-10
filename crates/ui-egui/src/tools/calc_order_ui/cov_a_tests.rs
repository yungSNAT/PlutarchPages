use egui_kittest::kittest::Queryable as _;

use super::*;

fn field(name: &str, listed: bool, issues: Vec<CalculationIssue>) -> CalculatedField {
    CalculatedField { name: name.into(), obj: ObjRef { num: 0, generation: 0 }, reads: Vec::new(), listed, issues }
}

fn missing(name: &str) -> CalculatedField {
    field(name, true, vec![CalculationIssue::MissingField { field: format!("{name}_gone") }])
}

fn late(name: &str) -> CalculatedField {
    field(name, true, vec![CalculationIssue::RunsTooEarly { field: "base".into() }])
}

fn order(fields: Vec<CalculatedField>, extra: &[&str]) -> CalculationOrder {
    let mut order = CalculationOrder::default();
    order.fields = fields;
    order.extra = extra.iter().map(|e| (*e).to_owned()).collect();
    order
}

/// The notices of `order`, drawn until a pass; the state keeps the last act an action asked for.
fn shown<'a>(order: CalculationOrder, editable: bool, undo: bool) -> egui_kittest::Harness<'a, Option<Act>> {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut ready = false;
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(900.0, 1600.0)).with_accessibility_check(false).build_ui_state(
        move |ui, act: &mut Option<Act>| {
            if !ready {
                crate::PdfCraftApp::install_runtime(ui.ctx());
                ready = true;
                return;
            }
            if let Some(asked) = cards(ui, &order, editable, undo) {
                *act = Some(asked);
            }
        },
        None,
    );
    h.run_steps(3);
    h
}

fn says(h: &egui_kittest::Harness<'_, Option<Act>>, words: &str) -> bool {
    h.query_all_by_label_contains(words).next().is_some()
}

#[test]
fn more_missing_reads_than_listed_are_counted_and_offer_edit_and_undo() {
    let mut h = shown(order(vec![missing("a"), missing("b"), missing("c"), missing("d"), missing("e")], &[]), true, true);
    assert!(says(&h, "5 formulas read fields the form doesn't have"));
    assert!(says(&h, "a reads a_gone, which the form doesn't have."));
    assert!(!says(&h, "d reads d_gone"), "only the first {MAX_LISTED} are named");
    assert!(says(&h, "2 more formulas read missing fields."));
    assert!(!says(&h, "Every field calculates after"), "no all-clear while a formula is broken");
    h.get_by_label("Undo").click();
    h.run_steps(2);
    assert!(matches!(h.state(), Some(Act::Undo)));
    h.get_by_label("Edit a's formula").click();
    h.run_steps(2);
    assert!(matches!(h.state(), Some(Act::EditFormula(name)) if name == "a"));
}

#[test]
fn one_more_missing_read_is_said_in_the_singular() {
    let h = shown(order(vec![missing("a"), missing("b"), missing("c"), missing("d")], &[]), false, false);
    assert!(says(&h, "1 more formula reads a missing field."));
    assert!(!says(&h, "Edit a's formula"), "a read-only form offers no edit");
    assert!(h.query_by_label("Undo").is_none());
}

#[test]
fn a_fixable_order_lists_late_unlisted_and_extra_entries() {
    let mut fields = vec![late("a"), late("b"), late("c"), late("d"), late("e")];
    fields.push(field("solo", false, vec![]));
    let mut h = shown(order(fields, &["12 0 R"]), true, false);
    assert!(says(&h, "5 fields show old values"));
    assert!(says(&h, "a calculates before base, which it reads."));
    assert!(says(&h, "2 more fields calculate too early."));
    assert!(says(&h, "solo is missing from the order saved in the PDF"));
    assert!(says(&h, "The calculation order has 1 entry that calculates nothing. Fix order removes it."));
    h.get_by_label("Fix order").click();
    h.run_steps(2);
    assert!(matches!(h.state(), Some(Act::Order(_))));
}

#[test]
fn an_order_with_only_extra_entries_needs_tidying_and_a_read_only_form_cannot_fix_it() {
    let h = shown(order(vec![field("total", true, vec![])], &["12 0 R", "13 0 R"]), false, false);
    assert!(says(&h, "The order saved in the PDF needs tidying"));
    assert!(says(&h, "The calculation order has 2 entries that calculate nothing. Fix order removes them."));
    assert!(h.query_by_label("Fix order").is_none());
}

#[test]
fn a_field_that_reads_itself_is_a_loop_of_one() {
    let h = shown(order(vec![field("x", true, vec![CalculationIssue::Cycle { fields: vec!["x".into()] }])], &[]), true, false);
    assert!(says(&h, "Every field outside a loop calculates after the fields it reads."));
    assert!(says(&h, "x reads its own value"));
    assert!(says(&h, "No order can fix a loop. Change one of the formulas."));
    assert!(says(&h, "Edit x's formula"));
}
