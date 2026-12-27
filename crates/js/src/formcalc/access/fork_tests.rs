//! The fork's tests of FormCalc accessors.

use std::sync::Arc;

use super::*;
use crate::Limits;
use crate::fork_test_support::{field, form1, row};
use crate::formcalc::fork_test_support::interp;
use crate::formcalc::run_formcalc;
use crate::xfa::{XHost, XfaDoc, XfaEvent, XfaNode};

fn sample_form() -> XfaNode {
    let at = |idx: usize, a: &str, b: &str| {
        let som = format!("form1[0].row[{idx}]");
        row(
            "row",
            som.clone(),
            idx,
            (1, 5),
            vec![field("item", &format!("{som}.item[0]"), a, true), field("item", &format!("{som}.item[1]"), b, true)],
        )
    };
    form1(vec![at(0, "10", "20"), at(1, "30", "40"), field("empty", "form1[0].empty[0]", "", false), field("flag", "form1[0].flag[0]", "1", true)])
}

fn eval_on(root: &XfaNode, target: &str, script: &str) -> crate::xfa::XfaOutcome {
    let event = XfaEvent { activity: "calculate".into(), target: target.into(), new_text: "new".into(), prev_text: "old".into() };
    let doc = XfaDoc { file_name: "inv.pdf".into(), page: 1, page_count: 4, highlight: false };
    run_formcalc(script, &event, &doc, root, Limits::default())
}

