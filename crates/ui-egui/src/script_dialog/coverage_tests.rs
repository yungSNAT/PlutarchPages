//! A script's popup menu: a separator item draws a rule and is never chosen.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use pdfcraft_engine::js::MenuItem;

fn item(name: &str, value: &str) -> MenuItem {
    MenuItem { name: name.into(), value: value.into(), enabled: true, marked: false, children: Vec::new() }
}

#[test]
fn a_separator_item_is_drawn_as_a_rule_and_the_leaf_answers() {
    let items = vec![item("First", "1"), item("-", "never"), item("Second", "2")];
    let mut h = Harness::builder()
        .with_accessibility_check(false)
        .build_ui_state(move |ui, answer: &mut Option<String>| super::menu(ui, &items, answer), None);
    h.run();
    assert!(h.query_by_label("-").is_none(), "the separator has no label of its own");
    h.get_by_label("Second").click();
    h.run();
    assert_eq!(h.state().as_deref(), Some("2"));
}
