use super::*;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use pdfcraft_engine::{FieldAction, FieldTrigger};

/// `tab` drawn over `draft` with the app's widgets installed.
fn shown(tab: fn(&mut egui::Ui, &mut FieldDraft), draft: FieldDraft) -> Harness<'static, FieldDraft> {
    let mut h = Harness::builder()
        .with_size(egui::vec2(700.0, 900.0))
        .with_context_setup(crate::PdfCraftApp::install_runtime)
        .build_ui_state(move |ui, d: &mut FieldDraft| tab(ui, d), draft);
    h.run_steps(2);
    h
}

#[test]
fn each_format_shows_its_own_fields_and_an_example() {
    for (format, label, example) in [
        (Format::Percent { decimals: 2, sep: 0 }, "Separator style:", "Example: "),
        (Format::Date("mm/dd/yyyy".into()), "Custom:", "Example: "),
        (Format::Time("HH:MM".into()), "Custom:", "Example: "),
        (Format::Special(0), "Special:", "Example: "),
        (Format::Special(2), "Special:", "Example: "),
        (Format::Mask("999".into()), "Mask:", "9 digit, A letter"),
    ] {
        let h = shown(format_tab, FieldDraft { format: format.clone(), ..FieldDraft::default() });
        assert!(h.query_by_label_contains(label).is_some(), "{format:?}: {label}");
        assert!(h.query_by_label_contains(example).is_some(), "{format:?}: {example}");
        assert_eq!(h.state().format, format, "showing a format keeps it");
    }
}

#[test]
fn edit_loads_a_scripts_action_into_the_editor() {
    let script = "app.alert(1)";
    let draft = FieldDraft { actions: vec![(FieldTrigger::MouseDown, FieldAction::JavaScript(script.into()))], ..FieldDraft::default() };
    let mut h = shown(actions_tab, draft);
    h.get_by_label("Edit").click();
    h.run_steps(2);
    assert_eq!(h.state().editing, Some(FieldTrigger::MouseDown));
    assert_eq!(h.state().new_action.trigger, FieldTrigger::MouseDown);
    assert_eq!(h.state().new_action.text, script);
    assert!(h.query_by_label("Edit Action").is_some(), "the editor says it edits");
}

#[test]
fn delete_removes_an_action_and_ends_its_edit() {
    let draft = FieldDraft {
        actions: vec![
            (FieldTrigger::MouseUp, FieldAction::Uri("https://example.com".into())),
            (FieldTrigger::OnFocus, FieldAction::JavaScript("x".into())),
        ],
        editing: Some(FieldTrigger::OnFocus),
        new_action: ActionDraft { trigger: FieldTrigger::OnFocus, kind: 0, text: "x = 1".into() },
        ..FieldDraft::default()
    };
    let mut h = shown(actions_tab, draft);
    h.get_by_label("Delete On Focus").click();
    h.run_steps(2);
    assert_eq!(h.state().actions.len(), 1);
    assert_eq!(h.state().actions[0].0, FieldTrigger::MouseUp);
    assert_eq!(h.state().editing, None, "the edited action is gone, and so is its edit");
    assert!(h.state().new_action.text.is_empty());
    // Another action's delete leaves no edit to end.
    h.get_by_label("Delete Mouse Up").click();
    h.run_steps(2);
    assert!(h.state().actions.is_empty());
    assert!(h.query_by_label("No actions").is_some());
}

#[test]
fn a_simple_calculation_ticks_and_unticks_its_fields() {
    let draft = FieldDraft {
        calculate: Calculate::Simple { op: CalcOp::ALL[0], fields: Vec::new() },
        others: vec!["Price".into(), "Tax".into()],
        ..FieldDraft::default()
    };
    let mut h = shown(calculate_tab, draft);
    h.get_by_label("Tax").click();
    h.run_steps(2);
    assert!(matches!(&h.state().calculate, Calculate::Simple { fields, .. } if fields == &["Tax".to_string()]));
    h.get_by_label("Price").click();
    h.run_steps(2);
    assert!(matches!(&h.state().calculate, Calculate::Simple { fields, .. } if fields.len() == 2));
    h.get_by_label("Tax").click();
    h.run_steps(2);
    assert!(matches!(&h.state().calculate, Calculate::Simple { fields, .. } if fields == &["Price".to_string()]));
}
