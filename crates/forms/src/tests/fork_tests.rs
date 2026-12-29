// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;

/// A signature field takes the fields it locks (`/Lock`) and the reasons a signer must choose from
/// (`/SV /Reasons`, with `/Ff` bit 4), each an object of its own; clearing either removes it and
/// keeps the field's other seed values. Other fields, a signed signature field and a blank reason
/// are refused.
#[test]
fn a_signature_field_takes_a_lock_and_reasons_to_sign_for() {
    let mut doc = fixture();
    let sig = add_field(&mut doc, 0, [300.0, 50.0, 500.0, 100.0], &NewField::Signature, Some("Approval")).unwrap();
    let obj = fields(&doc).into_iter().find(|f| f.name == sig).unwrap().obj;
    let entry = |doc: &Document, key: &[u8]| doc.get(obj).as_dict().and_then(|d| d.get(key).map(|v| (*doc.resolve(v)).clone()));
    let texts =
        |o: Option<&Object>| -> Vec<String> { o.and_then(Object::as_array).unwrap().iter().map(|s| s.as_string().unwrap().to_text()).collect() };
    let both = |lock, reasons| FieldProps { signature_lock: Some(lock), signature_reasons: Some(reasons), ..FieldProps::default() };
    set_props(&mut doc, &sig, &both(Some(SigLock::Include(vec!["name".into(), "id".into()])), Some(vec!["Approved".into()]))).unwrap();
    let indirect = |doc: &Document, key: &[u8]| doc.get(obj).as_dict().and_then(|d| d.get(key).and_then(Object::as_ref));
    assert!(indirect(&doc, b"Lock").is_some() && indirect(&doc, b"SV").is_some());
    let lock = entry(&doc, b"Lock").unwrap();
    let lock = lock.as_dict().unwrap();
    assert_eq!((lock.name(b"Type"), lock.name(b"Action")), (Some(&b"SigFieldLock"[..]), Some(&b"Include"[..])));
    assert_eq!(texts(lock.get(b"Fields")), ["name", "id"]);
    let sv = entry(&doc, b"SV").unwrap();
    let sv = sv.as_dict().unwrap();
    assert_eq!((texts(sv.get(b"Reasons")), sv.get(b"Ff").and_then(Object::as_int)), (vec!["Approved".to_string()], Some(8)));
    set_props(&mut doc, &sig, &FieldProps { signature_lock: Some(Some(SigLock::All)), ..FieldProps::default() }).unwrap();
    let lock = entry(&doc, b"Lock").unwrap();
    assert_eq!((lock.as_dict().unwrap().name(b"Action"), lock.as_dict().unwrap().get(b"Fields")), (Some(&b"All"[..]), None));
    // Another seed value (the SubFilter, Ff bit 2) stays when the reasons go; with nothing left, so
    // does /SV. The seed values it had are left as they were.
    let seed = indirect(&doc, b"SV").unwrap();
    doc.update_dict(seed, |sv| {
        sv.set(b"SubFilter".to_vec(), Object::Array(vec![Object::name("ETSI.CAdES.detached")]));
        sv.set(b"Ff".to_vec(), Object::Int(8 | 2));
    })
    .unwrap();
    set_props(&mut doc, &sig, &both(None, None)).unwrap();
    assert_eq!(entry(&doc, b"Lock"), None);
    let sv = entry(&doc, b"SV").unwrap();
    let sv = sv.as_dict().unwrap();
    assert_eq!((sv.get(b"Reasons"), sv.get(b"Ff").and_then(Object::as_int), sv.contains(b"SubFilter")), (None, Some(2), true));
    assert!(indirect(&doc, b"SV").is_some_and(|r| r != seed) && doc.get(seed).as_dict().unwrap().contains(b"Reasons"));
    let seed = indirect(&doc, b"SV").unwrap();
    doc.update_dict(seed, |sv| {
        sv.remove(b"SubFilter");
        sv.remove(b"Ff");
    })
    .unwrap();
    set_props(&mut doc, &sig, &FieldProps { signature_reasons: Some(Some(vec!["Approved".into()])), ..FieldProps::default() }).unwrap();
    set_props(&mut doc, &sig, &FieldProps { signature_reasons: Some(None), ..FieldProps::default() }).unwrap();
    assert_eq!(entry(&doc, b"SV"), None);
    // Refused before anything is written.
    let refused = |doc: &mut Document, name: &str, props: &FieldProps| matches!(set_props(doc, name, props), Err(FormError::Invalid(_)));
    assert!(refused(&mut doc, "name", &FieldProps { signature_lock: Some(Some(SigLock::All)), ..FieldProps::default() }));
    assert!(refused(&mut doc, "name", &FieldProps { signature_reasons: Some(None), ..FieldProps::default() }));
    assert!(refused(&mut doc, &sig, &FieldProps { signature_reasons: Some(Some(vec![" ".into()])), ..FieldProps::default() }));
    assert!(refused(&mut doc, &sig, &FieldProps { signature_reasons: Some(Some(Vec::new())), ..FieldProps::default() }));
    doc.update_dict(obj, |d| d.set(b"V".to_vec(), Object::Dict(pdfcraft_cos::Dict::new()))).unwrap();
    assert!(refused(&mut doc, &sig, &FieldProps { signature_lock: Some(None), ..FieldProps::default() }));
}