#[test]
fn accessors_cover_special_objects_members_indexing_and_coercions() {
    let root = sample_form();
    let ok = |target: &str, script: &str| {
        let out = eval_on(&root, target, script);
        assert_eq!(out.error, None, "{script} -> {:?}", out.error);
        out.result.unwrap_or_default()
    };

    // Coercions via Concat, truthy, is_null, ident ($template/$xfa, _row)
    assert_eq!(
        ok("form1[0].flag[0]", r#"Concat($host, "|", $layout, "|", $event, "|", $template, "|", $xfa, "|", _row, "|", $.border)"#),
        "host|layout|event|xfa|xfa|instanceManager|"
    );
    assert_eq!(ok("form1[0].flag[0]", "if (null) then 1 elseif ($) then 2 else 3 endif"), "2");
    assert_eq!(ok("form1[0].empty[0]", "HasValue($)"), "0");
    assert_eq!(ok("form1[0].flag[0]", "HasValue(row[*].missing)"), "0");
    assert_eq!(
        ok(
            "form1[0].flag[0]",
            r#"Concat($host.currentPage, "|", $host.name, "|", $host.appType, "|", $host.version, "|", $host.variation, "|", $host.language, "|", $host.platform, "|", $host.title, "|", $host.calculationsEnabled, "|", $host.validationsEnabled, "|", $host.unknown)"#
        ),
        format!("1|Acrobat|Exchange-Pro|11|Full|en|{}|inv.pdf|1|1|", crate::platform())
    );
    assert_eq!(
        ok(
            "form1[0].flag[0]",
            r#"Concat($layout.ready, "|", $event.newText, "|", $event.fullText, "|", $event.prevText, "|", $event.change, "|", $event.target.name, "|", $event.selStart, "|", $event.unknown)"#
        ),
        "|new|new|old||flag|0|"
    );
    assert_eq!(
        ok("form1[0].flag[0]", r#"Concat(xfa.record.name, "|", xfa.host.name, "|", xfa.event.name, "|", xfa.unknown)"#),
        "form1|Acrobat|calculate|"
    );
    assert_eq!(ok("form1[0].flag[0]", r#"Concat(_row.min, "|", _row.max, "|", _row.className, "|", _row.unknown)"#), "1|5|instanceManager|");

    // Node members (with parent and on synthetic root $form without parent)
    assert_eq!(
        ok(
            "form1[0].flag[0]",
            r#"Concat($.somExpression, "|", $.className, "|", $.index, "|", $.instanceIndex, "|", $.isNull, "|", $.mandatory, "|", $.missing)"#
        ),
        "form1[0].flag[0]|field|0|0|0|disabled|"
    );
    assert_eq!(ok("form1[0].row[0]", r#"Concat($.nodes.name, "|", Count($.all), "|", $.instanceManager.count)"#), "item|2|2");
    assert_eq!(ok("form1[0].flag[0]", r#"Concat($form.all.name, "|", HasValue($form.instanceManager))"#), "form|0");

    // List member returning nested lists (row[*].item) and nulls (row[*].missing)
    assert_eq!(ok("form1[0].flag[0]", "Sum(row[*].item)"), "100");
    assert_eq!(ok("form1[0].flag[0]", "HasValue(row[*].missing)"), "0");

    // Negative Abs index, all_of on local var / $ / Member fallback
    assert_eq!(ok("form1[0].flag[0]", "var neg = -1\nHasValue(row[neg])"), "0");
    assert_eq!(ok("form1[0].flag[0]", "var r = row\nCount(r[*])"), "0");
    assert_eq!(ok("form1[0].flag[0]", "Count($[0])"), "1");
    assert_eq!(ok("form1[0].row[0]", "Count($.all[*])"), "2");

    // Error paths: unknown _im, root _im, member on primitive
    assert!(eval_on(&root, "form1[0].flag[0]", "_nope").error.is_some_and(|e| e.contains("unknown instance manager")));
    assert!(eval_on(&root, "form1[0].flag[0]", "(1).foo").error.is_some_and(|e| e.contains("has no property")));
    assert!(eval_on(&root, "form1[0].flag[0]", "\"abc\".foo").error.is_some_and(|e| e.contains("has no property")));
}

#[test]
fn direct_interp_access_covers_coercion_and_limit_guards() {
    let root = Arc::new(sample_form());
    let mut host = XHost::new(root, false, "form1[0].flag[0]", &XfaDoc::default());
    let mut interp = interp(&mut host);
    let flag = interp.h.current;
    assert_eq!(interp.to_num(&Val::Node(flag)), 1.0);
    assert_eq!(interp.to_num(&Val::List(vec![Val::Node(flag)])), 1.0);
    assert_eq!(interp.to_num(&Val::Host), 0.0);
    assert_eq!(interp.to_str(&Val::Node(flag)), "1");
    assert!(interp.is_null(&Val::List(vec![])));
    assert_eq!(interp.nodes_of(&Val::List(vec![Val::Node(flag)])), vec![flag]);

    // `this` at synthetic root 0 hits all_of parent-None arm (L415) and `_this` hits parent-None error (L209).
    interp.h.current = 0;
    assert_eq!(interp.all_of(&Expr::Ident("this".into())), Ok(vec![0]));
    assert!(interp.ident("_this").is_err());

    // `declare` when scopes is empty does not panic (L182).
    interp.scopes.clear();
    interp.declare("orphan", Val::Num(1.0));

    // `gather` and `list_push` past MAX_LIST.
    let mut out_nodes = Vec::new();
    let mut seen = HashSet::new();
    assert_eq!(interp.gather(&mut out_nodes, &mut seen, 0..=MAX_LIST), Err(LIST_TOO_LONG.into()));

    interp.steps = 0;
    let mut out_vals: Vec<Val> = (0..MAX_LIST).map(|n| Val::Num(n as f64)).collect();
    let mut seen_vals = HashSet::new();
    assert_eq!(interp.list_push(&mut out_vals, &mut seen_vals, Val::Num(0.0)), Err(LIST_TOO_LONG.into()));
}

#[test]
fn an_empty_field_reads_as_null_in_arithmetic() {
    let root = sample_form();
    // Negating null stays null; negating a field with a value negates the value.
    assert_eq!(eval_on(&root, "form1[0].empty[0]", "HasValue(-$)").result.as_deref(), Some("0"));
    assert_eq!(eval_on(&root, "form1[0].flag[0]", "-$").result.as_deref(), Some("-1"));
}

#[test]
fn list_scalar_coercions_use_first_non_null_value() {
    let root = Arc::new(form1(vec![
        field("empty0", "form1[0].empty0[0]", "", true),
        field("empty1", "form1[0].empty1[0]", "", true),
        field("seven", "form1[0].seven[0]", "7", true),
        field("text", "form1[0].text[0]", "ok", false),
    ]));
    let mut host = XHost::new(root, false, "form1[0].seven[0]", &XfaDoc::default());
    let find = |h: &XHost, name: &str| h.nodes.iter().position(|n| &*n.name == name).unwrap();
    let (empty0, empty1, seven, text) = (find(&host, "empty0"), find(&host, "empty1"), find(&host, "seven"), find(&host, "text"));
    let interp = interp(&mut host);

    // Empty and all-null lists (raw values and empty nodes) coerce as null.
    for list in [Val::List(vec![]), Val::List(vec![Val::Null, Val::Null]), Val::List(vec![Val::Node(empty0), Val::Node(empty1)])] {
        assert!(interp.is_null(&list), "{list:?}");
        assert_eq!(interp.to_num(&list), 0.0, "{list:?}");
        assert_eq!(interp.to_str(&list), "", "{list:?}");
        assert!(!interp.truthy(&list), "{list:?}");
    }

    // Leading-null lists skip leading nulls and coerce the first non-null item.
    for list in [Val::List(vec![Val::Null, Val::Num(7.0)]), Val::List(vec![Val::Node(empty0), Val::Node(seven)])] {
        assert!(!interp.is_null(&list), "{list:?}");
        assert_eq!(interp.to_num(&list), 7.0, "{list:?}");
        assert_eq!(interp.to_str(&list), "7", "{list:?}");
        assert!(interp.truthy(&list), "{list:?}");
    }
    for list in [Val::List(vec![Val::Null, Val::Str("ok".into())]), Val::List(vec![Val::Node(empty0), Val::Node(text)])] {
        assert!(!interp.is_null(&list), "{list:?}");
        assert_eq!(interp.to_num(&list), 0.0, "{list:?}");
        assert_eq!(interp.to_str(&list), "ok", "{list:?}");
        assert!(!interp.truthy(&list), "{list:?}");
    }

    // Multiple non-null items: the first non-null element wins, not the last.
    let multi_num = Val::List(vec![Val::Num(3.0), Val::Num(9.0)]);
    assert!(!interp.is_null(&multi_num));
    assert_eq!(interp.to_num(&multi_num), 3.0);
    assert_eq!(interp.to_str(&multi_num), "3");
    assert!(interp.truthy(&multi_num));

    let zero_first = Val::List(vec![Val::Null, Val::Num(0.0), Val::Num(9.0)]);
    assert!(!interp.is_null(&zero_first));
    assert_eq!(interp.to_num(&zero_first), 0.0);
    assert_eq!(interp.to_str(&zero_first), "0");
    assert!(!interp.truthy(&zero_first));

    let multi_str = Val::List(vec![Val::Str("ok".into()), Val::Str("later".into())]);
    assert_eq!(interp.to_str(&multi_str), "ok");
}

#[test]
fn list_scalar_coercions_stay_consistent_across_operators_and_builtins() {
    let make_row = |idx: usize, empty_v: &str, num_v: &str, text_v: &str, multi_v: &str, zero_v: &str| {
        let som = format!("form1[0].row[{idx}]");
        row(
            "row",
            som.clone(),
            idx,
            (1, 5),
            vec![
                field("all_empty", &format!("{som}.all_empty[0]"), empty_v, true),
                field("num", &format!("{som}.num[0]"), num_v, true),
                field("text", &format!("{som}.text[0]"), text_v, false),
                field("multi", &format!("{som}.multi[0]"), multi_v, true),
                field("zero_first", &format!("{som}.zero_first[0]"), zero_v, true),
            ],
        )
    };
    let root = form1(vec![make_row(0, "", "", "", "3", "0"), make_row(1, "", "7", "ok", "9", "9"), field("flag", "form1[0].flag[0]", "1", true)]);
    let ok = |script: &str| {
        let out = eval_on(&root, "form1[0].flag[0]", script);
        assert_eq!(out.error, None, "{script} -> {:?}", out.error);
        out.result.unwrap_or_default()
    };

    // Empty list and all-null node list behave as null across all scalar operators and builtins.
    for expr in [r#"xfa.resolveNodes("$form..missing[*]")"#, "row[*].all_empty"] {
        assert_eq!(ok(&format!("HasValue({expr})")), "0", "{expr}");
        assert_eq!(ok(&format!("(-{expr}) == null")), "1", "{expr}");
        assert_eq!(ok(&format!("({expr} + null) == null")), "1", "{expr}");
        assert_eq!(ok(&format!("{expr} + 1")), "1", "{expr}");
        assert_eq!(ok(&format!("Concat({expr}) == null")), "1", "{expr}");
        assert_eq!(ok(&format!("Len({expr}) == null")), "1", "{expr}");
        assert_eq!(ok(&format!("Str({expr}, 3, 0) == null")), "1", "{expr}");
        assert_eq!(ok(&format!("if ({expr}) then 1 else 0 endif")), "0", "{expr}");
    }

    // Leading-null numeric list `[empty, "7"]`.
    assert_eq!(ok("HasValue(row[*].num)"), "1");
    assert_eq!(ok("-row[*].num"), "-7");
    assert_eq!(ok("row[*].num + 1"), "8");
    assert_eq!(ok("row[*].num + null"), "7");
    assert_eq!(ok(r#"Concat(row[*].num, "!")"#), "7!");
    assert_eq!(ok("Len(row[*].num)"), "1");
    assert_eq!(ok("Str(row[*].num, 3, 0)"), "  7");
    assert_eq!(ok("if (row[*].num) then 1 else 0 endif"), "1");

    // Leading-null string list `[empty, "ok"]`.
    assert_eq!(ok("HasValue(row[*].text)"), "1");
    assert_eq!(ok(r#"Concat(row[*].text, "!")"#), "ok!");
    assert_eq!(ok("Len(row[*].text)"), "2");
    assert_eq!(ok("if (row[*].text) then 1 else 0 endif"), "0");

    // Multi-non-null lists `["3", "9"]` and `["0", "9"]`: first non-null wins.
    assert_eq!(ok("HasValue(row[*].multi)"), "1");
    assert_eq!(ok("-row[*].multi"), "-3");
    assert_eq!(ok("row[*].multi + 1"), "4");
    assert_eq!(ok(r#"Concat(row[*].multi, "!")"#), "3!");
    assert_eq!(ok("Len(row[*].multi)"), "1");
    assert_eq!(ok("Str(row[*].multi, 3, 0)"), "  3");
    assert_eq!(ok("if (row[*].zero_first) then 1 else 0 endif"), "0");
}

#[test]
fn list_comparisons_and_has_value_use_the_first_non_null_scalar() {
    let root = form1(vec![
        field("text", "form1[0].text[0]", "", false),
        field("text", "form1[0].text[1]", "ok", false),
        field("blank", "form1[0].blank[0]", "  ", false),
        field("blank", "form1[0].blank[1]", "second", false),
        field("empty", "form1[0].empty[0]", "", false),
        field("empty", "form1[0].empty[1]", "", false),
        field("flag", "form1[0].flag[0]", "1", true),
    ]);
    for (script, expected) in [
        ("empty[*] == null", "1"),
        ("0 == empty[*]", "0"),
        (r#"text[*] == "other""#, "0"),
        (r#""no" < text[*]"#, "1"),
        ("text[*] <> blank[*]", "1"),
        ("HasValue(blank[*])", "0"),
    ] {
        let out = eval_on(&root, "form1[0].flag[0]", script);
        assert_eq!(out.error, None, "{script}");
        assert_eq!(out.result.as_deref(), Some(expected), "{script}");
    }
}
