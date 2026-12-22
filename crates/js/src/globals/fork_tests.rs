//! The fork's tests of the `app`, `util`, `console` and document globals.

use crate::{DocInfo, Event, FieldState, FieldType, Limits, Request, run, run_shared_calculations};
use std::sync::Arc;

fn page_doc() -> DocInfo {
    DocInfo {
        num_pages: 1,
        // Media, crop, bleed, trim and art.
        page_boxes: vec![[
            [0.0, 0.0, 612.0, 792.0],
            [10.0, 10.0, 600.0, 780.0],
            [2.0, 2.0, 610.0, 790.0],
            [5.0, 5.0, 605.0, 785.0],
            [20.0, 20.0, 590.0, 770.0],
        ]],
        page_rotations: vec![0],
        ..Default::default()
    }
}

#[test]
fn url_beep_console_zoom_page_boxes_and_simple_calculations() {
    let fields = vec![FieldState::new("blank", FieldType::Text, vec!["$ %".into()]), FieldState::new("eu", FieldType::Text, vec!["12,5".into()])];
    let out = run(
        "app.launchURL({ cURL: 'https://example.test' }); \
         app.beep(); \
         app.runtimeHighlight = false; \
         console.println('gone'); console.clear(); \
         this.zoom = 150; \
         var bleed = getPageBox('Bleed', 0).join(','); \
         var trim = getPageBox('Trim', 0).join(','); \
         var sum = AFSimple_Calculate('SUM', ['blank', 'eu']); \
         var unk = AFSimple_Calculate('UNKNOWN', ['eu']); \
         [this.zoom, bleed, trim, sum, unk].join('|')",
        &Event::doc("Console"),
        &page_doc(),
        &fields,
        &[],
        Limits::default(),
    );
    assert_eq!(out.error, None, "{:?}", out.error);
    // Boxes are [left, top, right, bottom] from the crop box's lower left; text with no number
    // counts as 0 and a decimal comma is read.
    assert_eq!(out.result.as_deref(), Some("150|-8,780,600,-8|-5,775,595,-5|12.5|0"));
    assert!(out.console.is_empty());
    for r in [Request::LaunchUrl("https://example.test".into()), Request::Beep, Request::Zoom(150.0)] {
        assert!(out.requests.contains(&r), "{r:?} in {:?}", out.requests);
    }
}

#[test]
fn bad_pages_boxes_and_zoom_are_errors() {
    let mut doc = page_doc();
    let go = |script: &str, doc: &DocInfo| run(script, &Event::doc("Console"), doc, &[], &[], Limits::default()).error;
    assert!(go("getPageBox('Crop', 'zero');", &doc).is_some_and(|e| e.contains("non-negative")));
    assert!(go("this.zoom = 0;", &doc).is_some_and(|e| e.contains("between 1 and 6400")));
    doc.page_boxes[0][1][0] = f64::INFINITY;
    assert!(go("getPageBox('Crop', 0);", &doc).is_some_and(|e| e.contains("non-finite")));
}

#[test]
fn calculate_now_stops_on_a_refused_script_and_respects_rc_false() {
    let fields = Arc::new(vec![FieldState::new("a", FieldType::Text, vec!["1".into()])]);
    let calc = |calculation: String| {
        run_shared_calculations(
            "calculateNow();",
            &Event::doc("Console"),
            &DocInfo::default(),
            Arc::clone(&fields),
            &[],
            &[(0, calculation)],
            Limits::default(),
        )
    };
    let refused = calc("(".repeat(100));
    assert!(refused.calculation_limit_exceeded && refused.error.is_some());

    let skipped = calc("event.value = '99'; event.rc = false;".into());
    assert_eq!(skipped.error, None);
    assert!(skipped.changed.is_empty());
}

