//! Prepare a form: the fields each tool makes, selection, arranging, and the keys.

use super::*;
use egui::pos2;
use pdfcraft_engine::{DocId, FormWidget};

fn widget(rect: [f64; 4], on_state: Option<&str>) -> FormWidget {
    FormWidget {
        mouse_up_script: None,
        mouse_down: false,
        obj: pdfcraft_cos::ObjRef::new(4, 0),
        page: Some(0),
        rect,
        on_state: on_state.map(str::to_string),
        state: None,
        tab: 0,
        locked: false,
        hidden: false,
        read_only: false,
        rotation: 0,
        caption: None,
        list: None,
        round: false,
    }
}

fn field(name: &str, kind: FormFieldKind, widgets: Vec<FormWidget>) -> FormField {
    FormField {
        name: name.into(),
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
        widgets,
        actions: Default::default(),
        button: None,
    }
}

fn view() -> DocView {
    let page = pdfcraft_render::PageInfo { width: 300.0, height: 400.0, label: String::new(), crop: [0.0, 0.0, 300.0, 400.0], rotation: 0 };
    let info = DocInfo { pages: vec![page], ..Default::default() };
    DocView::new(DocId(1), &info, crate::canvas::ViewDefaults::default())
}

#[test]
fn each_tool_makes_its_kind_of_field_at_its_size() {
    for tool in FIELD_TOOLS {
        let (w, h) = tool.default_size();
        assert!(w > 0.0 && h > 0.0, "{tool:?}");
    }
    assert!(matches!(FieldTool::TextTable.new_field(None), NewField::Text { multiline: false }));
    assert!(matches!(FieldTool::CheckBox.new_field(None), NewField::CheckBox));
    assert!(matches!(FieldTool::Combo.new_field(None), NewField::Combo { .. }));
    assert!(matches!(FieldTool::List.new_field(None), NewField::List { .. }));
    assert!(matches!(FieldTool::Button.new_field(None), NewField::Button { .. }));
    assert!(matches!(FieldTool::Image.new_field(None), NewField::Image));
    assert!(matches!(FieldTool::Date.new_field(None), NewField::Date));
    assert!(matches!(FieldTool::Signature.new_field(None), NewField::Signature));
    assert_eq!(FieldTool::TextTable.default_size(), (180.0, 110.0));
    assert_eq!(FieldTool::List.default_size(), (144.0, 54.0));
    assert_eq!(FieldTool::Button.default_size(), (72.0, 22.0));
    assert_eq!(FieldTool::Image.default_size(), (144.0, 108.0));
    assert_eq!(FieldTool::Signature.default_size(), (180.0, 36.0));
    assert_eq!(FieldTool::Date.default_size(), (108.0, 22.0));
}

#[test]
fn a_radio_button_joins_a_selected_group_with_the_next_free_choice() {
    let group = field("Pick", FormFieldKind::Radio, vec![widget([0.0; 4], Some("Choice1")), widget([0.0; 4], Some("Choice3"))]);
    match FieldTool::Radio.new_field(Some(&group)) {
        NewField::Radio { group, export } => assert_eq!((group.as_deref(), export.as_str()), (Some("Pick"), "Choice2")),
        other => panic!("{other:?}"),
    }
    let text = field("Name", FormFieldKind::Text, vec![widget([0.0; 4], None)]);
    assert!(matches!(FieldTool::Radio.new_field(Some(&text)), NewField::Radio { group: None, .. }));
}

#[test]
fn shift_clicking_the_anchor_hands_the_selection_on() {
    let mut p = PrepareView::default();
    let (a, b) = (("a".to_string(), 0), ("b".to_string(), 0));
    p.select(a.clone(), false);
    p.select(b.clone(), true);
    assert_eq!(p.also, [b.clone()]);
    p.select(a.clone(), true);
    assert_eq!((p.selected.clone(), p.also.clone()), (Some(b.clone()), Vec::new()));
    p.select(b, true);
    assert_eq!(p.selected, None);
}

#[test]
fn drawing_or_selecting_leaves_a_rect_alone() {
    let r = Rect::from_min_max(pos2(10.0, 10.0), pos2(50.0, 30.0));
    assert_eq!(dragged(r, Grab::Draw(pos2(0.0, 0.0)), vec2(5.0, 5.0), false), r);
    assert_eq!(dragged(r, Grab::Select(pos2(0.0, 0.0)), vec2(5.0, 5.0), true), r);
}

#[test]
fn no_badge_is_placed_where_every_slot_is_taken() {
    let page = Rect::from_min_size(pos2(0.0, 0.0), vec2(24.0, 14.0));
    let size = vec2(24.0, 14.0);
    assert_eq!(place_tab_badge(page, page, size, &[page]), None);
}

