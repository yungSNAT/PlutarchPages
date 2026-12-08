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

#[test]
fn entering_read_mode_puts_down_edit_text_tool() {
    let (mut h, c) = harness_controlled();
    h.state_mut().quick_tool = pdfcraft_ui_egui::QuickTool::EditText;
    ok(&mut h, &c, "ui.command", json!({ "id": "view.read_mode" }));
    assert_eq!(h.state().mode, pdfcraft_ui_egui::Mode::Read);
    assert_eq!(h.state().quick_tool, pdfcraft_ui_egui::QuickTool::Select);
}
