//! The control channel's screenshot method refuses a region that is not a rectangle in points.

use crate::control::{ControlClient, call, new_app};
use egui_kittest::Harness;
use pdfcraft_ui_egui::PdfCraftApp;
use serde_json::json;

fn harness() -> (Harness<'static, PdfCraftApp>, ControlClient) {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut h = Harness::builder().with_size(egui::vec2(1000.0, 700.0)).build_eframe(move |cc| {
        crate::support::install_runtime(&cc.egui_ctx);
        let mut app = new_app();
        app.set_option(&cc.egui_ctx, "language", "en").unwrap();
        app.attach_control(craft::automation::ControlChannel::new(rx), None);
        app
    });
    h.run_steps(2);
    (h, tx)
}

#[test]
fn a_screenshot_of_a_reversed_region_is_refused_and_says_why() {
    let (mut h, c) = harness();
    let err = call(&mut h, &c, "ui.screenshot", json!({ "region": [50.0, 50.0, 10.0, 10.0] })).expect_err("a reversed region is refused");
    assert!(err.contains("region must be [x0, y0, x1, y1]"), "{err}");
}