/// A script can clear its own value, then another can edit a different field before an average.
/// The cached list must omit a missing scalar, just as a fresh read of /V does.
#[test]
fn recalculation_ignores_cleared_operands_after_a_script_updates_another_field() {
    struct Clear<'a>(&'a str);
    impl Scripts for Clear<'_> {
        fn run(&mut self, _: FieldEvent, js: &str, _: &Field, _: &str, _: &[Field], _: &Document) -> ScriptResult {
            let (value, changes) = match js {
                "clear" => (self.0, vec![]),
                "touch" => ("1", vec![FieldChange { name: "note".into(), value: Some(vec!["updated".into()]), ..Default::default() }]),
                _ => panic!("unexpected script {js}"),
            };
            ScriptResult { rc: true, value: value.into(), value_set: true, changes, message: None }
        }
    }

    for cleared in ["", "Off"] {
        let mut doc = one_page();
        for (i, name) in ["a", "b", "d", "note", "mean"].into_iter().enumerate() {
            let y = 20.0 + i as f64 * 30.0;
            add_field(&mut doc, 0, [10.0, y, 100.0, y + 20.0], &NewField::Text { multiline: false }, Some(name)).unwrap();
        }
        set_value(&mut doc, "a", &FieldValue::Text("6".into())).unwrap();
        set_value(&mut doc, "d", &FieldValue::Text("8".into())).unwrap();
        set_field_script(&mut doc, "a", "calculate", Some("clear")).unwrap();
        set_field_script(&mut doc, "b", "calculate", Some("touch")).unwrap();
        set_field_script(&mut doc, "mean", "calculate", Some(r#"AFSimple_Calculate("AVG", new Array("a", "d"));"#)).unwrap();
        set_calculation_order(&mut doc, &["a".into(), "b".into(), "mean".into()]).unwrap();
        recalculate_with(&mut doc, &mut Clear(cleared)).unwrap();
        let snapshot = fields(&doc);
        let value = |name: &str| snapshot.iter().find(|f| f.name == name).unwrap().value.clone();
        assert!(value("a").is_empty());
        assert_eq!(value("note"), ["updated"]);
        assert_eq!(value("mean"), ["8"], "cleared to {cleared:?}");
    }
}

fn mixed_children() -> Document {
    document(&[
        "<< /Type /Catalog /Pages 2 0 R /AcroForm 4 0 R >>".into(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 600 800] >>".into(),
        "<< /Type /Page /Parent 2 0 R /Annots [6 0 R 7 0 R 8 0 R] >>".into(),
        "<< /Fields [5 0 R 8 0 R] /DA (/Helv 0 Tf 0 g) >>".into(),
        "<< /FT /Tx /T (group) /V (6) /Kids 9 0 R >>".into(),
        "<< /Subtype /Widget /Parent 5 0 R /Rect [10 10 100 30] /P 3 0 R >>".into(),
        "<< /Subtype /Widget /Parent 5 0 R /T (child) /Rect [10 40 100 60] /P 3 0 R >>".into(),
        "<< /Subtype /Widget /FT /Tx /T (other) /Rect [10 70 100 90] /P 3 0 R >>".into(),
        "[6 0 R 7 0 R]".into(),
    ])
}

/// A terminal field can have both a widget and a named child. The latter inherits /V and /Ff.
#[test]
fn recalculation_refreshes_named_children_beside_a_widget() {
    for change in [
        FieldChange { name: "group".into(), value: Some(vec!["7".into()]), ..Default::default() },
        FieldChange { name: "group".into(), read_only: Some(true), ..Default::default() },
        FieldChange { name: "group".into(), required: Some(true), ..Default::default() },
    ] {
        let mut doc = mixed_children();
        let mut cached = fields(&doc);
        let child = |all: &[Field]| {
            let field = all.iter().find(|f| f.name == "group.child").unwrap();
            (field.value.clone(), field.flags, field.widgets[0].read_only)
        };
        let before = child(&cached);
        if scripting::apply_changes_with_fields(&mut doc, &[change], "", None, &mut NoScripts, &mut cached).unwrap() {
            cached = fields(&doc);
        }
        let now = child(&fields(&doc));
        assert_ne!(before, now);
        assert_eq!(child(&cached), now);
    }
}

/// The next script must see the new inherited value and the option selected by the previous one.
#[test]
fn recalculation_supplies_a_fresh_snapshot_to_later_scripts() {
    struct Calculate;
    impl Scripts for Calculate {
        fn run(&mut self, _: FieldEvent, js: &str, _: &Field, _: &str, all: &[Field], doc: &Document) -> ScriptResult {
            let value = match js {
                "parent" => "12",
                "choose" => "second",
                "inspect" => {
                    let snapshot = |list: &[Field]| {
                        let child = list.iter().find(|f| f.name == "group.child").unwrap();
                        let combo = list.iter().find(|f| f.name == "choice").unwrap();
                        (child.value.clone(), combo.value.clone(), combo.selected.clone())
                    };
                    assert_eq!(snapshot(all), snapshot(&fields(doc)));
                    assert_eq!(snapshot(all), (vec!["12".into()], vec!["second".into()], vec![1]));
                    "seen"
                }
                _ => panic!("unexpected script {js}"),
            };
            ScriptResult { rc: true, value: value.into(), value_set: true, changes: Vec::new(), message: None }
        }
    }

    let mut doc = mixed_children();
    let combo = NewField::Combo { options: vec!["first".into(), "second".into()], editable: false };
    add_field(&mut doc, 0, [10.0, 100.0, 100.0, 120.0], &combo, Some("choice")).unwrap();
    for (field, script) in [("group", "parent"), ("choice", "choose"), ("other", "inspect")] {
        set_field_script(&mut doc, field, "calculate", Some(script)).unwrap();
    }
    set_calculation_order(&mut doc, &["group".into(), "choice".into(), "other".into()]).unwrap();
    recalculate_with(&mut doc, &mut Calculate).unwrap();
    assert_eq!(fields(&doc).iter().find(|f| f.name == "other").unwrap().value, ["seen"]);
}

/// A script can target either of two fields with the same name. Only the actual event target needs a refresh.
#[test]
fn input_refresh_matches_both_object_and_name_across_events() {
    struct Change(FieldChange);
    impl Scripts for Change {
        fn run(&mut self, event: FieldEvent, _: &str, _: &Field, value: &str, _: &[Field], _: &Document) -> ScriptResult {
            let changes = if matches!(event, FieldEvent::Keystroke) { vec![self.0.clone()] } else { Vec::new() };
            ScriptResult { rc: true, value: value.into(), value_set: false, changes, message: None }
        }
    }

    let mut doc = mixed_children();
    let all = fields(&doc);
    let mut target = all.iter().find(|f| f.name == "other").unwrap().clone();
    let other = all.iter().find(|f| f.name == "group").unwrap().obj;
    target.actions.scripts.keystroke = Some("edit".into());
    target.actions.scripts.validate = Some("check".into());
    for (name, object, refresh) in
        [("other", None, true), ("other", Some(target.obj), true), ("other", Some(other), false), ("group", Some(target.obj), false)]
    {
        let mut script = Change(FieldChange { name: name.into(), object, required: Some(true), ..Default::default() });
        let (value, changed) = scripting::accept(&mut doc, &target, "value", &mut script).unwrap();
        assert_eq!(value, "value");
        assert_eq!(changed, refresh);
    }
}
