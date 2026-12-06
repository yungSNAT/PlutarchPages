//! The Edit text tool: a press off every page is not its, a drag or a cancel changes nothing, and it names its
//! keyboard form.

use super::*;
use craft::behavior::PointerButton;

#[test]
fn a_press_off_the_pages_is_ignored_and_the_tool_names_its_keyboard_form() {
    let ctx = egui::Context::default();
    let mut app = crate::PdfCraftApp::for_unit_tests();
    let bytes = app.session.create_blank(300.0, 400.0, 1).unwrap();
    app.open_bytes(&ctx, "invented.pdf", None, bytes.to_vec()).unwrap();
    let id = app.views[0].id;
    let doc = app.session.get(id).unwrap();
    let info = doc.info.clone();
    let sizes = [(300.0, 400.0)];
    let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 800.0));
    let geo = PageGeometry { sizes: &sizes, rotation: 0, viewport };
    let press = PressState::default();
    let mut cx = ToolContext::new(viewport, None);
    let mut tool = EditTextTool::new(&mut app.views[0].session, doc, &info, &[], &press, geo);
    let far = ToolPointer::new(egui::pos2(-5000.0, -5000.0), PointerButton::Primary, 0.0);
    assert!(matches!(tool.press(&far, &mut cx), ToolAction::Ignored));
    tool.drag(&far, &mut cx);
    tool.cancel(CancelReason::Escape, &mut cx);
    assert!(matches!(tool.command_form(), ToolPath::Command("the Select All command, the arrow keys and Delete")));
}
