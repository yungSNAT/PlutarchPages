//! The Field Properties tabs and their working copy, driven through the drawn widgets.

use super::super::draft::FieldTab;
use super::*;
use crate::theme::Tokens;
use egui::accesskit::Role;
use egui_kittest::{Harness, kittest::Queryable};
use pdfcraft_engine::{FieldAction, FieldTrigger, FormField, FormFieldKind, FormWidget};

fn field(kind: FormFieldKind) -> FormField {
    FormField {
        name: "amount".into(),
        obj: pdfcraft_cos::ObjRef::new(4, 0),
        kind,
        value: Vec::new(),
        default: Vec::new(),
        flags: 0,
        max_len: None,
        options: Vec::new(),
        selected: Vec::new(),
        single_value_is_array: false,
        da: String::new(),
        quadding: 0,
        tooltip: None,
        widgets: vec![FormWidget {
            mouse_up_script: None,
            mouse_down: false,
            obj: pdfcraft_cos::ObjRef::new(4, 0),
            page: Some(0),
            rect: [20.0, 110.0, 140.0, 130.0],
            on_state: None,
            state: None,
            tab: 0,
            locked: false,
            hidden: false,
            read_only: false,
            rotation: 0,
            caption: None,
            list: None,
            round: false,
        }],
        actions: Default::default(),
        button: None,
    }
}

fn draft() -> FieldDraft {
    FieldDraft::new(&field(FormFieldKind::Text), 0)
}

/// A harness drawing `tab` over `draft`.
fn harness<'a>(draft: FieldDraft, tab: fn(&mut egui::Ui, &mut FieldDraft)) -> Harness<'a, FieldDraft> {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut ready = false;
    let mut h = Harness::builder().with_size(egui::vec2(700.0, 900.0)).with_accessibility_check(false).build_ui_state(
        move |ui, d: &mut FieldDraft| {
            if !ready {
                crate::theme::install_fonts(ui.ctx());
                ready = true;
                return;
            }
            tab(ui, d);
        },
        draft,
    );
    h.run_steps(3);
    h
}

fn format(ui: &mut egui::Ui, d: &mut FieldDraft) {
    format_tab(ui, d, &Tokens::get(ui.ctx()));
}

fn actions(ui: &mut egui::Ui, d: &mut FieldDraft) {
    actions_tab(ui, d, &Tokens::get(ui.ctx()));
}

fn calculate(ui: &mut egui::Ui, d: &mut FieldDraft) {
    calculate_tab(ui, d, &Tokens::get(ui.ctx()));
}

fn validate(ui: &mut egui::Ui, d: &mut FieldDraft) {
    validate_tab(ui, d);
}

/// Opens the `n`th list box of the tab, in drawing order.
fn open_combo<S>(h: &mut Harness<'_, S>, n: usize) {
    h.get_all_by_role(Role::ComboBox).nth(n).expect("list box").click();
    h.run_steps(2);
}

fn pick<S>(h: &mut Harness<'_, S>, label: &str) {
    h.get_by_label(label).click();
    h.run_steps(3);
}

#[test]
fn every_format_category_can_be_picked() {
    let mut h = harness(draft(), format);
    open_combo(&mut h, 0);
    pick(&mut h, "Date");
    assert_eq!(h.state().format, Format::Date("mm/dd/yyyy".into()));
    h.get_by_label("Format:");
    open_combo(&mut h, 1);
    pick(&mut h, "yyyy-mm-dd");
    assert_eq!(h.state().format, Format::Date("yyyy-mm-dd".into()));
    open_combo(&mut h, 0);
    pick(&mut h, "Time");
    assert_eq!(h.state().format, Format::Time("HH:MM".into()));
    open_combo(&mut h, 1);
    let other = TIME_PRESETS.iter().find(|p| **p != "HH:MM").expect("another time format");
    pick(&mut h, other);
    assert_eq!(h.state().format, Format::Time((*other).into()));
    open_combo(&mut h, 0);
    pick(&mut h, "Number");
    assert!(matches!(h.state().format, Format::Number { .. }));
    open_combo(&mut h, 0);
    pick(&mut h, "Special");
    assert_eq!(h.state().format, Format::Special(0));
    h.state_mut().format = Format::Special(3);
    h.run_steps(2);
    open_combo(&mut h, 0);
    pick(&mut h, "None");
    assert_eq!(h.state().format, Format::None);
}

#[test]
fn a_number_format_takes_its_separator_currency_and_negative_style() {
    let mut d = draft();
    d.format = Format::Number { decimals: 2, sep: 0, neg: 0, currency: String::new(), prepend: true };
    let mut h = harness(d, format);
    open_combo(&mut h, 1);
    pick(&mut h, "1.234,56");
    open_combo(&mut h, 2);
    pick(&mut h, "€");
    open_combo(&mut h, 3);
    pick(&mut h, "(1,234.01)");
    assert_eq!(h.state().format, Format::Number { decimals: 2, sep: 2, neg: 2, currency: "€".into(), prepend: true });
}

#[test]
fn a_percentage_takes_its_separator() {
    let mut d = draft();
    d.format = Format::Percent { decimals: 1, sep: 0 };
    let mut h = harness(d, format);
    open_combo(&mut h, 1);
    pick(&mut h, "1234.56");
    assert_eq!(h.state().format, Format::Percent { decimals: 1, sep: 1 });
}

