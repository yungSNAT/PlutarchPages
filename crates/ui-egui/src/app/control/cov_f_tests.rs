//! `set_option` keys and `dialog` names the control channel takes, each checked against the state it
//! sets or the refusal it answers.

use super::*;
use crate::comments::RecentColours;
use crate::notices::{ProgressKey, ProgressRequest};

/// A context whose first pass installed the runtime and its fonts, as the openers measure text.
fn ctx() -> egui::Context {
    let ctx = egui::Context::default();
    PdfCraftApp::install_runtime(&ctx);
    ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
    ctx
}

/// An app on a one-page blank document.
fn blank() -> PdfCraftApp {
    let mut app = PdfCraftApp::for_unit_tests();
    app.create_blank();
    app
}

#[test]
fn palette_opens_empty() {
    let mut app = PdfCraftApp::for_unit_tests();
    assert!(!app.palette_open);
    app.set_option(&ctx(), "palette", "").unwrap();
    assert!(app.palette_open);
}

#[test]
fn rail_side_moves_the_rail_and_refuses_other_sides() {
    let mut app = PdfCraftApp::for_unit_tests();
    let ctx = ctx();
    app.set_option(&ctx, "rail-side", "right").unwrap();
    let right = crate::side_panels::state(&app)["rail_side"].clone();
    app.set_option(&ctx, "rail-side", "left").unwrap();
    let left = crate::side_panels::state(&app)["rail_side"].clone();
    assert_ne!(right, left);
    assert_eq!(app.set_option(&ctx, "rail-side", "top"), Err("rail-side must be left or right".to_string()));
    assert_eq!(crate::side_panels::state(&app)["rail_side"], left);
}

#[test]
fn select_text_takes_page_from_and_to() {
    let mut app = blank();
    let ctx = ctx();
    let usage = Err("select-text: PAGE:FROM-TO".to_string());
    for bad in ["1", "1:5", "x:1-2", "1:a-2", "1:1-b"] {
        assert_eq!(app.set_option(&ctx, "select-text", bad), usage, "{bad}");
    }
    assert_eq!(app.set_option(&ctx, "select-text", "2:1-2"), Err("select-text: no such page".to_string()));
    assert_eq!(app.set_option(&ctx, "select-text", "0:1-2"), Err("select-text: no such page".to_string()));
    assert_eq!(app.set_option(&ctx, "select-text", " 1 : 0 - 0 "), Ok(()), "spaces around each number are trimmed");
    assert_eq!(app.set_option(&ctx, "select-text", "1:0-0"), Ok(()));
}

#[test]
fn prepare_select_names_a_field_and_its_widget() {
    let mut app = blank();
    let ctx = ctx();
    app.set_option(&ctx, "prepare-select", "Invoice:2").unwrap();
    assert_eq!(app.views[0].session.prepare.selected, Some(("Invoice".to_string(), 2)));
    app.set_option(&ctx, "prepare-select", "Total").unwrap();
    assert_eq!(app.views[0].session.prepare.selected, Some(("Total".to_string(), 0)));
    assert_eq!(app.set_option(&ctx, "prepare-select", "Total:x"), Err("prepare-select: NAME or NAME:WIDGET".to_string()));
    assert_eq!(app.views[0].session.prepare.selected, Some(("Total".to_string(), 0)));
}

#[test]
fn progress_hold_queues_a_cancellable_card_and_null_ends_it() {
    let mut app = PdfCraftApp::for_unit_tests();
    let ctx = ctx();
    app.set_option(&ctx, "progress-hold", "0.4").unwrap();
    match app.progress_requests.as_slice() {
        [ProgressRequest::Set(ProgressKey::Export, notice)] => {
            assert!((notice.fraction - 0.4).abs() < f32::EPSILON);
            assert!(notice.cancellable);
            assert_eq!(notice.label, "Held for a capture");
        }
        other => panic!("one Set request expected, got {other:?}"),
    }
    app.set_option(&ctx, "progress-hold", "null").unwrap();
    assert_eq!(app.progress_requests.last(), Some(&ProgressRequest::End(ProgressKey::Export)));
    assert_eq!(app.set_option(&ctx, "progress-hold", "half"), Err("progress-hold must be a fraction or null".to_string()));
    assert_eq!(app.progress_requests.len(), 2);
}