#[test]
fn a_right_click_makes_a_selected_field_the_anchor() {
    let form = vec![
        field("a", FormFieldKind::Text, vec![widget([0.0, 0.0, 10.0, 10.0], None)]),
        field("b", FormFieldKind::Text, vec![widget([0.0; 4], None)]),
    ];
    let mut v = view();
    v.prepare.selected = Some(("a".into(), 0));
    v.prepare.also = vec![("b".into(), 0)];
    v.prepare.grab = Some((0, Grab::Move(None), pos2(0.0, 0.0)));
    context(&form, 1, 0, &mut v);
    assert_eq!(v.prepare.selected, Some(("a".into(), 0)), "not while a field is dragged");
    v.prepare.grab = None;
    context(&form, 1, 0, &mut v);
    assert_eq!(v.prepare.selected, Some(("b".into(), 0)));
    assert_eq!(v.prepare.also, [("a".to_string(), 0)]);
}

#[test]
fn every_alignment_lines_fields_up_with_the_anchor() {
    let form = vec![
        field("a", FormFieldKind::Text, vec![widget([100.0, 100.0, 200.0, 140.0], None)]),
        field("b", FormFieldKind::Text, vec![widget([10.0, 10.0, 30.0, 20.0], None)]),
    ];
    let anchor = ("a".to_string(), 0);
    let others = [("b".to_string(), 0)];
    assert_eq!(arrange(&form, &anchor, &[("missing".to_string(), 0)], Arrange::AlignLeft), None);
    let expected = [
        (Arrange::AlignLeft, [100.0, 10.0, 120.0, 20.0]),
        (Arrange::AlignRight, [180.0, 10.0, 200.0, 20.0]),
        (Arrange::AlignTop, [10.0, 130.0, 30.0, 140.0]),
        (Arrange::AlignBottom, [10.0, 100.0, 30.0, 110.0]),
        (Arrange::AlignCenterH, [140.0, 10.0, 160.0, 20.0]),
        (Arrange::AlignCenterV, [10.0, 115.0, 30.0, 125.0]),
        (Arrange::SameWidth, [10.0, 10.0, 110.0, 20.0]),
        (Arrange::SameHeight, [10.0, -20.0, 30.0, 20.0]),
    ];
    for (op, rect) in expected {
        let edit = arrange(&form, &anchor, &others, op).expect("an edit");
        assert!(format!("{edit:?}").contains(&format!("{rect:?}")), "{op:?}: {edit:?}");
    }
}

#[test]
fn escape_ends_a_marquee_then_the_selection() {
    use egui_kittest::Harness;
    let mut v = view();
    v.prepare.selected = Some(("a".into(), 0));
    v.prepare.marquee_before = Some(vec![("a".into(), 0)]);
    let mut h = Harness::new_ui_state(|ui, v: &mut DocView| keys(ui.ctx(), PageKeys::new(false), v), v);
    h.run();
    h.key_press(egui::Key::Escape);
    h.run();
    assert!(h.state().prepare.marquee_before.is_none());
    h.key_press(egui::Key::Escape);
    h.run();
    assert_eq!(h.state().prepare.selected, None);
}

#[test]
fn after_adding_a_radio_button_the_new_button_is_selected() {
    let form = vec![field("Pick", FormFieldKind::Radio, vec![widget([0.0; 4], Some("Choice1")), widget([0.0; 4], Some("Choice2"))])];
    let mut v = view();
    v.prepare.selected = Some(("Pick".into(), 0));
    // The form had one field before the edit, as it has now: a button joined the group.
    v.prepare.select_added = Some(1);
    after_refresh(&mut v, &form);
    assert_eq!(v.prepare.selected, Some(("Pick".into(), 1)));
}

// Field Properties, drawn whole.

type PropsState = (FieldDraft, bool);

fn props_harness(d: FieldDraft) -> egui_kittest::Harness<'static, PropsState> {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut ready = false;
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(800.0, 1000.0)).with_accessibility_check(false).build_ui_state(
        move |ui, s: &mut PropsState| {
            if !ready {
                crate::theme::install_fonts(ui.ctx());
                ready = true;
                return;
            }
            if body(ui, &mut s.0, &theme::Tokens::get(ui.ctx())).1 {
                s.1 = true;
            }
        },
        (d, false),
    );
    h.run_steps(3);
    h
}

fn props_draft(kind: FormFieldKind, tab: FieldTab) -> FieldDraft {
    let mut d = FieldDraft::new(&field("f", kind, vec![widget([10.0, 10.0, 110.0, 30.0], Some("Yes"))]), 0);
    d.tab = tab;
    d
}

