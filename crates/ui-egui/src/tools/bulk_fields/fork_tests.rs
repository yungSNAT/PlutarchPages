//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use egui::accesskit::Role;
use egui_kittest::kittest::Queryable;
use pdfcraft_engine::{NewField, Session};

use super::*;

/// A blank one-page document with `fields` added down page 1, saved.
fn form(fields: Vec<(&'static str, NewField)>) -> std::sync::Arc<Vec<u8>> {
    let mut s = Session::new();
    let bytes = s.create_blank(300.0, 400.0, 1).unwrap();
    let id = s.open("form.pdf", None, bytes, None).unwrap();
    for (k, (name, kind)) in fields.into_iter().enumerate() {
        let top = 380.0 - 40.0 * k as f64;
        s.apply(id, Edit::AddField { name: Some(name.into()), page: 0, rect: [40.0, top - 24.0, 230.0, top], kind }).unwrap();
    }
    s.save_bytes(id).unwrap()
}

/// The shared draft for every field of `fields`.
fn draft(fields: Vec<(&'static str, NewField)>) -> Draft {
    let names = fields.iter().map(|(n, _)| (*n).to_owned()).collect();
    let mut s = Session::new();
    let id = s.open("form.pdf", None, form(fields), None).unwrap();
    Draft::new(s.get(id).unwrap(), names).unwrap()
}

fn combo(options: &[&str]) -> NewField {
    NewField::Combo { options: options.iter().map(|o| (*o).to_owned()).collect(), editable: false }
}

fn list(options: &[&str]) -> NewField {
    NewField::List { options: options.iter().map(|o| (*o).to_owned()).collect(), multi: false }
}

fn bits(d: &Draft) -> Vec<u32> {
    d.flags.iter().map(|(bit, ..)| *bit).collect()
}

#[test]
fn one_field_alone_is_not_a_shared_selection() {
    let mut s = Session::new();
    let id = s.open("form.pdf", None, form(vec![("solo", NewField::Text { multiline: false })]), None).unwrap();
    let err = Draft::new(s.get(id).unwrap(), vec!["solo".into()]).unwrap_err();
    assert!(err.contains("could not be found"), "{err}");
}

#[test]
fn choice_fields_offer_the_flags_their_kind_shares() {
    let combos = draft(vec![("a", combo(&["x", "y"])), ("b", combo(&["z"]))]);
    assert!(bits(&combos).contains(&field_flags::EDIT) && bits(&combos).contains(&field_flags::SORT));
    let lists = draft(vec![("a", list(&["x", "y"])), ("b", list(&["z"]))]);
    assert!(bits(&lists).contains(&field_flags::MULTI_SELECT) && !bits(&lists).contains(&field_flags::EDIT));
    let both = draft(vec![("a", combo(&["x"])), ("b", list(&["y"]))]);
    assert!(!bits(&both).contains(&field_flags::EDIT) && !bits(&both).contains(&field_flags::MULTI_SELECT));
    assert!(bits(&both).contains(&field_flags::COMMIT_ON_SEL_CHANGE));
}

#[test]
fn fields_sharing_one_font_name_it() {
    let d = draft(vec![("a", NewField::Text { multiline: false }), ("b", NewField::Text { multiline: false })]);
    assert!(!d.font.mixed);
    assert_ne!(d.font_label, "Mixed");
}

#[test]
fn edits_refuse_another_document_and_apply_reports_it() {
    let bytes = form(vec![("a", NewField::Text { multiline: false }), ("b", NewField::Text { multiline: false })]);
    let mut app = crate::PdfCraftApp::new();
    app.open_bytes("first.pdf", None, bytes.to_vec()).unwrap();
    app.open_bytes("second.pdf", None, bytes.to_vec()).unwrap();
    let (first, second) = (app.views[0].id, app.views[1].id);
    let d = Draft::new(app.session.get(first).unwrap(), vec!["a".into(), "b".into()]).unwrap();
    let err = d.edits(app.session.get(second).unwrap()).unwrap_err();
    assert!(err.contains("document changed"), "{err}");
    // The second document is the active one: applying the first's draft is refused.
    assert_eq!(app.active_ids().map(|(_, id)| id), Some(second));
    app.bulk_field_props = Some(d);
    assert!(!app.apply_bulk_field_props());
    assert!(app.bulk_field_props.as_ref().is_some_and(|d| d.error.is_some()));
}

/// Every property checked, so every editor is enabled.
fn apply_all(d: &mut Draft) {
    d.tooltip.apply = true;
    d.read_only.apply = true;
    d.required.apply = true;
    d.locked.apply = true;
    d.font_size.apply = true;
    d.font.apply = true;
    d.text.apply = true;
    d.border.apply = true;
    d.fill.apply = true;
    d.width.apply = true;
    d.style.apply = true;
    d.align.apply = true;
    d.multiline.apply = true;
    d.max_length.apply = true;
    d.check_style.apply = true;
    for (.., c) in &mut d.flags {
        c.apply = true;
    }
}

/// `d` drawn on `tab`, with each of its lists opened and closed again.
fn open_every_list(d: Draft, tab: Tab) -> egui_kittest::Harness<'static, Draft> {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut fonts = false;
    let mut h = egui_kittest::Harness::new_ui_state(
        move |ui, d: &mut Draft| {
            // The app's fonts (the semibold title) take effect from the next frame.
            if !fonts {
                ui.ctx().set_fonts(theme::font_definitions());
                fonts = true;
                return;
            }
            let t = theme::Tokens::get(ui.ctx());
            let _ = body(ui, d, &t);
        },
        d,
    );
    apply_all(h.state_mut());
    h.state_mut().tab = tab;
    h.run();
    let combos = h.query_all_by_role(Role::ComboBox).count();
    for i in 0..combos {
        h.query_all_by_role(Role::ComboBox).nth(i).unwrap().click();
        h.run();
        h.query_all_by_role(Role::ComboBox).nth(i).unwrap().click();
        h.run();
    }
    h
}

#[test]
fn every_list_of_the_text_field_tabs_opens() {
    let text = || draft(vec![("a", NewField::Text { multiline: false }), ("b", NewField::Text { multiline: false })]);
    let mut h = open_every_list(text(), Tab::Options);
    for align in [1, 2] {
        h.state_mut().align.value = align;
        h.run();
        assert_eq!(h.state().align.value, align, "drawing the list keeps the value");
    }
    let mut h = open_every_list(text(), Tab::Appearance);
    let had = h.state().border.value;
    h.get_all_by_label("No color").next().unwrap().click();
    h.run();
    assert_ne!(h.state().border.value.is_none(), had.is_none(), "No color toggles the border colour");
    let _ = open_every_list(text(), Tab::General);
}

#[test]
fn check_boxes_offer_the_button_style() {
    let d = draft(vec![("a", NewField::CheckBox), ("b", NewField::CheckBox)]);
    assert!(d.check_fields);
    let h = open_every_list(d, Tab::Options);
    h.get_by_label_contains("Button Style");
}
