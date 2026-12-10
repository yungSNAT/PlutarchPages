//! Shared Field Properties: the Options tab, the colour rows and an OK with nothing checked.

use crate::support::AppHarness as _;
use craft::ui::dialog::StackDialog;
use egui::accesskit::Role;
use egui_kittest::{Harness, kittest::Queryable};
use pdfcraft_engine::{Edit, NewField, Session, field_flags};
use pdfcraft_ui_egui::PdfCraftApp;
use pdfcraft_ui_egui::bulk_fields::SharedFieldPropsDialog;

fn fixture() -> Vec<u8> {
    let mut s = Session::new();
    let bytes = s.create_blank(300.0, 400.0, 1).unwrap();
    let id = s.open("form.pdf", None, bytes, None).unwrap();
    for (name, rect, kind) in [
        ("alpha", [40.0, 290.0, 230.0, 314.0], NewField::Text { multiline: false }),
        ("beta", [40.0, 240.0, 230.0, 264.0], NewField::Text { multiline: false }),
        ("consent", [40.0, 180.0, 54.0, 194.0], NewField::CheckBox),
        ("agree", [80.0, 180.0, 94.0, 194.0], NewField::CheckBox),
    ] {
        s.apply(id, Edit::AddField { name: Some(name.into()), page: 0, rect, kind }).unwrap();
    }
    s.save_bytes(id).unwrap().as_ref().clone()
}

fn harness() -> Harness<'static, PdfCraftApp> {
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).with_step_dt(1.0 / 60.0).build_eframe(|cc| {
        crate::support::install_runtime(&cc.egui_ctx);
        let mut app = crate::control::new_app();
        app.set_option(&egui::Context::default(), "language", "en").unwrap();
        app.open_bytes(&egui::Context::default(), "form.pdf", None, fixture()).unwrap();
        app.execute(&egui::Context::default(), "form.prepare");
        app
    });
    h.run_steps(4);
    h
}

fn doc<'a>(h: &'a Harness<'static, PdfCraftApp>) -> &'a pdfcraft_engine::Document {
    let s = h.state();
    s.session.get(s.views[0].id).unwrap()
}

fn select(h: &mut Harness<'static, PdfCraftApp>, names: &[&str]) {
    let p = &mut h.state_mut().views[0].session.prepare;
    p.selected = names.first().map(|n| (n.to_string(), 0));
    p.also = names.iter().skip(1).map(|n| (n.to_string(), 0)).collect();
    h.execute("form.field.properties");
    h.run_steps(4);
}

fn shared(h: &Harness<'static, PdfCraftApp>) -> serde_json::Value {
    h.state().dialogs.get::<SharedFieldPropsDialog>().and_then(|d| d.json_fields()).expect("Shared Field Properties is open")
}

fn open(h: &Harness<'static, PdfCraftApp>) -> bool {
    h.state().dialogs.is_open::<SharedFieldPropsDialog>()
}

fn has_group(h: &Harness<'static, PdfCraftApp>, label: &str) -> bool {
    h.query_by_role_and_label(Role::Group, label).is_some()
}

/// Ticks the Enable box of the row `label`: a row's controls stay disabled until it applies.
fn enable(h: &mut Harness<'static, PdfCraftApp>, label: &str) {
    h.get_by_role_and_label(Role::Group, label).get_by_role_and_label(Role::CheckBox, "Enable").click();
    h.run_steps(4);
}

/// Opens the Appearance tab, brings the group `label` into view and ticks its Enable box.
fn appearance_group(h: &mut Harness<'static, PdfCraftApp>, label: &str) {
    h.get_by_label("Appearance").click();
    h.run_steps(4);
    h.get_by_role_and_label(Role::Group, label).scroll_to_me();
    h.run_steps(4);
    enable(h, label);
}

