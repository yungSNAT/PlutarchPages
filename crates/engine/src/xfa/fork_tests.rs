// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;

/// A pending focus on a row a move shifts follows that row; one on another row, on something
/// else or on nothing is left alone.
#[test]
fn a_pending_focus_follows_the_rows_a_move_shifts() {
    let p = "form[0].page1[0].table[0].row";
    let at = |i: usize| Some(format!("{p}[{i}].item[0]"));
    let shifted = |mut target: Option<String>, from, to| {
        shift_focus_after_move(&mut target, p, from, to);
        target
    };
    // Row 0 to 2: row 0 lands on 2, rows 1 and 2 move up one, row 3 stays.
    assert_eq!([0, 1, 2, 3].map(|i| shifted(at(i), 0, 2)), [at(2), at(0), at(1), at(3)]);
    // Row 2 to 0: row 2 lands on 0, rows 0 and 1 move down one, row 3 stays.
    assert_eq!([0, 1, 2, 3].map(|i| shifted(at(i), 2, 0)), [at(1), at(2), at(0), at(3)]);
    let elsewhere = Some("form[0].page1[0].qty[0]".to_string());
    assert_eq!(shifted(elsewhere.clone(), 0, 2), elsewhere);
    assert_eq!(shifted(None, 0, 2), None);
}

#[test]
fn a_script_can_clear_a_check_box_and_select_then_clear_a_radio_button() {
    let template = pdfcraft_xfa::fixtures::template_with_data(1, "<form><head><agree>1</agree><answer>Y</answer></head></form>")
        .replace("xfa.host.resetData();", "answer.rawValue = agree.rawValue == 1 ? ' N ' : '  '; agree.rawValue = 0;");
    let mut session = crate::Session::new();
    let id = session.open("radio.pdf", None, Arc::new(pdfcraft_xfa::fixtures::shell(&template)), None).unwrap();
    let check = |s: &crate::Session, id, agree: &[&str], answer: &[&str]| {
        let form = &s.get(id).unwrap().form;
        assert_eq!(form.iter().find(|f| f.name == "agree").unwrap().value, agree);
        assert_eq!(form.iter().find(|f| f.name == "answer").unwrap().value, answer);
    };
    check(&session, id, &["1"], &["Y"]);
    let mut current = id;
    for selection in [&["N"][..], &[]] {
        let out = session.run_javascript(current, "", Some("go")).unwrap();
        assert!(out.error.is_none(), "{out:?}");
        check(&session, current, &[], selection);
        let saved = session.save_bytes(current).unwrap();
        current = session.open("saved.pdf", None, saved, None).unwrap();
        check(&session, current, &[], selection);
    }
}

#[test]
fn a_save_button_trims_multiple_selections_and_keeps_their_order() {
    let template = pdfcraft_xfa::fixtures::fields_template("").replace(
        r#"<field name="langs""#,
        r#"<field name="save" w="1in" h="0.3in"><ui><button/></ui>
           <event activity="click"><script contentType="application/x-javascript">
            langs.rawValue = ' Spanish \r\n  \n French  \n';
            xfa.form.recalculate(true);
            app.execMenuItem('SaveAs');
           </script></event></field>
           <field name="langs""#,
    );
    let mut session = crate::Session::new();
    let id = session.open("choices.pdf", None, Arc::new(pdfcraft_xfa::fixtures::shell(&template)), None).unwrap();
    let out = session.run_javascript(id, "", Some("save")).unwrap();
    assert!(out.error.is_none(), "{out:?}");
    assert_eq!(out.requests, [Request::SaveAs]);
    let bytes = session.save_bytes(id).unwrap();
    let doc = pdfcraft_cos::Document::open(bytes.clone()).unwrap();
    let data = pdfcraft_xfa::data_of(&doc).unwrap();
    assert_eq!(data.text_at(&pdfcraft_xfa::som_to_path("form[0].page1[0].langs[0]")), Some("Spanish\nFrench"));
    let reopened = session.open("saved.pdf", None, bytes, None).unwrap();
    for page in [id, reopened] {
        let form = &session.get(page).unwrap().form;
        assert_eq!(form.iter().find(|f| f.name == "langs").unwrap().value, ["Spanish", "French"]);
    }
}