#[test]
fn recent_colours_are_remembered_first_newest() {
    let mut app = PdfCraftApp::for_unit_tests();
    let ctx = ctx();
    app.set_option(&ctx, "recent-colours", "123456, #abcdef ,").unwrap();
    let expected = RecentColours::default();
    expected.remember([f64::from(0xab_u8) / 255.0, f64::from(0xcd_u8) / 255.0, f64::from(0xef_u8) / 255.0]);
    expected.remember([f64::from(0x12_u8) / 255.0, f64::from(0x34_u8) / 255.0, f64::from(0x56_u8) / 255.0]);
    assert_eq!(app.recent_colours.as_srgba(), expected.as_srgba());
    for bad in ["12345", "12345g", "1234567"] {
        assert_eq!(app.set_option(&ctx, "recent-colours", bad), Err(format!("recent-colours: `{bad}` is not a hex colour (rrggbb)")), "{bad}");
    }
    // A bad colour anywhere in the list keeps none of it.
    assert!(app.set_option(&ctx, "recent-colours", "654321,zz").is_err());
    assert_eq!(app.recent_colours.as_srgba(), expected.as_srgba());
}

#[test]
fn system_title_bar_switches_the_preference() {
    use craft::window::policy::TitleBarPref;
    let mut app = PdfCraftApp::for_unit_tests();
    let ctx = ctx();
    app.set_option(&ctx, "system-title-bar", "true").unwrap();
    assert!(matches!(app.title_bar_choice, TitleBarPref::System));
    app.set_option(&ctx, "system-title-bar", "false").unwrap();
    assert!(matches!(app.title_bar_choice, TitleBarPref::Integrated));
    assert_eq!(app.set_option(&ctx, "system-title-bar", "yes"), Err("system-title-bar must be true or false".to_string()));
    assert!(matches!(app.title_bar_choice, TitleBarPref::Integrated));
}

#[test]
fn comment_selects_one_based_page_and_index() {
    let mut app = blank();
    let ctx = ctx();
    for bad in ["2", "a:4", "2:b"] {
        assert_eq!(app.set_option(&ctx, "comment", bad), Err("comment: PAGE:INDEX".to_string()), "{bad}");
    }
    assert!(!app.views[0].session.comments.reveal);
    app.set_option(&ctx, "comment", " 2 : 4 ").unwrap();
    assert_eq!(app.views[0].session.comments.primary(), Some((1, 3)));
    assert!(app.views[0].session.comments.reveal);
}

#[test]
fn dialog_names_open_their_dialogs_and_none_closes_them() {
    let mut app = blank();
    let ctx = ctx();
    for name in [
        "advanced",
        "split",
        "page-boxes",
        "header-footer",
        "watermark",
        "background",
        "printer-marks",
        "word-count",
        "export-text",
        "export-all-images",
        "enhance-scan",
        "pdfa",
        "number-pages",
        "convert-colours",
        "no-such-dialog",
    ] {
        app.set_option(&ctx, "dialog", "none").unwrap();
        assert!(app.dialogs.is_empty(), "{name}: none closed every dialog");
        app.set_option(&ctx, "dialog", name).unwrap();
        assert!(!app.dialogs.is_empty(), "{name} opened a dialog");
    }
}

#[test]
fn comment_props_and_field_properties_need_a_selection() {
    let mut app = blank();
    let ctx = ctx();
    assert_eq!(app.set_option(&ctx, "dialog", "comment-props"), Err("`dialog comment-props` needs a selected comment".to_string()));
    assert_eq!(app.set_option(&ctx, "dialog", "field-properties"), Err("select a field first, or name one: field-properties:NAME".to_string()));
    let mut empty = PdfCraftApp::for_unit_tests();
    assert_eq!(empty.set_option(&ctx, "dialog", "comment-props"), Err("`dialog comment-props` needs a selected comment".to_string()));
    assert_eq!(empty.set_option(&ctx, "dialog", "field-properties"), Err("`dialog field-properties` needs an open document".to_string()));
}

/// The dialogs a command opens go through the command, which refuses them as the menu does.
#[test]
fn command_dialogs_run_their_commands() {
    let mut app = blank();
    let ctx = ctx();
    for name in ["page-properties", "page.rotate_dialog"] {
        app.set_option(&ctx, "dialog", "none").unwrap();
        app.set_option(&ctx, "dialog", name).unwrap();
        assert!(!app.dialogs.is_empty(), "{name} opened a dialog");
    }
    // With no document the command is refused, and nothing opens.
    let mut empty = PdfCraftApp::for_unit_tests();
    for name in ["fix-hairlines", "page-properties", "page.rotate_dialog", "document-js"] {
        empty.set_option(&ctx, "dialog", name).unwrap();
        assert!(empty.dialogs.is_empty(), "{name} with no document");
    }
}