#[test]
fn a_range_is_offered_from_no_validation() {
    let mut h = harness(draft(), validate);
    h.get_by_label("Field value is in range:").click();
    h.run_steps(2);
    assert_eq!(h.state().validate, Validate::Range { min: Some(0.0), max: Some(100.0) });
}

#[test]
fn an_action_is_added_with_any_trigger_and_kind() {
    let mut h = harness(draft(), actions);
    h.get_by_label("No actions");
    open_combo(&mut h, 0);
    pick(&mut h, FieldTrigger::MouseDown.label());
    assert_eq!(h.state().new_action.trigger, FieldTrigger::MouseDown);
    open_combo(&mut h, 1);
    pick(&mut h, "Reset a form");
    assert_eq!(h.state().new_action.kind, 2);
    // Each kind hints at what it wants.
    for kind in 3..=7 {
        h.state_mut().new_action.kind = kind;
        h.run_steps(2);
    }
    // A page view needs a page number; the reason shows.
    h.state_mut().new_action.kind = 4;
    h.state_mut().new_action.text = "first".into();
    h.run_steps(2);
    h.get_by_label("Add").click();
    h.run_steps(2);
    assert!(h.state().actions.is_empty());
    h.get_by_label("Enter a page number");
    h.state_mut().new_action.text = "2".into();
    h.run_steps(2);
    h.get_by_label("Add").click();
    h.run_steps(2);
    assert_eq!(h.state().actions, vec![(FieldTrigger::MouseDown, FieldAction::GoTo(1))]);
}

#[test]
fn deleting_the_action_being_edited_ends_the_edit() {
    let mut d = draft();
    d.actions = vec![(FieldTrigger::MouseUp, FieldAction::JavaScript("app.alert(1);".into()))];
    let mut h = harness(d, actions);
    h.get_by_label("Edit").click();
    h.run_steps(2);
    assert_eq!(h.state().editing, Some(FieldTrigger::MouseUp));
    h.get_by_label("Delete").click();
    h.run_steps(2);
    assert!(h.state().actions.is_empty());
    assert_eq!(h.state().editing, None);
    assert_eq!(h.state().new_action, ActionDraft::default());
}

#[test]
fn a_simple_calculation_picks_its_operation_and_fields() {
    let mut d = draft();
    d.others = vec!["price".into(), "quantity".into()];
    let mut h = harness(d, calculate);
    h.get_by_label("Value is the").click();
    h.run_steps(2);
    assert_eq!(h.state().calculate, Calculate::Simple { op: CalcOp::Sum, fields: Vec::new() });
    open_combo(&mut h, 0);
    pick(&mut h, CalcOp::Product.label());
    h.get_by_label("price").click();
    h.run_steps(2);
    assert_eq!(h.state().calculate, Calculate::Simple { op: CalcOp::Product, fields: vec!["price".into()] });
    h.get_by_label("price").click();
    h.run_steps(2);
    assert_eq!(h.state().calculate, Calculate::Simple { op: CalcOp::Product, fields: Vec::new() });
    h.get_by_label("Simplified field notation:").click();
    h.run_steps(2);
    assert_eq!(h.state().calculate, Calculate::Notation(String::new()));
    // A field that had no script starts its custom script empty.
    h.get_by_label("Custom calculation script:").click();
    h.run_steps(2);
    assert_eq!(h.state().calculate, Calculate::Custom(String::new()));
}

// The working copy.

#[test]
fn every_action_kind_reads_its_value() {
    let make = |kind, text: &str| ActionDraft { trigger: FieldTrigger::MouseUp, kind, text: text.into() };
    assert_eq!(make(2, "a, ,b").action(), Ok(FieldAction::Reset(vec!["a".into(), "b".into()])));
    assert_eq!(make(3, "").action(), Ok(FieldAction::Named("Print".into())));
    assert_eq!(make(3, "NextPage").action(), Ok(FieldAction::Named("NextPage".into())));
    assert_eq!(make(4, "0").action(), Err("Enter a page number".into()));
    assert_eq!(make(5, "a").action(), Ok(FieldAction::ShowHide { fields: vec!["a".into()], hide: false }));
    assert_eq!(make(6, "a").action(), Ok(FieldAction::ShowHide { fields: vec!["a".into()], hide: true }));
    assert_eq!(make(7, "https://example.com/submit").action(), Ok(FieldAction::Submit("https://example.com/submit".into())));
    assert_eq!(make(1, " ").action(), Err("Enter a URL".into()));
    assert_eq!(make(7, "").action(), Err("Enter a URL".into()));
    assert_eq!(make(5, "").action(), Err("Enter the field names".into()));
}

#[test]
fn a_signature_field_has_no_options_tab() {
    let d = FieldDraft::new(&field(FormFieldKind::Signature), 0);
    assert_eq!(d.title(), "Digital Signature Properties");
    let tabs: Vec<_> = d.tabs().into_iter().map(|(t, _)| t).collect();
    assert_eq!(tabs, [FieldTab::General, FieldTab::Appearance, FieldTab::Position, FieldTab::Actions]);
}

#[test]
fn a_moved_field_keeps_at_least_four_points_each_way() {
    let mut d = draft();
    d.position = [10.0, 20.0, 1.0, 50.0];
    let props = d.props().expect("changed");
    assert_eq!(props.rect, Some((0, [10.0, 20.0, 14.0, 70.0])));
}
