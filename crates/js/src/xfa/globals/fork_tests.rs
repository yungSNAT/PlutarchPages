//! The fork's tests of the XFA script globals.

use crate::Limits;
use crate::xfa::{XfaDoc, XfaEffect, XfaEvent, XfaKind, XfaNode, run_xfa};

#[test]
fn menu_items_relayout_response_and_layout_measures() {
    let root = XfaNode { name: "form1".into(), som: "form1[0]".into(), kind: Some(XfaKind::Subform), ..Default::default() };
    let event = XfaEvent { activity: "click".into(), target: "form1[0]".into(), ..Default::default() };
    let out = run_xfa(
        "app.execMenuItem('Print'); app.execMenuItem('NoSuchMenu'); \
         xfa.layout.relayout(); xfa.layout.relayoutPageArea(); xfa.remerge(); \
         [xfa.host.response('q'), app.response('q'), xfa.layout.h(this), xfa.layout.w(this), xfa.layout.x(this), xfa.layout.y(this), xfa.layout.pageSpan(this)].join('|')",
        &event,
        &XfaDoc::default(),
        &root,
        Limits::default(),
    );
    assert_eq!(out.error, None);
    // No one to answer a prompt, and no layout to measure.
    assert_eq!(out.result.as_deref(), Some("||0|0|0|0|0"));
    // An unknown menu item does nothing; Print prints once.
    assert_eq!(out.effects.iter().filter(|e| matches!(e, XfaEffect::Print)).count(), 1);
    assert_eq!(out.effects.iter().filter(|e| matches!(e, XfaEffect::Relayout)).count(), 3);
}

#[test]
fn set_focus_on_a_node_object_focuses_its_som() {
    let root = crate::fork_test_support::form1(vec![crate::fork_test_support::field("f", "form1[0].f[0]", "", false)]);
    let event = XfaEvent { activity: "click".into(), target: "form1[0].f[0]".into(), ..Default::default() };
    let out = run_xfa("xfa.host.setFocus(this);", &event, &XfaDoc::default(), &root, Limits::default());
    assert_eq!(out.error, None, "{:?}", out.error);
    assert!(out.effects.contains(&XfaEffect::SetFocus("form1[0].f[0]".into())), "{:?}", out.effects);
}

#[test]
fn xfa_export_data_object_notices_ignored_options_and_skips_proxy_traps() {
    let root = XfaNode { name: "form1".into(), som: "form1[0]".into(), kind: Some(XfaKind::Subform), ..Default::default() };
    let event = XfaEvent { activity: "click".into(), target: "form1[0]".into(), ..Default::default() };

    let noticed = run_xfa(
        "for (var i = 0; i < 1000; i++) console.println('l' + i); \
         event.target.exportDataObject({ cName: 'Guide.pdf', cDIPath: '/tmp/a.pdf', bAllowAuth: true, nLaunch: 2 });",
        &event,
        &XfaDoc::default(),
        &root,
        Limits::default(),
    );
    assert_eq!(noticed.error, None, "{:?}", noticed.error);
    assert!(noticed.notes.is_empty(), "{:?}", noticed.notes);
    assert_eq!(noticed.console.len(), crate::xfa::MAX_CONSOLE + 2);
    assert!(noticed.console.iter().any(|l| l.contains("cDIPath")), "{:?}", noticed.console);
    assert!(noticed.console.iter().any(|l| l.contains("bAllowAuth")), "{:?}", noticed.console);
    assert!(noticed.effects.contains(&XfaEffect::OpenAttachment { name: "Guide.pdf".into(), open: true }));

    let proxied = run_xfa(
        "event.target.exportDataObject(new Proxy({ cName: 'Guide.pdf' }, { has() { throw new Error('boom'); } }));",
        &event,
        &XfaDoc::default(),
        &root,
        Limits::default(),
    );
    assert_eq!(proxied.error, None, "{:?}", proxied.error);
    assert!(proxied.console.is_empty(), "{:?}", proxied.console);
    assert!(proxied.effects.contains(&XfaEffect::OpenAttachment { name: "Guide.pdf".into(), open: false }));
}