#[test]
fn a_throwing_event_getter_does_not_leak_calculate_depth() {
    use boa_engine::{Context, JsValue, Source};
    let mut ctx = Context::default();
    ctx.insert_data(std::cell::RefCell::new(crate::fork_test_support::bare_host()));
    let defined = ctx.eval(Source::from_bytes("Object.defineProperty(globalThis, 'event', { get() { throw new Error('boom'); } });"));
    assert!(defined.is_ok());
    // Past the 8 nested calls calculateNow allows: a leaked depth would end in its recursion error.
    for _ in 0..10 {
        let err = super::calculate_now(&JsValue::undefined(), &[], &mut ctx).err().map(|e| e.to_string());
        assert!(err.as_deref().is_some_and(|e| e.contains("boom")), "{err:?}");
    }
    assert_eq!(super::host(&ctx).map(|h| h.borrow().calculate_depth).ok(), Some(0));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn interactive_alert_answers_are_checked_against_its_buttons() {
    use crate::fork_test_support::job;
    use crate::session::ScriptSession;
    let mut session = ScriptSession::default();
    assert_eq!(session.run(job("app.alert('q', 0, 1);"), &[Some("2".into())]).result.as_deref(), Some("2"));
    let invalid = session.run(job("app.alert('q', 0, 0);"), &[Some("9".into())]);
    assert!(invalid.error.as_deref().is_some_and(|e| e.contains("invalid alert response")), "{:?}", invalid.error);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_yes_no_cancel_alert_takes_no_as_its_answer() {
    let mut session = crate::session::ScriptSession::default();
    let out = session.run(crate::fork_test_support::job("app.alert('q', 0, 3);"), &[Some("3".into())]);
    assert_eq!((out.error, out.result.as_deref()), (None, Some("3")));
}

#[test]
fn a_decimal_comma_after_thousands_dots_is_read() {
    let fields = vec![FieldState::new("de", FieldType::Text, vec!["1.234,5".into()])];
    let out = run("AFSimple_Calculate('SUM', ['de']);", &Event::doc("Console"), &DocInfo::default(), &fields, &[], Limits::default());
    assert_eq!((out.error, out.result.as_deref()), (None, Some("1234.5")));
}

#[test]
fn a_calculation_may_not_open_another_document() {
    let fields = Arc::new(vec![FieldState::new("a", FieldType::Text, vec!["1".into()])]);
    let out = run_shared_calculations(
        "calculateNow();",
        &Event::doc("Console"),
        &DocInfo::default(),
        fields,
        &[],
        &[(0, "app.openDoc('other.pdf');".into())],
        Limits::default(),
    );
    assert_eq!(out.error, None, "{:?}", out.error);
    assert!(out.console.iter().any(|l| l.contains("other.pdf") && l.contains("may open another document")), "{:?}", out.console);
    assert!(!out.requests.iter().any(|r| matches!(r, Request::OpenDoc(_))), "{:?}", out.requests);
}

/// Alert replies are the button ids `app.alert` returns (1 OK, 2 Cancel, 3 No, 4 Yes), so OK on
/// a set without an OK button is not a reply it can give.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn ok_on_an_alert_without_an_ok_button_is_an_invalid_answer() {
    use crate::fork_test_support::job;
    use crate::session::ScriptSession;
    let mut session = ScriptSession::default();
    for set in [2, 3] {
        let out = session.run(job(&format!("app.alert('q', 0, {set});")), &[Some("1".into())]);
        assert!(out.error.as_deref().is_some_and(|e| e.contains("invalid alert response")), "{set}: {:?}", out.error);
    }
    assert_eq!(session.run(job("app.alert('q', 0, 1);"), &[Some("1".into())]).result.as_deref(), Some("1"));
}

#[test]
fn export_saves_when_launch_is_missing_or_null_and_opens_for_a_numeric_string() {
    let out = run(
        "exportDataObject({ cName: 'a' }); exportDataObject('b', null, null, null); exportDataObject({ cName: 'c', nLaunch: '1' });",
        &Event::doc("Console"),
        &DocInfo::default(),
        &[],
        &[],
        Limits::default(),
    );
    assert_eq!(out.error, None);
    assert_eq!(
        out.requests,
        [
            Request::OpenAttachment { name: "a".into(), open: false },
            Request::OpenAttachment { name: "b".into(), open: false },
            Request::OpenAttachment { name: "c".into(), open: true },
        ]
    );
}

#[test]
fn export_data_object_notices_ignored_named_and_positional_options() {
    let eval = |script: &str| run(script, &Event::doc("Console"), &DocInfo::default(), &[], &[], Limits::default());

    let clean = eval(
        "this.exportDataObject({ cName: 'Guide.pdf', nLaunch: 2 }); \
         this.exportDataObject({ cName: 'Guide.pdf', cDIPath: undefined, bAllowAuth: null }); \
         exportDataObject('notes.txt', null, undefined, 1);",
    );
    assert_eq!(clean.error, None, "{:?}", clean.error);
    assert!(clean.console.is_empty(), "{:?}", clean.console);

    let shadowed =
        eval("var child = Object.create({ cDIPath: '/x' }); child.cName = 'Guide.pdf'; child.cDIPath = undefined; this.exportDataObject(child);");
    assert_eq!(shadowed.error, None, "{:?}", shadowed.error);
    assert!(shadowed.console.is_empty(), "{:?}", shadowed.console);

    let named = eval(
        "this.exportDataObject({ cName: 'a.pdf', cDIPath: '/tmp/a.pdf' }); \
         this.exportDataObject({ cName: 'b.pdf', bAllowAuth: true }); \
         this.exportDataObject({ cName: 'c.pdf', cDIPath: '/tmp/c.pdf', bAllowAuth: true });",
    );
    assert_eq!(named.error, None, "{:?}", named.error);
    assert_eq!(named.console.len(), 2, "{:?}", named.console);
    assert!(named.console.iter().any(|l| l.contains("cDIPath")), "{:?}", named.console);
    assert!(named.console.iter().any(|l| l.contains("bAllowAuth")), "{:?}", named.console);

    let pos = eval("exportDataObject('notes.txt', '/tmp/n.txt', true, 1);");
    assert_eq!(pos.error, None, "{:?}", pos.error);
    assert_eq!(pos.console.len(), 2, "{:?}", pos.console);
    assert_eq!(pos.requests, [Request::OpenAttachment { name: "notes.txt".into(), open: true }]);

    let arr = eval("exportDataObject(['arr.txt'], '/tmp/arr.txt');");
    assert_eq!(arr.error, None, "{:?}", arr.error);
    assert_eq!(arr.console.len(), 1, "{:?}", arr.console);
    assert!(arr.console.iter().any(|l| l.contains("cDIPath")), "{:?}", arr.console);
    assert_eq!(arr.requests, [Request::OpenAttachment { name: "arr.txt".into(), open: false }]);

    let callable_pos = eval("exportDataObject(function f() {}, '/tmp/fn.txt');");
    assert_eq!(callable_pos.error, None, "{:?}", callable_pos.error);
    assert_eq!(callable_pos.console.len(), 1, "{:?}", callable_pos.console);
    assert!(callable_pos.console.iter().any(|l| l.contains("cDIPath")), "{:?}", callable_pos.console);

    let callable_prop = eval("var f = function(){}; f.cDIPath = '/x'; exportDataObject(f);");
    assert_eq!(callable_prop.error, None, "{:?}", callable_prop.error);
    assert!(callable_prop.console.is_empty(), "{:?}", callable_prop.console);
}

#[test]
fn export_data_object_skips_proxy_traps_and_bypasses_console_budget() {
    let eval = |script: &str| run(script, &Event::doc("Console"), &DocInfo::default(), &[], &[], Limits::default());

    let inherited = eval("var o = Object.create({ cDIPath: '/tmp/x', bAllowAuth: true }); o.cName = 'Guide.pdf'; this.exportDataObject(o);");
    assert_eq!(inherited.error, None, "{:?}", inherited.error);
    assert_eq!(inherited.console.len(), 2, "{:?}", inherited.console);

    let getter = eval(
        "var o = { cName: 'Guide.pdf' }; \
         Object.defineProperty(o, 'cDIPath', { get() { throw new Error('getter ran'); } }); \
         this.exportDataObject(o);",
    );
    assert_eq!(getter.error, None, "{:?}", getter.error);
    assert!(getter.console.iter().any(|l| l.contains("cDIPath")), "{:?}", getter.console);

    let proxy = eval(
        "var trap = { has() { throw new Error('has trap'); }, \
                      getOwnPropertyDescriptor() { throw new Error('gopd trap'); }, \
                      getPrototypeOf() { throw new Error('proto trap'); } }; \
         this.exportDataObject(new Proxy({ cName: 'p1.pdf', cDIPath: '/tmp/x', nLaunch: 2 }, trap)); \
         var child = Object.create(new Proxy({}, trap)); child.cName = 'p2.pdf'; \
         this.exportDataObject(child);",
    );
    assert_eq!(proxy.error, None, "{:?}", proxy.error);
    assert!(proxy.console.is_empty(), "{:?}", proxy.console);
    assert_eq!(
        proxy.requests,
        [Request::OpenAttachment { name: "p1.pdf".into(), open: true }, Request::OpenAttachment { name: "p2.pdf".into(), open: false }]
    );

    let deep =
        eval("var p = { cDIPath: '/tmp/x' }; for (var i = 0; i < 70; i++) p = Object.create(p); p.cName = 'deep.pdf'; this.exportDataObject(p);");
    assert_eq!(deep.error, None, "{:?}", deep.error);
    assert!(deep.console.is_empty(), "{:?}", deep.console);

    let full = eval(
        "for (var i = 0; i < 1000; i++) console.println('line ' + i); \
         this.exportDataObject({ cName: 'Guide.pdf', cDIPath: '/tmp/x' });",
    );
    assert_eq!(full.error, None, "{:?}", full.error);
    assert_eq!(full.console.len(), crate::xfa::MAX_CONSOLE + 1);
    assert!(full.console.last().is_some_and(|l| l.contains("cDIPath")), "{:?}", full.console.last());
}
