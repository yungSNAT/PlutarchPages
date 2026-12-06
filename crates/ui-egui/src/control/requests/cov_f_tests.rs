//! The method table's own arms and the framework tables it hands to, called as the control channel does.

use craft::automation::Reply;
use serde_json::{Value, json};

use super::handle;
use crate::PdfCraftApp;

fn ctx() -> egui::Context {
    let ctx = egui::Context::default();
    PdfCraftApp::install_runtime(&ctx);
    ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
    ctx
}

/// The JSON a `Done` reply carries; any other reply fails the test.
fn done(reply: Reply) -> Value {
    match reply {
        Reply::Done(value) => value,
        _ => panic!("a Done reply expected"),
    }
}

fn error(app: &mut PdfCraftApp, ctx: &egui::Context, method: &str, params: Value) -> String {
    let reply = done(handle(app, ctx, method, &params));
    assert_eq!(reply["ok"], false, "{method} {params}: {reply}");
    reply["error"].as_str().expect("an error message").to_owned()
}

#[test]
fn dock_window_and_pick_methods_reach_their_tables() {
    let mut app = PdfCraftApp::for_unit_tests();
    let ctx = ctx();
    // Each table answers its own method, so the app's "unknown method" never does.
    for (method, params) in [("ui.dock.apply", json!({})), ("ui.window", json!({})), ("ui.pick", json!({}))] {
        let message = error(&mut app, &ctx, method, params);
        assert!(!message.starts_with("unknown method"), "{method}: {message}");
    }
    assert_eq!(error(&mut app, &ctx, "ui.window", json!({})), "missing `maximized`");
    assert!(error(&mut app, &ctx, "ui.pick", json!({})).contains("exactly one field"));
}

#[test]
fn ui_set_needs_a_value() {
    let mut app = PdfCraftApp::for_unit_tests();
    let ctx = ctx();
    assert_eq!(error(&mut app, &ctx, "ui.set", json!({ "key": "palette" })), "ui.set: missing parameter value");
    assert!(!app.palette_open);
    // A value that is not a string is passed on as its JSON text.
    assert_eq!(error(&mut app, &ctx, "ui.set", json!({ "key": "recent-files", "value": -1 })), "recent-files must be between 0 and 50");
}

#[test]
fn ui_resize_asks_for_a_size_within_bounds() {
    let mut app = PdfCraftApp::for_unit_tests();
    let ctx = ctx();
    let reply = done(handle(&mut app, &ctx, "ui.resize", &json!({ "width": 800, "height": 600.5 })));
    assert_eq!(reply, json!({ "ok": true, "result": { "requested": [800.0, 600.5] } }));
    let bounds = |key: &str| format!("ui.resize: {key} must be between 320 and 8192 logical points");
    assert_eq!(error(&mut app, &ctx, "ui.resize", json!({ "width": 319, "height": 600 })), bounds("width"));
    assert_eq!(error(&mut app, &ctx, "ui.resize", json!({ "width": 800, "height": 9000 })), bounds("height"));
    assert_eq!(error(&mut app, &ctx, "ui.resize", json!({ "width": 800 })), bounds("height"));
    assert_eq!(error(&mut app, &ctx, "ui.resize", json!({ "width": 800, "height": 600, "depth": 1 })), "ui.resize: unknown parameter \"depth\"");
    assert_eq!(error(&mut app, &ctx, "ui.resize", json!([800, 600])), "ui.resize: params must be an object");
}