fn choose_in<S>(h: &mut egui_kittest::Harness<'_, S>, combo: usize, label: &str) {
    use egui_kittest::kittest::Queryable;
    h.get_all_by_role(egui::accesskit::Role::ComboBox).nth(combo).expect("list box").click();
    h.run_steps(2);
    h.get_by_label(label).click();
    h.run_steps(3);
}

fn click<S>(h: &mut egui_kittest::Harness<'_, S>, label: &str) {
    use egui_kittest::kittest::Queryable;
    h.get_by_label(label).click();
    h.run_steps(2);
}

#[test]
fn the_appearance_tab_sets_size_font_and_border() {
    let mut d = props_draft(FormFieldKind::Text, FieldTab::Appearance);
    d.look =
        Some(FieldLook { border: Some([0.0; 3]), fill: None, width: 1.5, style: BorderStyle::Solid, text: [0.0; 3], font: FieldFont::Helvetica });
    let mut h = props_harness(d);
    click(&mut h, "Auto");
    assert_eq!(h.state().0.font_size, 12.0);
    choose_in(&mut h, 0, "Courier");
    choose_in(&mut h, 1, "Thick");
    choose_in(&mut h, 2, "Beveled");
    let look = h.state().0.look.expect("look");
    assert_eq!((look.font, look.width, look.style), (FieldFont::Courier, 3.0, BorderStyle::Beveled));
    click(&mut h, "Cancel");
    assert!(h.state().1);
}

#[test]
fn a_field_without_a_look_shows_only_its_size() {
    use egui_kittest::kittest::Queryable;
    let h = props_harness(props_draft(FormFieldKind::Text, FieldTab::Appearance));
    assert!(h.query_by_label("Borders and Colors").is_none());
    let h = props_harness(props_draft(FormFieldKind::Text, FieldTab::Validate));
    h.get_by_label("Field value is not validated");
}

#[test]
fn text_options_set_and_clear_flags_and_a_comb_limits_the_field() {
    use pdfcraft_engine::field_flags as ff;
    let mut h = props_harness(props_draft(FormFieldKind::Text, FieldTab::Options));
    click(&mut h, "Password");
    assert_ne!(h.state().0.flags & ff::PASSWORD, 0);
    click(&mut h, "Password");
    assert_eq!(h.state().0.flags & ff::PASSWORD, 0);
    click(&mut h, "Comb of");
    h.run_steps(2);
    let d = &h.state().0;
    assert!(d.flags & ff::COMB != 0 && d.limit && !d.multiline && d.max_len == 10);
}

#[test]
fn a_check_box_is_checked_by_default_and_takes_a_style() {
    let mut d = props_draft(FormFieldKind::CheckBox, FieldTab::Options);
    d.on_state = "Yes".into();
    d.check_style = Some(pdfcraft_engine::CheckStyle::Check);
    let mut h = props_harness(d);
    click(&mut h, "Check box is checked by default");
    assert_eq!(h.state().0.default, "Yes");
    choose_in(&mut h, 0, "Star");
    assert_eq!(h.state().0.check_style, Some(pdfcraft_engine::CheckStyle::Star));
    // A radio button without a known style offers none.
    let h = props_harness(props_draft(FormFieldKind::Radio, FieldTab::Options));
    assert!(egui_kittest::kittest::Queryable::query_by_label(&h, "Button Style:").is_none());
}

#[test]
fn a_list_box_adds_orders_removes_and_defaults_its_items() {
    use egui_kittest::kittest::Queryable;
    let mut h = props_harness(props_draft(FormFieldKind::List, FieldTab::Options));
    h.get_by_label("Add the choices people pick from.");
    for item in ["Alpha", "Beta"] {
        h.state_mut().0.new_option = item.into();
        h.run_steps(1);
        click(&mut h, "Add");
    }
    assert_eq!(h.state().0.options, ["Alpha", "Beta"]);
    click(&mut h, "Up");
    assert_eq!(h.state().0.options, ["Beta", "Alpha"]);
    // The item list shows "Alpha" too: the list box's entry is the last drawn.
    h.get_all_by_role(egui::accesskit::Role::ComboBox).nth(1).expect("list box").click();
    h.run_steps(2);
    h.get_all_by_label("Alpha").last().expect("entry").click();
    h.run_steps(3);
    assert_eq!(h.state().0.default, "Alpha");
    h.get_all_by_label("Delete").next().expect("delete").click();
    h.run_steps(2);
    assert_eq!(h.state().0.options, ["Alpha"]);
}
