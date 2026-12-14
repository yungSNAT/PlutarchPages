//! `set_option` for each value the control channel and the command line accept or refuse, and
//! the `ui.state` names of the quick tools it sets.

use crate::PdfCraftApp;
use crate::control::Host;

fn app_with_document() -> PdfCraftApp {
    let mut app = PdfCraftApp::new();
    let pdf = pdfcraft_engine::Session::new().create_from_text("t", "Coverage").unwrap().to_vec();
    app.open_bytes("doc.pdf", None, pdf).unwrap();
    app
}

/// Every quick tool named by `--quick` is reported back under the same name by `ui.state`.
#[test]
fn quick_tools_round_trip_through_state() {
    let mut app = PdfCraftApp::new();
    let stamp = format!("stamp-{}", pdfcraft_engine::StampKind::ALL[0].name().trim_start_matches("PC").to_ascii_lowercase());
    let field = format!("field-{}", crate::prepare::FieldTool::Text.command().trim_start_matches("form.add."));
    let names = [
        "measure-distance",
        "hand",
        "crop",
        "enhance-camera",
        "redact",
        "add-text",
        "link",
        "sign",
        "certify",
        "marquee-zoom",
        "snapshot",
        "column-select",
        stamp.as_str(),
        field.as_str(),
    ];
    for name in names {
        app.set_option("quick", name).unwrap();
        assert_eq!(Host::state(&app)["quick_tool"], name);
    }
    assert_eq!(app.set_option("quick", "custom-stamp-x").unwrap_err(), "bad stamp custom-stamp-x");
    assert_eq!(app.set_option("quick", "custom-stamp-0").unwrap_err(), "there are 0 custom stamps");
    app.custom_stamps.push(crate::stamps_ui::CustomStamp {
        category: "Mine".into(),
        name: "Seen".into(),
        file: "seen.png".into(),
        page: 0,
        data: std::sync::Arc::new(Vec::new()),
        line: None,
    });
    app.set_option("quick", "custom-stamp-0").unwrap();
    assert_eq!(Host::state(&app)["quick_tool"], "custom-stamp-0");
    assert_eq!(app.set_option("quick", "stamp-nonesuch").unwrap_err(), "unknown stamp stamp-nonesuch");
    assert_eq!(app.set_option("quick", "field-nonesuch").unwrap_err(), "unknown tool field-nonesuch");
}

/// A file waiting to open after the first frame is listed by its name.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn deferred_opens_are_listed_in_state() {
    let mut app = PdfCraftApp::new();
    app.deferred_opens.push_back(crate::DeferredOpen {
        path: "/tmp/waiting/later.pdf".into(),
        after_open: None,
        then: None,
        display_override: None,
        activate: true,
        reopen_page: None,
        from_session_restore: true,
    });
    let state = Host::state(&app);
    let opens = state["pending_opens"].as_array().expect("pending opens");
    assert_eq!(opens.last().unwrap()["name"], "later.pdf");
    assert_eq!(opens.last().unwrap()["token"], serde_json::Value::Null);
    // Choosing Home keeps a restored file in the background.
    app.select_home();
    assert!(!app.deferred_opens[0].activate);
}

/// Choosing Home keeps a restored file's password prompt in the background too.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn choosing_home_backgrounds_a_restored_password_prompt() {
    let mut app = PdfCraftApp::new();
    app.password_prompt = Some(crate::state::PasswordPrompt {
        name: "locked.pdf".into(),
        path: None,
        bytes: std::sync::Arc::new(Vec::new()),
        stamp: None,
        input: String::new(),
        error: None,
        activate: true,
        recovered: None,
        then: None,
        after_open: None,
        display_override: None,
        reopen_page: None,
        from_session_restore: true,
    });
    app.select_home();
    assert!(!app.password_prompt.as_ref().unwrap().activate);
}

#[test]
fn panels_dialogs_and_tool_lists_are_set_by_name() {
    let mut app = PdfCraftApp::new();
    for (name, panel) in [("accessibility", crate::RightPanel::Accessibility), ("compare", crate::RightPanel::Compare)] {
        app.set_option("panel", name).unwrap();
        assert_eq!(app.right, Some(panel));
    }
    for name in [
        "advanced",
        "split",
        "page-boxes",
        "watermark",
        "printer-marks",
        "word-count",
        "export-text",
        "export-all-images",
        "enhance-scan",
        "document-js",
        "pdfa",
        "convert-colours",
    ] {
        app.set_option("dialog", name).unwrap();
        assert!(app.dialog.is_some(), "{name}");
        app.set_option("dialog", "none").unwrap();
    }
    // These go through their commands, which need a document.
    app.set_option("dialog", "number-pages").unwrap();
    app.set_option("dialog", "page-properties").unwrap();
    app.set_option("tools", "collapsed").unwrap();
    assert!(!app.all_tools_full && !app.all_tools_expanded);
    app.set_option("tools", "open").unwrap();
    assert!(app.all_tools_expanded);
}

#[test]
fn switches_accept_their_two_values_and_refuse_others() {
    let mut app = PdfCraftApp::new();
    for (key, on, off) in [
        ("full-screen-escape", "on", "off"),
        ("full-screen-fill", "on", "off"),
        ("default-page-gaps", "on", "off"),
        ("default-continuous", "on", "off"),
        ("hide-empty-highlight-hover", "true", "false"),
        ("text-links", "true", "false"),
        ("secured-notice", "true", "false"),
        ("system-title-bar", "true", "false"),
    ] {
        app.set_option(key, on).unwrap();
        app.set_option(key, off).unwrap();
        assert!(app.set_option(key, "maybe").is_err(), "{key}");
    }
    assert!(!app.full_screen_escape_exits && !app.text_links && !app.system_title_bar);
    for key in ["tools-side", "rail-side"] {
        app.set_option(key, "left").unwrap();
        app.set_option(key, "right").unwrap();
        assert_eq!(app.set_option(key, "up").unwrap_err(), format!("{key} must be left or right"));
    }
    assert_eq!(app.set_option("nonesuch", "1").unwrap_err(), "unknown option nonesuch");
}

#[test]
fn document_options_refuse_bad_values() {
    let mut app = app_with_document();
    assert_eq!(app.set_option("continuous", "sometimes").unwrap_err(), "continuous must be on or off");
    assert_eq!(app.set_option("rotate", "45").unwrap_err(), "rotate: 0, 90, 180 or 270");
    assert_eq!(app.set_option("layer", "Nonesuch=off").unwrap_err(), "no layer named Nonesuch");
    app.set_option("notice", "off").unwrap();
    assert!(app.views[0].notice_dismissed);
    app.set_option("notice", "on").unwrap();
    assert!(!app.views[0].notice_dismissed);
}
