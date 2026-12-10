//! The tile menu's rows name what each act does.

use super::*;

#[test]
fn each_act_names_its_menu_row() {
    let labels: Vec<&str> = [Act::Preview, Act::Expand, Act::Collapse, Act::Remove].into_iter().map(Act::label).collect();
    assert_eq!(labels, ["Preview", "Expand", "Collapse", "Remove"]);
}