/// Answers the colour picker Other… opened with `hex`: Enter in the hex box is the picker's OK.
fn pick_hex(h: &mut Harness<'static, PdfCraftApp>, group: &str, hex: &str) {
    h.get_by_role_and_label(Role::Group, group).get_by_label("Other colour…").click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::TextInput, "Hex color").click();
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.get_by_role_and_label(Role::TextInput, "Hex color").type_text(hex);
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
}

#[test]
fn ok_with_nothing_checked_closes_without_an_edit() {
    let mut h = harness();
    select(&mut h, &["alpha", "beta"]);
    assert!(open(&h));
    h.get_by_label("OK").click();
    h.run_steps(4);
    assert!(!open(&h), "an empty draft is accepted");
    assert_eq!(doc(&h).can_undo(), None, "and makes no edit");
}

#[test]
fn text_fields_get_their_options_and_a_multiline_choice_applies() {
    let mut h = harness();
    select(&mut h, &["alpha", "beta"]);
    h.get_by_label("Options").click();
    h.run_steps(4);
    assert_eq!(shared(&h)["tab"], "Options");
    for label in ["Alignment:", "Multi-line", "Character limit:", "Scroll long text", "Check spelling", "Password", "Comb of characters"] {
        assert!(has_group(&h, label), "{label} is a row for text fields");
    }
    assert!(!has_group(&h, "Button Style:"), "check box rows are not shown for text fields");
    h.get_by_label("Character limit 0 means no limit. A comb of characters needs a limit.");
    enable(&mut h, "Multi-line");
    assert_eq!(shared(&h)["multiline"]["apply"], true);
    h.get_by_role_and_label(Role::Group, "Multi-line").get_by_role(Role::ComboBox).click();
    h.run_steps(2);
    h.get_by_role_and_label(Role::ListBoxOption, "Yes").click();
    h.run_steps(4);
    assert_eq!(shared(&h)["multiline"]["value"], true);
    h.get_by_label("OK").click();
    h.run_steps(4);
    assert!(!open(&h));
    for name in ["alpha", "beta"] {
        assert!(doc(&h).form.iter().find(|f| f.name == name).unwrap().has(field_flags::MULTILINE), "{name} is multi-line");
    }
}

#[test]
fn check_boxes_get_a_button_style_and_no_text_options() {
    let mut h = harness();
    select(&mut h, &["consent", "agree"]);
    h.get_by_label("Options").click();
    h.run_steps(4);
    assert!(has_group(&h, "Button Style:"));
    for label in ["Alignment:", "Multi-line", "Character limit:", "Password"] {
        assert!(!has_group(&h, label), "{label} is only for text fields");
    }
    assert!(h.query_by_label("Character limit 0 means no limit. A comb of characters needs a limit.").is_none());
}

#[test]
fn a_text_colour_swatch_makes_the_colour_concrete() {
    let mut h = harness();
    select(&mut h, &["alpha", "beta"]);
    appearance_group(&mut h, "Text Color:");
    h.get_by_role_and_label(Role::Group, "Text Color:").get_by_label("Red").click();
    h.run_steps(4);
    assert_eq!(shared(&h)["text"]["value"], serde_json::json!([0.89, 0.13, 0.13]));
    assert_eq!(shared(&h)["text"]["mixed"], false);
}

#[test]
fn other_colour_answers_the_row_that_asked() {
    let mut h = harness();
    select(&mut h, &["alpha", "beta"]);
    appearance_group(&mut h, "Text Color:");
    pick_hex(&mut h, "Text Color:", "0000FF");
    assert!(open(&h), "the picker's answer leaves the shared dialog open");
    assert_eq!(shared(&h)["text"]["value"], serde_json::json!([0.0, 0.0, 1.0]));
    appearance_group(&mut h, "Fill Color:");
    pick_hex(&mut h, "Fill Color:", "FF0000");
    assert_eq!(shared(&h)["fill"]["value"], serde_json::json!([1.0, 0.0, 0.0]));
    assert_eq!(shared(&h)["fill"]["mixed"], false);
    assert_eq!(shared(&h)["text"]["value"], serde_json::json!([0.0, 0.0, 1.0]), "the text row keeps its own answer");
}