fn scripted_form(test: impl FnOnce(&mut pdfcraft_cos::Document, &Template, &mut XfaRun<'_>)) -> JsOutput {
    let xml = pdfcraft_xfa::fixtures::scripted_template();
    let (tpl, _) = pdfcraft_xfa::parse(&xml).unwrap();
    let mut doc = pdfcraft_cos::Document::open(Arc::new(pdfcraft_xfa::fixtures::shell(&xml))).unwrap();
    let mut out = JsOutput::default();
    let mut run = XfaRun { page_count: 1, out: &mut out, datasets: None, ran_away: false, highlight: false, time_scale: 1 };
    test(&mut doc, &tpl, &mut run);
    out
}

#[test]
fn a_missing_click_is_an_error_but_an_unscripted_focus_change_is_harmless() {
    let out = scripted_form(|doc, tpl, run| {
        let qty = "form[0].page1[0].qty[0]";
        assert!(has_event(doc, tpl, qty, "validate"));
        assert!(on_focus(doc, tpl, qty, "enter", run).unwrap().is_empty());
        assert_eq!(on_event(doc, tpl, qty, "click", run).unwrap_err(), format!("{qty} has no click script"));
    });
    assert!(out.errors.is_empty() && out.requests.is_empty());
}

#[test]
fn repeated_requests_at_the_layout_limit_warn_once_and_still_finish_the_form() {
    let out = scripted_form(|doc, tpl, run| {
        let mut runner = Runner::new(doc, tpl, run, EVENT_BUDGET_MS);
        runner.relayouts = MAX_RELAYOUTS_PER_EVENT;
        runner.relayout().unwrap();
        runner.relayout().unwrap();
        assert!(runner.fields().is_empty());
        runner.finish().unwrap();
        assert!(field_infos(doc).contains_key("qty"));
    });
    assert_eq!(out.errors.len(), 1);
    assert!(out.errors[0].contains(&format!("more than {MAX_RELAYOUTS_PER_EVENT} times")));
}

#[test]
fn only_omitted_scripts_trigger_the_event_limit_warning_and_only_once() {
    let out = scripted_form(|doc, _, run| {
        let xml = r#"<template xmlns="http://www.xfa.org/schema/xfa-template/3.3/"><subform name="form"><field name="plain"/></subform></template>"#;
        let (mut tpl, _) = pdfcraft_xfa::parse(xml).unwrap();
        let script = |text: &str| pdfcraft_xfa::model::Script { activity: "click".into(), text: text.into(), formcalc: true };
        tpl.root.scripts.resize(20_000, script("1"));
        tpl.root.scripts.push(script(" "));
        let mut runner = Runner::new(doc, &tpl, run, EVENT_BUDGET_MS);
        assert_eq!(runner.live().events.len(), 20_000);
        assert!(!runner.live().truncated);
        runner.finish().unwrap();
        assert!(run.out.errors.is_empty());

        tpl.root.scripts.push(script("2"));
        let mut runner = Runner::new(doc, &tpl, run, EVENT_BUDGET_MS);
        for _ in 0..2 {
            let live = runner.live();
            assert!(live.truncated);
            assert_eq!(live.events.len(), 20_000);
            assert_eq!(live.events.last().unwrap().script, "1");
            runner.invalidate();
        }
        runner.finish().unwrap();
    });
    assert_eq!(out.errors.len(), 1);
    assert!(out.errors[0].contains("20000 scripted events"));
}

#[test]
fn a_removed_target_does_not_consume_the_last_script_in_the_budget() {
    let out = scripted_form(|doc, tpl, run| {
        let mut runner = Runner::new(doc, tpl, run, EVENT_BUDGET_MS);
        let mut event = runner.events_of("form[0].page1[0].hello[0]", "click").pop().unwrap();
        runner.runs = MAX_SCRIPTS_PER_EVENT - 1;
        let target = std::mem::replace(&mut event.som, "form[0].page1[0].table[0].row[1].item[0]".into());
        assert!(runner.run(&event, "").unwrap().is_none());
        event.som = target;
        assert!(runner.run(&event, "").unwrap().is_some());
        assert!(runner.run(&event, "").unwrap().is_none());
        runner.finish().unwrap();
    });
    assert_eq!(out.alerts.len(), 1);
    assert_eq!(out.errors.len(), 1);
    assert!(out.errors[0].contains(&format!("more than {MAX_SCRIPTS_PER_EVENT} scripts ran")));
    assert!(out.errors[0].ends_with("1 more were skipped"));
}

#[test]
fn an_imported_windows_price_survives_saving_and_reopening() {
    let mut session = crate::Session::new();
    let original = pdfcraft_xfa::fixtures::static_shell("<form1><page1><name>Original</name></page1></form1>");
    let id = session.open("import.pdf", None, Arc::new(original), None).unwrap();
    let xml = b"<?xml version='1.0' encoding='windows-1252'?><form1><page1><name>\x93Cost \x8010\x94</name></page1></form1>";
    session.apply(id, crate::Edit::ImportData { name: "data.xml".into(), bytes: Arc::new(xml.to_vec()) }).unwrap();
    let saved = session.save_bytes(id).unwrap();
    let reopened = session.open("saved.pdf", None, saved, None).unwrap();
    for document in [id, reopened] {
        let form = &session.get(document).unwrap().form;
        assert_eq!(form.iter().find(|f| f.name.ends_with("name[0]")).unwrap().value, ["“Cost €10”"]);
    }
}

#[test]
fn the_xml_declaration_decides_how_ambiguous_data_bytes_are_read() {
    use crate::xfa_form::decode_data_file;
    // These bytes are also valid UTF-8. Keep each encoding's own interpretation.
    for (label, expected) in [("cp1252", "Â€"), ("ISO-8859-1", "Â\u{80}"), ("utf-8", "\u{80}")] {
        let xml = format!("<?xml version='1.0' encoding='{label}'?><data>\u{80}</data>");
        let text = decode_data_file(xml.as_bytes()).unwrap().unwrap();
        assert!(text.ends_with(&format!("<data>{expected}</data>")), "{label}: {text:?}");
    }
    // A character straddling the header limit must not hide an unsupported declaration.
    let prefix = "<?xml version='1.0' encoding='unknown'?><data>";
    let xml = format!("{prefix}{}é</data>", "a".repeat(255 - prefix.len()));
    assert!(decode_data_file(xml.as_bytes()).unwrap().is_err());
    // A processing instruction can describe an external stylesheet in a different encoding.
    let sheet = r#"<?xml-stylesheet type="text/css" href="style.css" encoding = "windows-1252"?><data>€</data>"#;
    assert_eq!(decode_data_file(sheet.as_bytes()).unwrap().unwrap(), sheet);
}

#[test]
fn a_code_page_declaration_cannot_override_a_unicode_marker() {
    use crate::xfa_form::decode_data_file;
    let xml = "<?xml version='1.0' encoding = 'cp1252'?><data>€</data>";
    let utf8 = format!("\u{feff}{xml}");
    let utf16: Vec<_> = xml.encode_utf16().flat_map(u16::to_le_bytes).collect();
    for data in [utf8.as_bytes(), &utf16] {
        assert!(decode_data_file(data).unwrap().unwrap_err().contains("conflicts"));
    }
    assert!(decode_data_file(b"\xffnot a data file").unwrap().is_err());
    let mut data = b"<?xml version='1.0' encoding = 'cp1252'?><data>".to_vec();
    data.extend_from_slice(b"\x80\x81\xa0\xad</data>");
    let decoded = decode_data_file(&data).unwrap().unwrap();
    assert!(decoded.ends_with("<data>€\u{81}\u{a0}\u{ad}</data>"), "{decoded:?}");
    let invalid_utf8 = [b"\xef\xbb\xbf".as_slice(), &data].concat();
    assert!(decode_data_file(&invalid_utf8).unwrap().is_err());
}

#[test]
fn alternating_resets_stop_at_the_per_event_limit_and_warn_once() {
    let price_som = "form[0].page1[0].price[0]";
    let price_path = pdfcraft_xfa::som_to_path(price_som);
    let ev = ScriptEvent { som: "form[0].page1[0].hello[0]".into(), activity: "click".into(), script: String::new(), formcalc: false, message: None };

    let out = scripted_form(|doc, tpl, run| {
        let mut runner = Runner::new(doc, tpl, run, EVENT_BUDGET_MS);
        runner.resets = MAX_RESETS_PER_EVENT - 1;
        // Consecutive resets coalesce into one scan and use the last reset slot.
        let batch = [
            XfaEffect::SetValue { som: price_som.into(), value: "99".into() },
            XfaEffect::ResetData(vec!["price".into()]),
            XfaEffect::ResetData(vec!["qty".into()]),
        ];
        assert!(!runner.apply_effects(&ev, &batch).expect("final allowed reset"));
        assert_eq!(runner.resets, MAX_RESETS_PER_EVENT, "coalesced resets use one slot");
        assert_eq!(runner.data.as_ref().and_then(|d| d.text_at(&price_path)), Some("5"), "allowed reset restores default");
        assert!(runner.run.out.errors.is_empty(), "cap warning must not fire within limit");

        // Alternating writes and resets past the cap leave later values intact and warn once.
        let overflow = [
            XfaEffect::SetValue { som: price_som.into(), value: "77".into() },
            XfaEffect::ResetData(vec!["price".into()]),
            XfaEffect::SetValue { som: price_som.into(), value: "88".into() },
            XfaEffect::ResetData(vec!["price".into()]),
        ];
        assert!(!runner.apply_effects(&ev, &overflow).expect("capped resets skip cleanly"));
        assert_eq!(runner.resets, MAX_RESETS_PER_EVENT, "skipped resets do not advance counter");
        assert_eq!(runner.data.as_ref().and_then(|d| d.text_at(&price_path)), Some("88"), "capped resets leave field untouched");
        runner.finish().expect("finish event");
    });
    assert_eq!(out.errors.len(), 1, "overflow warns once: {:?}", out.errors);
    assert!(out.errors[0].contains(&format!("more than {MAX_RESETS_PER_EVENT} times")), "{:?}", out.errors);

    // Counters already above the cap are rejected fail-closed as well.
    let above = scripted_form(|doc, tpl, run| {
        let mut runner = Runner::new(doc, tpl, run, EVENT_BUDGET_MS);
        runner.resets = MAX_RESETS_PER_EVENT + 1;
        runner.set_value(price_som, "42");
        runner.apply_reset(&["price".into()]).expect("above-cap reset skips cleanly");
        assert_eq!(runner.data.as_ref().and_then(|d| d.text_at(&price_path)), Some("42"), "above-cap reset must not overwrite value");
        runner.finish().expect("finish above-cap event");
    });
    assert_eq!(above.errors.len(), 1, "above-cap reset warns once: {:?}", above.errors);
}

#[test]
fn a_click_script_alternating_resets_and_writes_is_capped() {
    let total_iterations = MAX_RESETS_PER_EVENT + 5;
    let script = format!(r#"for (var i = 0; i &lt; {total_iterations}; i++) {{ price.rawValue = i + 10; xfa.host.resetData("price"); }}"#);
    let template = pdfcraft_xfa::fixtures::scripted_template().replace(r#"xfa.host.messageBox("Hello " + qty.rawValue);"#, &script);
    let mut session = crate::Session::new();
    let id = session.open("reset_cap.pdf", None, Arc::new(pdfcraft_xfa::fixtures::shell(&template)), None).expect("open form");
    let _ = session.take_js_output(id);

    let out = session.run_javascript(id, "", Some("hello")).expect("run click script");
    let expected_error = format!("The form's scripts asked to reset the form more than {MAX_RESETS_PER_EVENT} times; later resets were skipped");
    assert_eq!(out.error.as_deref(), Some(expected_error.as_str()), "expected reset cap diagnostic: {out:?}");
    let expected = (total_iterations + 9).to_string();
    let price = session.get(id).expect("doc exists").form.iter().find(|f| f.name == "price").expect("price field").value.clone();
    assert_eq!(price, [expected], "resets past the per-event cap must not revert later writes");
    assert!(session.take_js_output(id).errors.is_empty(), "run_javascript already surfaced the diagnostic");
}

#[test]
fn xfa_inactive_containers_skip_events_until_reactivated() {
    let template = pdfcraft_xfa::fixtures::scripted_template()
        .replace(r#"? "visible" : "hidden";"#, r#"? "visible" : "inactive";"#)
        .replace(
            r#"<subform name="details" layout="tb" presence="hidden">"#,
            r#"<field name="hiddenControl" presence="hidden"><ui><textEdit/></ui>
               <calculate><script contentType="application/x-javascript">console.println("hidden calculation"); 1</script></calculate></field>
            <subform presence="inactive">
              <event activity="initialize"><script contentType="application/x-javascript">console.println("unnamed inactive initialize");</script></event>
              <subform><event activity="initialize"><script contentType="application/x-javascript">console.println("unnamed descendant initialize");</script></event></subform>
              <field name="inactiveChild"><ui><textEdit/></ui><calculate><script contentType="application/x-javascript">console.println("unnamed inactive calculation"); 1</script></calculate></field>
            </subform>
            <subform name="details" layout="tb" presence="inactive">
              <event activity="initialize"><script contentType="application/x-javascript">console.println("inactive container initialize");</script></event>"#,
        )
        .replace(
            r#"<value><text>Note</text></value></caption></field>"#,
            r#"<value><text>Note</text></value></caption>
              <event activity="initialize"><script contentType="application/x-javascript">console.println("inactive field initialize");</script></event>
              <calculate><script contentType="application/x-javascript">console.println("details calculation"); qty.rawValue * 2</script></calculate>
              <event activity="change"><script contentType="application/x-javascript">xfa.form.form.page1.details.presence = "inactive";</script></event>
              <event activity="change"><script contentType="application/x-javascript">console.println("late details change");</script></event>
              <event activity="exit"><script contentType="application/x-javascript">console.println("details exit");</script></event>
              <validate><script contentType="application/x-javascript">console.println("details validate"); false</script><message><text name="scriptTest">Inactive details must not validate</text></message></validate>
            </field>"#,
        );
    let mut s = crate::Session::new();
    let id = s.open("activity.pdf", None, Arc::new(pdfcraft_xfa::fixtures::shell(&template)), None).unwrap();
    let open = s.take_js_output(id);
    assert!(open.console.iter().any(|line| line.contains("hidden calculation")), "hidden fields still calculate: {open:?}");
    assert!(
        !open.console.iter().any(|line| line.contains("inactive") || line.contains("unnamed descendant") || line.contains("details calculation")),
        "{open:?}"
    );

    let doc = s.get(id).unwrap();
    let cos = &doc.editor.as_ref().unwrap().cos;
    let tpl = doc.xfa_template.as_deref().unwrap();
    let note_som = "form[0].page1[0].details[0].note[0]";
    assert!(!has_event(cos, tpl, note_som, "exit"), "inactive container hides note exit event");
    assert!(!has_event(cos, tpl, "form[0].page1[0].qty[0]", "click"), "active field without click returns false");

    s.apply(id, crate::Edit::SetFieldValue { name: "more".into(), value: pdfcraft_forms::FieldValue::Check(true) }).unwrap();
    let activated = s.take_js_output(id);
    assert!(activated.console.iter().any(|line| line.contains("details calculation")), "{activated:?}");
    let doc_active = s.get(id).unwrap();
    let cos_active = &doc_active.editor.as_ref().unwrap().cos;
    let tpl_active = doc_active.xfa_template.as_deref().unwrap();
    let note_field = doc_active.form.iter().find(|f| f.name == "note").unwrap().clone();
    assert_eq!(note_field.value, ["4"]);
    assert!(has_event(cos_active, tpl_active, note_som, "exit"), "reactivated container restores note exit event");
    assert_eq!(scripted_som(cos_active, tpl_active, &note_field, "exit").as_deref(), Some(note_som));

    // The first change handler makes its container inactive; later handlers and validation skip it.
    s.apply(id, crate::Edit::SetFieldValue { name: "note".into(), value: pdfcraft_forms::FieldValue::Text("manual".into()) }).unwrap();
    let deactivated = s.take_js_output(id);
    assert!(!deactivated.console.iter().any(|line| line.contains("details")), "{deactivated:?}");
    assert!(!deactivated.alerts.iter().any(|a| a.text.contains("Inactive details")), "{deactivated:?}");
    let doc = s.get(id).unwrap();
    assert!(!doc.form.iter().any(|f| f.name == "note"));
    let cos_after = &doc.editor.as_ref().unwrap().cos;
    let tpl_after = doc.xfa_template.as_deref().unwrap();
    assert!(!has_event(cos_after, tpl_after, note_som, "exit"));
    assert_eq!(scripted_som(cos_after, tpl_after, &note_field, "exit"), None);
    let data = pdfcraft_xfa::data_of(cos_after).unwrap();
    assert_eq!(data.text_at(&pdfcraft_xfa::som_to_path(note_som)), Some("manual"));
}

#[test]
fn has_active_node_enforces_depth_limit() {
    let build = |depth: usize| {
        let mut node = FormNode { name: "leaf".into(), som: "leaf".into(), presence: "visible".into(), ..Default::default() };
        for i in 0..depth {
            node = FormNode { name: format!("n{i}"), som: format!("n{i}"), presence: "visible".into(), children: vec![node], ..Default::default() };
        }
        node
    };
    assert!(has_active_node(&build(64), "leaf", 0));
    assert!(!has_active_node(&build(65), "leaf", 0));
}

/// What the FormCalc `script` calculates in a form whose root subform and page area have the
/// attributes `root` and `page_area`, with `body` in the form and an `amount` of 99 on the page area.
fn calculated(root: &str, page_area: &str, body: &str, script: &str) -> String {
    let page_amount = amount_field(99);
    let template = format!(
        r#"<xdp:xdp xmlns:xdp="http://ns.adobe.com/xdp/"><template xmlns="http://www.xfa.org/schema/xfa-template/3.3/"><subform {root} layout="tb"><pageSet><pageArea {page_area}><contentArea x="0.5in" y="0.5in" w="7.5in" h="10in"/><medium short="8.5in" long="11in"/>{page_amount}</pageArea></pageSet>{body}<field name="total" w="1in" h="0.3in"><ui><numericEdit/></ui><calculate><script>{script}</script></calculate></field></subform></template></xdp:xdp>"#
    );
    let mut s = crate::Session::new();
    let id = s.open("totals.pdf", None, Arc::new(pdfcraft_xfa::fixtures::shell(&template)), None).unwrap();
    assert!(s.take_js_output(id).is_empty());
    s.get(id).unwrap().form.iter().find(|f| f.name == "total").unwrap().value.concat()
}

fn amount_field(value: u32) -> String {
    format!(r#"<field name="amount" w="1in" h="0.3in"><ui><numericEdit/></ui><value><integer>{value}</integer></value></field>"#)
}

/// `open` and `close` around an `amount` of 10, of 20 and of 30.
fn amounts(open: &str, close: &str) -> String {
    [10, 20, 30].map(|value| format!("{open}{}{close}", amount_field(value))).concat()
}

/// `..name[*]` in FormCalc sees through the containers a template leaves nameless and its areas,
/// but not named rows.
#[test]
fn formcalc_totals_add_nameless_rows_areas_and_subform_sets() {
    let nameless = amounts(r#"<subform layout="tb">"#, "</subform>");
    let cases = [
        ("a set of nameless rows", format!("<subformSet>{nameless}</subformSet>"), "60"),
        ("nameless rows", nameless, "60"),
        ("nameless areas", amounts("<area>", "</area>"), "60"),
        ("named areas", amounts(r#"<area name="box">"#, "</area>"), "60"),
        ("named rows", amounts(r#"<subform name="row" layout="tb">"#, "</subform>"), "10"),
    ];
    for (what, body, expected) in cases {
        assert_eq!(calculated(r#"name="form""#, r#"name="front""#, &body, "Sum($form..amount[*])"), expected, "{what}");
    }
}

/// Whatever the form and its page area are called, the page area's fields are not in the total.
#[test]
fn formcalc_totals_leave_out_page_area_fields() {
    for (root, page_area) in [(r#"name="form""#, ""), (r#"name="form""#, r#"name="form""#), ("", r#"name="front""#), ("", "")] {
        for (open, close) in [(r#"<subform layout="tb">"#, "</subform>"), (r#"<area name="box">"#, "</area>")] {
            let total = calculated(root, page_area, &amounts(open, close), "Sum($form..amount[*])");
            assert_eq!(total, "60", "form {root:?}, page area {page_area:?}, rows in {open}");
        }
    }
}

#[test]
fn formcalc_sees_through_nameless_exclusion_groups_only() {
    let script = "Concat(Exists($form..amount[0]), Exists($form..amount[2]), Exists($form..amount[3]))";
    for (open, expected) in [("<exclGroup>", "110"), (r#"<exclGroup name="">"#, "110"), (r#"<exclGroup name="group">"#, "100")] {
        assert_eq!(calculated(r#"name="form""#, r#"name="front""#, &amounts(open, "</exclGroup>"), script), expected, "{open}");
    }
}
