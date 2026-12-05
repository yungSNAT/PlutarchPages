use super::*;

#[test]
fn selecting_a_palette_result_runs_its_command() {
    let (mut h, c) = harness_controlled();
    ok(&mut h, &c, "ui.command", json!({ "id": "view.palette" }));
    ok(&mut h, &c, "ui.type", json!({ "text": "view.read_mode" }));
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert_eq!(h.state().mode, pdfcraft_ui_egui::Mode::Read);
    assert_eq!(ok(&mut h, &c, "ui.state", json!({}))["palette_open"], false);
}
