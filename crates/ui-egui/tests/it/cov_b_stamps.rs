//! The custom stamps palette: choosing and deleting a stamp, the Create button's pick, the size
//! limit, cancelling the dialog, and a press dragged off the page placing nothing.

use crate::support::AppHarness as _;
use craft::host::{Picked, ScriptedFiles};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use pdfcraft_ui_egui::{PdfCraftApp, QuickTool};
use std::sync::Arc;

fn png() -> Vec<u8> {
    let mut png = Vec::new();
    image::RgbImage::from_pixel(60, 20, image::Rgb([20, 120, 220])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    png
}

/// The form fixture open at 150% with the stamps palette shown, picks answered from `files`, and
/// the custom stamps `names` (all in the category "Office") in the library. The window is tall
/// enough for the whole palette: a row past its bottom edge takes no pointer.
fn harness(files: Arc<ScriptedFiles>, names: &[&str]) -> Harness<'static, PdfCraftApp> {
    use base64::Engine as _;
    let data = base64::engine::general_purpose::STANDARD.encode(png());
    let stamps: Vec<serde_json::Value> =
        names.iter().map(|name| serde_json::json!({ "category": "Office", "name": name, "file": "logo.png", "page": 0, "data": data })).collect();
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 1600.0)).build_eframe(move |cc| {
        crate::support::install_runtime(&cc.egui_ctx);
        let mut app = crate::control::app_with_files(files);
        app.set_option(&egui::Context::default(), "language", "en").unwrap();
        app.open_bytes(&egui::Context::default(), "form.pdf", None, include_bytes!("../data/form.pdf").to_vec()).unwrap();
        app.set_option(&egui::Context::default(), "zoom", "150").unwrap();
        app.custom_stamps = stamps.into_iter().map(|s| serde_json::from_value(s).unwrap()).collect();
        app
    });
    h.run_steps(6);
    assert!(h.execute("comment.stamp"));
    h.run_steps(2);
    h
}

fn stamp_names(h: &Harness<'static, PdfCraftApp>) -> Vec<String> {
    h.state().custom_stamps.iter().map(|s| s.name.clone()).collect()
}

#[test]
fn a_custom_stamp_is_chosen_from_the_list_and_deleted_from_its_menu() {
    let mut h = harness(Arc::new(ScriptedFiles::default()), &["Seal", "Tick"]);
    h.get_by_label("Tick").scroll_to_me();
    h.run_steps(2);
    h.get_by_label("Tick").click();
    h.run_steps(2);
    assert_eq!(h.state().quick_tool, QuickTool::CustomStamp(1));
    // The category heading is not a stamp: the selection stays.
    h.get_by_label("Office").click();
    h.run_steps(2);
    assert_eq!(h.state().quick_tool, QuickTool::CustomStamp(1));
    h.get_by_label("Seal").click_secondary();
    h.run_steps(2);
    h.get_by_label("Delete stamp").click();
    h.run_steps(2);
    assert_eq!(stamp_names(&h), ["Tick"]);
    assert_eq!(h.state().quick_tool, QuickTool::Select, "the deleted stamp's tool is dropped");
}

#[test]
fn create_picks_a_file_and_cancelling_its_dialog_keeps_the_library() {
    let files = Arc::new(ScriptedFiles::answering([
        Picked::Contents(vec![("badge.png".into(), png())]),
        Picked::Paths(vec![std::env::temp_dir().join("pdfcraft-cov-b-no-such-stamp.png")]),
        Picked::Cancelled,
    ]));
    let mut h = harness(files.clone(), &[]);
    h.get_by_label("Create custom stamp…").click();
    h.run_steps(3);
    h.get_by_role_and_label(egui::accesskit::Role::Dialog, "Create Custom Stamp");
    assert_eq!(files.requests().len(), 1);
    h.get_by_label("Cancel").click();
    h.run_steps(3);
    assert!(h.query_by_role_and_label(egui::accesskit::Role::Dialog, "Create Custom Stamp").is_none());
    assert!(h.state().custom_stamps.is_empty(), "cancelled: no stamp");
    // A path that cannot be read says so.
    h.get_by_label("Create custom stamp…").click();
    h.run_steps(3);
    let notice = crate::support::shown_notice(&h).unwrap_or_default();
    assert!(notice.starts_with("Couldn't read"), "{notice}");
    assert!(h.query_by_role_and_label(egui::accesskit::Role::Dialog, "Create Custom Stamp").is_none());
    // Nothing picked: nothing happens.
    h.get_by_label("Create custom stamp…").click();
    h.run_steps(3);
    assert_eq!(files.requests().len(), 3);
    assert!(h.query_by_role_and_label(egui::accesskit::Role::Dialog, "Create Custom Stamp").is_none());
}

#[test]
fn a_file_over_the_stamp_limit_is_refused_without_a_dialog() {
    let mut h = harness(Arc::new(ScriptedFiles::default()), &[]);
    let ctx = h.ctx.clone();
    h.state_mut().start_custom_stamp(&ctx, "huge.png".into(), vec![0; (4 << 20) + 1]);
    h.run_steps(2);
    assert_eq!(crate::support::shown_notice(&h).as_deref(), Some("huge.png is too large for a stamp (at most 4 MB)"));
    assert!(h.query_by_role_and_label(egui::accesskit::Role::Dialog, "Create Custom Stamp").is_none());
}

#[test]
fn a_press_dragged_away_places_no_stamp() {
    let mut h = harness(Arc::new(ScriptedFiles::default()), &[]);
    h.get_all_by_label("APPROVED").next().expect("dynamic approved").click();
    h.run_steps(2);
    let r = h.state().views[0].page_screen_rect(0).unwrap();
    let a = r.min + egui::vec2(r.width() * 0.3, r.height() * 0.5);
    h.hover_at(a);
    h.run_steps(1);
    h.drag_at(a);
    h.run_steps(1);
    for step in 1..=5 {
        h.hover_at(a + egui::vec2(20.0 * step as f32, 0.0));
        h.run_steps(1);
    }
    h.drop_at(a + egui::vec2(100.0, 0.0));
    h.run_steps(3);
    let s = h.state();
    let doc = s.session.get(s.views[0].id).unwrap();
    assert!(doc.info.annotations.iter().all(|a| a.subtype != "Stamp"), "a drag is not a click");
    assert!(matches!(s.quick_tool, QuickTool::Stamp(_)), "the tool stays armed");
}
