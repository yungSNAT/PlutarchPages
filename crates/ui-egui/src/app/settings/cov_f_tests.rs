//! Reading the last release's settings: the names it wrote, lists with bad entries, and saved sessions.

use serde_json::{Value, json};

use super::*;

#[test]
fn reduced_motion_is_a_saved_name() {
    assert_eq!(motion_from_name("reduced"), Some(MotionChoice::Reduced));
    assert_eq!(motion_from_name("Reduced"), None);
}

#[test]
fn a_colour_needs_exactly_three_channels() {
    assert_eq!(rgb_triple(&json!([0.1, 0.2])), None);
    assert_eq!(rgb_triple(&json!([0.1, 0.2, 0.3, 0.4])), None);
    assert_eq!(rgb_triple(&json!({ "r": 1 })), None);
    assert_eq!(rgb_triple(&json!([0.0, 2.0, 0.5])), Some([0.0, 1.0, 0.5]));
}

#[test]
fn text_that_is_not_an_object_gives_the_defaults_and_one_error() {
    for text in ["[1, 2]", "\"settings\"", "{ not json"] {
        let (settings, errors) = import_json(text);
        assert_eq!(settings, PdfCraftSettings::default(), "{text}");
        assert_eq!(errors.len(), 1, "{text}");
        assert_eq!(errors[0].section, "", "{text}");
    }
    assert_eq!(import_json("[]").1[0].message, "expected an object");
}

#[test]
fn a_list_drops_and_lists_entries_that_fail_to_read() {
    let (settings, errors) = import_json(r#"{ "trusted": ["a.pem", 7, "b.pem"], "pinned_tools": "edit" }"#);
    assert_eq!(settings.signature.trusted, Some(vec!["a.pem".to_string(), "b.pem".to_string()]));
    assert_eq!(settings.layout.pinned_tools, None);
    let sections: Vec<&str> = errors.iter().map(|e| e.section.as_str()).collect();
    assert_eq!(sections, ["layout.pinned_tools", "signature.trusted[1]"]);
    assert_eq!(errors[0].message, "expected a list");
}

#[test]
fn the_named_sign_graphics_are_read() {
    for (saved, graphic) in [("Name", crate::SignGraphic::Name), ("FillSign", crate::SignGraphic::FillSign)] {
        let (settings, errors) = import_json(&json!({ "sign_graphic": saved }).to_string());
        assert_eq!(settings.signature.sign_graphic, Some(graphic), "{saved}");
        assert!(errors.is_empty(), "{saved}: {errors:?}");
    }
    assert_eq!(import_json(r#"{ "sign_graphic": "Stamp" }"#).0.signature.sign_graphic, None);
}

/// The session's documents in the current form, from `session_text`.
fn documents(saved: &Value) -> (Vec<Value>, Value) {
    let text = session_text(saved).expect("a session");
    let session: Value = serde_json::from_str(&text).unwrap();
    let paths = session["documents"].as_array().unwrap().iter().map(|d| d["path"].clone()).collect();
    (paths, session["active"].clone())
}

#[test]
fn saved_sessions_in_either_form_are_read() {
    assert_eq!(session_text(&json!(["a.pdf"])), None);
    assert_eq!(session_text(&json!("a.pdf")), None);
    // The current form is taken as it is.
    let current = json!({ "documents": [{ "path": "/books/q1.pdf" }, { "path": "/books/q2.pdf" }], "active": "/books/q2.pdf" });
    assert_eq!(documents(&current), (vec![json!("/books/q1.pdf"), json!("/books/q2.pdf")], json!("/books/q2.pdf")));
    // The last release named the front file by index or by path.
    let by_index = json!({ "files": [{ "path": "/books/q1.pdf" }, { "path": "/books/q2.pdf" }], "active": 1 });
    assert_eq!(documents(&by_index).1, json!("/books/q2.pdf"));
    let by_path = json!({ "files": [{ "path": "/books/q1.pdf" }], "active": "/books/q1.pdf" });
    assert_eq!(documents(&by_path), (vec![json!("/books/q1.pdf")], json!("/books/q1.pdf")));
    let none = json!({ "files": [{ "path": "/books/q1.pdf" }], "active": true });
    assert_eq!(documents(&none), (vec![json!("/books/q1.pdf")], Value::Null));

    // Legacy side_panels migrates into Dock when dock key is absent (settings.rs:659-660).
    let legacy_dock = json!({
        "side_panels": { "version": 1, "tools_side": "left", "rail_side": "left", "tools_open": true }
    });
    let (migrated, _) = import_json(&legacy_dock.to_string());
    assert!(migrated.dock.dock.is_some());
}
