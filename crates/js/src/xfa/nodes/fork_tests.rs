//! The fork's tests of XFA node objects.

use std::sync::Arc;

use super::*;
use crate::Limits;
use crate::fork_test_support::{container, field, form1};
use crate::formcalc::run_formcalc;
use crate::xfa::{XfaDoc, XfaEffect, XfaEvent, XfaKind, XfaNode, XfaProp, XfaProps, run_xfa};

fn sample_form() -> XfaNode {
    let row0 = XfaNode {
        name: "row".into(),
        som: "form1[0].row[0]".into(),
        kind: Some(XfaKind::Subform),
        repeatable: true,
        index: 0,
        children: vec![XfaNode {
            name: "border".into(),
            som: "form1[0].row[0].border[0]".into(),
            kind: Some(XfaKind::Field),
            value: "childBorder".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let row1 = XfaNode {
        name: "row".into(),
        som: "form1[0].row[1]".into(),
        kind: Some(XfaKind::Subform),
        repeatable: true,
        index: 1,
        props: Arc::new(XfaProps { attrs: vec![], elements: vec![XfaProp { tag: "border".into(), ..Default::default() }] }),
        ..Default::default()
    };
    let field = XfaNode {
        name: "f".into(),
        som: "form1[0].f[0]".into(),
        kind: Some(XfaKind::Field),
        value: String::new(),
        presence: "visible".into(),
        access: "open".into(),
        ..Default::default()
    };
    XfaNode { name: "form1".into(), som: "form1[0]".into(), kind: Some(XfaKind::Subform), children: vec![row0, row1, field], ..Default::default() }
}

#[test]
fn xfa_nodes_cover_sink_has_members_setters_noop_and_shadowed_resolve() {
    let root = sample_form();
    let event = XfaEvent { activity: "click".into(), target: "form1[0].f[0]".into(), ..Default::default() };
    let out = run_xfa(
        "var sk = this.h; sk.nested = 1; var skVal = sk.value; var skSym = sk[Symbol.toStringTag]; var skDeep = sk.a.b.toString; \
         var hasRaw = 'rawValue' in this; \
         var selfRes = this.resolveNode('').name; \
         var emptyStep = this.resolveNode('..[0]'); \
         var par = this.resolveNode('parent').name; \
         var rootPar = xfa.form.parent; \
         var allLen = this.all.length; var rootAll = xfa.form.all.length; \
         var rootIm = xfa.form.instanceManager; \
         this.remerge(); this.execEvent('click'); \
         var len = this.length; var undef = this.noSuchMember; \
         this[Symbol('k')] = 'v'; this.access = 'bogus'; this.unknownWrite = 'ignored'; \
         var shadowed = this.parent.resolveNode('row[*].border').rawValue; \
         [skVal, String(skSym), skDeep, hasRaw, selfRes, String(emptyStep), par, String(rootPar), this.isNull, allLen, rootAll, String(rootIm), String(len), String(undef), shadowed].join('|')",
        &event,
        &XfaDoc::default(),
        &root,
        Limits::default(),
    );
    assert_eq!(out.error, None, "{:?}", out.error);
    assert_eq!(out.result.as_deref(), Some("|undefined||true|f|null|form1|null|true|1|1|undefined|undefined|undefined|childBorder"));
    assert!(out.effects.contains(&XfaEffect::Relayout));
}

#[test]
fn direct_node_index_and_descendants_cover_error_and_gone_paths() {
    let mut ctx = Context::default();
    let bad = ObjectInitializer::new(&mut ctx).property(JsString::from(IDX), JsValue::from(-1.0), Attribute::READONLY).build();
    assert!(node_index(&bad.into(), &mut ctx).is_err());

    let mut h = XHost::new(Arc::new(sample_form()), false, "form1[0]", &XfaDoc::default());
    assert!(descendant_instances(&h, 0, "f", MAX_DEPTH + 1).is_empty());
    assert!(descendant_instances(&h, usize::MAX, "f", 0).is_empty());
    if let Some(last) = h.nodes.last_mut() {
        last.gone = true;
    }
    assert!(descendant_instances(&h, 0, "f", 0).is_empty());
    // A gone ancestor container must not be descended through to a live child (`!node.gone`).
    let row0 = h.nodes.iter().position(|n| &*n.name == "row" && n.index == 0).unwrap();
    assert!(!descendant_instances(&h, 0, "border", 0).is_empty());
    h.nodes[row0].gone = true;
    assert!(descendant_instances(&h, 0, "border", 0).is_empty());
    // Leading period starts unescaped (`let mut backslash = false`).
    assert_eq!(som_segments(".border", false).collect::<Vec<_>>(), vec!["", "border"]);

    // Exact recursion-depth boundary from depth 0: kills both `> -> >=` and `+ -> *` in
    // `descendant_instances`. `depth_to_parent` places the leaf's parent at that exact depth.
    let make_chain = |depth_to_parent: usize| {
        let mut h = XHost::new(Arc::new(XfaNode::default()), false, "", &XfaDoc::default());
        let proto = h.nodes[0].clone();
        h.nodes.clear();
        for i in 0..=depth_to_parent {
            h.nodes.push(HNode { name: format!("w{i}").into(), parent: i.checked_sub(1), children: Arc::from([i + 1]), ..proto.clone() });
        }
        h.nodes.push(HNode { name: "leaf".into(), parent: Some(depth_to_parent), children: Arc::from([]), ..proto });
        h
    };
    assert_eq!(descendant_instances(&make_chain(MAX_DEPTH), 0, "leaf", 0).len(), 1);
    assert!(descendant_instances(&make_chain(MAX_DEPTH + 1), 0, "leaf", 0).is_empty());
}

#[test]
fn som_descendant_indices_stay_with_the_first_matching_branch() {
    let field = |name: &str, som: &str, value: &str, index: usize| XfaNode {
        name: name.into(),
        som: som.into(),
        kind: Some(XfaKind::Field),
        value: value.into(),
        numeric: true,
        index,
        repeatable: true,
        ..Default::default()
    };
    let row = |idx: usize, amounts: Vec<XfaNode>| XfaNode {
        name: "row".into(),
        som: format!("form1[0].table[0].row[{idx}]"),
        kind: Some(XfaKind::Subform),
        index: idx,
        repeatable: true,
        children: amounts,
        ..Default::default()
    };
    let mut root = XfaNode {
        name: "form1".into(),
        som: "form1[0]".into(),
        kind: Some(XfaKind::Subform),
        children: vec![
            XfaNode {
                name: "table".into(),
                som: "form1[0].table[0]".into(),
                kind: Some(XfaKind::Subform),
                children: vec![
                    row(0, vec![field("amount", "form1[0].table[0].row[0].amount[0]", "10", 0)]),
                    row(1, vec![field("amount", "form1[0].table[0].row[1].amount[0]", "5", 0)]),
                ],
                ..Default::default()
            },
            field("total", "form1[0].total[0]", "", 0),
        ],
        ..Default::default()
    };
    let event = XfaEvent { activity: "calculate".into(), target: "form1[0].total[0]".into(), ..Default::default() };
    let run = |root: &XfaNode, js: &str, calc: &str, expected: &str| {
        let doc = XfaDoc::default();
        let a = run_xfa(js, &event, &doc, root, Limits::default());
        assert_eq!(a.error, None, "{a:?}");
        assert_eq!(a.result.as_deref(), Some(expected), "{js}");
        let b = run_formcalc(calc, &event, &doc, root, Limits::default());
        assert_eq!(b.error, None, "{b:?}");
        assert_eq!(b.result.as_deref(), Some(expected), "{calc}");
    };
    run(
        &root,
        r#"[xfa.resolveNode('$form..amount').rawValue, Number(xfa.resolveNode('$form..amount[1]') === null), xfa.resolveNodes('$form..amount[*]').length].join('|')"#,
        r#"Concat(xfa.resolveNode("$form..amount").rawValue, "|", not Exists(xfa.resolveNode("$form..amount[1]")), "|", Count(xfa.resolveNodes("$form..amount[*]")))"#,
        "10|1|1",
    );

    root.children[0].children[0].children.push(field("amount", "form1[0].table[0].row[0].amount[1]", "11", 1));
    run(
        &root,
        r#"var l = xfa.resolveNodes('$form..amount[*]'); [xfa.resolveNode('$form..amount[1]').rawValue, Number(xfa.resolveNode('$form..amount[2]') === null), l.length, l.item(0).rawValue + l.item(1).rawValue].join('|')"#,
        r#"Concat(xfa.resolveNode("$form..amount[1]").rawValue, "|", not Exists(xfa.resolveNode("$form..amount[2]")), "|", Count(xfa.resolveNodes("$form..amount[*]")), "|", Sum(xfa.resolveNodes("$form..amount[*]")))"#,
        "11|1|2|21",
    );
    let result = run_xfa(
        "xfa.resolveNode('$form..amount[1].border').className + '|' + (xfa.resolveNode('$form..amount[2].border') === null)",
        &event,
        &XfaDoc::default(),
        &root,
        Limits::default(),
    );
    assert_eq!(result.error, None, "{result:?}");
    assert_eq!(result.result.as_deref(), Some("border|true"));
}

#[test]
fn both_ready_events_expose_the_same_script_visible_name() {
    let doc = XfaDoc { page_count: 3, ..Default::default() };
    let root = sample_form();
    for (activity, name) in [("ready", "ready"), ("layoutReady", "ready"), ("docReady", "docReady")] {
        let event = XfaEvent { activity: activity.into(), target: "form1[0].f[0]".into(), ..Default::default() };
        let js = run_xfa("xfa.event.name + '|' + event.name + '|' + xfa.event.target.name", &event, &doc, &root, Limits::default());
        assert_eq!(js.error, None, "{activity}: {js:?}");
        assert_eq!(js.result.as_deref(), Some(format!("{name}|{name}|f").as_str()));
        let fc = run_formcalc(r#"Concat($event.name, "|", xfa.event.name)"#, &event, &doc, &root, Limits::default());
        assert_eq!(fc.error, None, "{activity}: {fc:?}");
        assert_eq!(fc.result.as_deref(), Some(format!("{name}|{name}").as_str()));
    }
}

#[test]
fn a_node_converts_to_its_value() {
    let root = crate::fork_test_support::form1(vec![crate::fork_test_support::field("g", "form1[0].g[0]", "abc", false)]);
    let event = XfaEvent { activity: "click".into(), target: "form1[0].g[0]".into(), ..Default::default() };
    let out = run_xfa("[this.toString(), this.valueOf(), this + '!'].join('|')", &event, &XfaDoc::default(), &root, Limits::default());
    assert_eq!((out.error, out.result.as_deref()), (None, Some("abc|abc|abc!")));
}

fn amount(value: &str) -> XfaNode {
    field("amount", "form1[0].amount[0]", value, true)
}

/// 3 containers called `name`, holding an `amount` of 10, 20 and 30.
fn amounts_in(name: &str, kind: XfaKind) -> Vec<XfaNode> {
    ["10", "20", "30"].map(|value| container(name, kind, vec![amount(value)])).into()
}

/// XFA 3.3 p. 95: a nameless container's children, and any area's, count as its parent's.
#[test]
fn descendant_lookup_sees_through_nameless_containers_and_areas() {
    let nameless = |children| container("#subform", XfaKind::Subform, children);
    let area = |children| container("#area", XfaKind::Area, children);
    let named = |children| container("row", XfaKind::Subform, children);
    // The engine gives a page area no attributes and names a nameless exclusion group `group`.
    let with_attrs = |attrs, node| XfaNode { props: Arc::new(XfaProps { attrs, elements: vec![] }), ..node };
    let before_page_area = |name| {
        let page_area = with_attrs(vec![], container(name, XfaKind::Area, vec![amount("99")]));
        vec![amount("10"), area(vec![amount("20")]), page_area]
    };
    let nameless_groups = |attrs: Vec<(String, String)>| {
        let groups = amounts_in("group", XfaKind::ExclGroup).into_iter();
        groups.map(|group| with_attrs(attrs.clone(), group)).collect::<Vec<_>>()
    };
    let cases = [
        ("a named page area last", before_page_area("front"), "10,20"),
        ("a nameless page area last", before_page_area("#pageArea"), "10,20"),
        ("a page area named as the form last", before_page_area("form1"), "10,20"),
        ("nameless exclusion groups", nameless_groups(vec![]), "10,20,30"),
        ("exclusion groups with an empty name", nameless_groups(vec![("name".into(), String::new())]), "10,20,30"),
        ("exclusion groups named `group`", amounts_in("group", XfaKind::ExclGroup), "10"),
        ("nameless rows", amounts_in("#subform", XfaKind::Subform), "10,20,30"),
        ("areas", amounts_in("#area", XfaKind::Area), "10,20,30"),
        ("named areas", amounts_in("box", XfaKind::Area), "10,20,30"),
        ("a set of nameless rows", vec![nameless(amounts_in("#subform", XfaKind::Subform))], "10,20,30"),
        ("mixed nesting", vec![nameless(vec![area(vec![nameless(vec![amount("10")])])]), area(vec![amount("20")]), amount("30")], "10,20,30"),
        ("named rows", amounts_in("row", XfaKind::Subform), "10"),
        ("a set of named rows", vec![nameless(amounts_in("row", XfaKind::Subform))], "10"),
        ("a named row between", vec![nameless(vec![amount("10")]), named(vec![amount("99")]), nameless(vec![amount("20")])], "10,20"),
        ("an empty named row first", vec![named(vec![]), nameless(vec![amount("10")]), nameless(vec![amount("20")])], "10,20"),
        ("a named row in a nameless one", vec![nameless(vec![named(vec![amount("10")])]), nameless(vec![amount("20")]), amount("30")], "10"),
    ];
    for (what, children, expected) in cases {
        let root = form1(vec![container("table", XfaKind::Subform, children), field("total", "form1[0].total[0]", "", true)]);
        let event = XfaEvent { activity: "calculate".into(), target: "form1[0].total[0]".into(), ..Default::default() };
        for from in ["xfa.resolveNodes('$form..amount[*]')", "this.parent.resolveNodes('..amount[*]')"] {
            let js = format!("var l = {from}, v = []; for (var i = 0; i < l.length; i++) v.push(l.item(i).rawValue); v.join(',')");
            let out = run_xfa(&js, &event, &XfaDoc::default(), &root, Limits::default());
            assert_eq!((out.error, out.result.as_deref()), (None, Some(expected)), "{what}: {from}");
        }
    }
}

/// XFA 3.3 p. 96: `#class` counts true siblings of that class, transparent or not.
#[test]
fn descendant_lookup_by_class_does_not_see_through_containers() {
    let nameless = |value| container("#subform", XfaKind::Subform, vec![amount(value)]);
    let area = |children| container("#area", XfaKind::Area, children);
    let cases = [
        ("an area first", vec![area(vec![nameless("10")]), nameless("20"), nameless("30")], "10"),
        ("an area last", vec![nameless("10"), nameless("20"), area(vec![nameless("30")])], "10,20"),
    ];
    for (what, children, expected) in cases {
        let root = form1(vec![container("table", XfaKind::Subform, children), field("total", "form1[0].total[0]", "", true)]);
        let event = XfaEvent { activity: "calculate".into(), target: "form1[0].total[0]".into(), ..Default::default() };
        let js = "var l = xfa.resolveNodes('$form..#subform[*]'), v = []; \
                  for (var i = 0; i < l.length; i++) v.push(l.item(i).amount.rawValue); v.join(',')";
        let out = run_xfa(js, &event, &XfaDoc::default(), &root, Limits::default());
        assert_eq!((out.error, out.result.as_deref()), (None, Some(expected)), "{what}");
    }
}

#[test]
fn descendant_lookup_skips_a_removed_nameless_row() {
    let root = Arc::new(form1(amounts_in("#subform", XfaKind::Subform)));
    for (removed, expected) in [(0, ["20", "30"]), (1, ["10", "30"]), (2, ["10", "20"])] {
        let mut h = XHost::new(Arc::clone(&root), false, "form1[0]", &XfaDoc::default());
        let row = h.nodes[1].children[removed];
        h.nodes[row].gone = true;
        let left: Vec<&str> = descendant_instances(&h, 0, "amount", 0).into_iter().map(|i| h.nodes[i].value.as_str()).collect();
        assert_eq!(left, expected, "row {removed} removed");
    }
}

#[test]
fn som_descendant_search_enforces_total_visit_budget() {
    let mut h = XHost::new(Arc::new(XfaNode::default()), false, "", &XfaDoc::default());
    let proto = h.nodes[0].clone();
    h.nodes.clear();
    let count = 10_000usize;
    let children: Arc<[usize]> = (1..=count).collect();
    h.nodes.push(HNode { name: "form".into(), parent: None, children, ..proto.clone() });
    for _ in 1..count {
        h.nodes.push(HNode { name: "pad".into(), parent: Some(0), children: Arc::from([]), ..proto.clone() });
    }
    h.nodes.push(HNode { name: "keep".into(), parent: Some(0), children: Arc::from([]), ..proto });

    // Exact per-call budget boundary: 0 visits finds nothing; `count - 1` stops before `keep`;
    // `count` visits `keep` and leaves budget 0.
    let mut budget = 0;
    assert!(descendant_instances_within(&h, 0, "keep", 0, &mut budget).is_empty());
    assert_eq!(budget, 0);
    let mut budget = count - 1;
    assert!(descendant_instances_within(&h, 0, "keep", 0, &mut budget).is_empty());
    assert_eq!(budget, 0);
    let mut budget = count;
    assert_eq!(descendant_instances_within(&h, 0, "keep", 0, &mut budget), vec![count]);
    assert_eq!(budget, 0);

    // Chained `..` steps in `resolve_som` share one MAX_SOM_VISITS budget:
    // 20 steps * 10,000 children == MAX_SOM_VISITS (200,000) succeeds; 21 steps exhausts it.
    let exact_steps = MAX_SOM_VISITS / count;
    let within = format!("{}..keep", "..keep.parent".repeat(exact_steps - 1));
    assert_eq!(resolve_som(&h, 0, &within), vec![count]);
    let over = format!("{}..keep", "..keep.parent".repeat(exact_steps));
    assert!(resolve_som(&h, 0, &over).is_empty());
}

#[test]
fn resolve_into_props_shares_descendant_visit_budget() {
    let build = |pad_rows: usize| {
        let mut h = XHost::new(Arc::new(XfaNode::default()), false, "", &XfaDoc::default());
        let proto = h.nodes[0].clone();
        h.nodes.clear();
        let pad_count = 10_000usize;
        // Node 0: form; node 1: row0 (field with real border property);
        // nodes 2..2+pad_rows: pad rows; node 2+pad_rows: tail row with border->edge;
        // then pad_rows border nodes, 1 tail border node, 1 tail edge node, pad_count pad nodes.
        let total_rows = pad_rows + 2;
        let row_ids: Arc<[usize]> = (1..=total_rows).collect();
        h.nodes.push(HNode { name: "form".into(), kind: XfaKind::Form, parent: None, children: row_ids, ..proto.clone() });
        h.nodes.push(HNode { name: "row".into(), kind: XfaKind::Field, parent: Some(0), children: Arc::from([]), ..proto.clone() });
        let first_border = 1 + total_rows;
        for i in 0..pad_rows {
            h.nodes.push(HNode {
                name: "row".into(),
                kind: XfaKind::Field,
                parent: Some(0),
                children: Arc::from([first_border + i]),
                ..proto.clone()
            });
        }
        let tail_border = first_border + pad_rows;
        h.nodes.push(HNode { name: "row".into(), kind: XfaKind::Field, parent: Some(0), children: Arc::from([tail_border]), ..proto.clone() });
        let tail_edge = tail_border + 1;
        let first_pad = tail_edge + 1;
        let pads: Arc<[usize]> = (first_pad..first_pad + pad_count).collect();
        for i in 0..pad_rows {
            h.nodes.push(HNode { name: "border".into(), kind: XfaKind::Subform, parent: Some(2 + i), children: Arc::clone(&pads), ..proto.clone() });
        }
        h.nodes.push(HNode {
            name: "border".into(),
            kind: XfaKind::Subform,
            parent: Some(total_rows),
            children: Arc::from([tail_edge]),
            ..proto.clone()
        });
        h.nodes.push(HNode { name: "edge".into(), kind: XfaKind::Field, parent: Some(tail_border), children: Arc::from([]), ..proto.clone() });
        for _ in 0..pad_count {
            h.nodes.push(HNode { name: "pad".into(), kind: XfaKind::Field, parent: None, children: Arc::from([]), ..proto.clone() });
        }
        (h, tail_edge)
    };

    // 19 pad rows (190,000 visits) leave room to find the tail row's shadowing `edge` node.
    let (h_ok, tail_edge_ok) = build(19);
    let found_ok = props::resolve_into_props(&h_ok, 0, "row[*].border..edge");
    assert!(found_ok.iter().any(|&(n, ref p)| n == 1 && !p.is_empty()), "{found_ok:?}");
    assert!(found_ok.iter().any(|&(n, ref p)| n == tail_edge_ok && p.is_empty()), "{found_ok:?}");

    // 20 pad rows (200,000 visits) exhaust the shared MAX_SOM_VISITS budget before the tail row.
    let (h_over, tail_edge_over) = build(20);
    let found_over = props::resolve_into_props(&h_over, 0, "row[*].border..edge");
    assert!(found_over.iter().any(|&(n, ref p)| n == 1 && !p.is_empty()), "{found_over:?}");
    assert!(!found_over.iter().any(|&(n, _)| n == tail_edge_over), "{found_over:?}");
}
