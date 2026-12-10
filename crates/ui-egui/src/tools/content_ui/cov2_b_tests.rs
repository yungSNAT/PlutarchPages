//! The Add text tool: only a press opens a box; a drag, a release or a cancel leaves the page alone.

use super::*;
use craft::behavior::PointerButton;

fn at(x: f32, y: f32) -> ToolPointer {
    ToolPointer::new(egui::pos2(x, y), PointerButton::Primary, 0.0)
}

#[test]
fn only_a_press_on_a_page_opens_a_text_box() {
    let ctx = egui::Context::default();
    let mut app = crate::PdfCraftApp::for_unit_tests();
    let bytes = app.session.create_blank(300.0, 400.0, 1).unwrap();
    app.open_bytes(&ctx, "invented.pdf", None, bytes.to_vec()).unwrap();
    let id = app.views[0].id;
    let pages = [PlacedPage::new(0, Rect::from_min_size(Pos2::ZERO, egui::vec2(300.0, 400.0)), 1.0, (0.0, 400.0))];
    let style = AddedText::default();
    let mut cx = ToolContext::new(Rect::from_min_size(Pos2::ZERO, egui::vec2(600.0, 800.0)), None);
    let doc = app.session.get(id).unwrap();
    let mut tool = AddTextTool::new(&mut app.views[0].session, doc, &pages, &style);
    assert!(matches!(tool.command_form(), ToolPath::Command("the Add Text command (Edit ▸ Add text)")));
    tool.drag(&at(40.0, 40.0), &mut cx);
    tool.release(&at(40.0, 40.0), &mut cx);
    tool.cancel(CancelReason::Escape, &mut cx);
    assert!(tool.session.content.draft.is_none(), "no box without a press");
    // Off the page a press is not the tool's.
    assert!(matches!(tool.press(&at(500.0, 500.0), &mut cx), ToolAction::Ignored));
    assert!(tool.session.content.draft.is_none());
    assert!(matches!(tool.press(&at(40.0, 40.0), &mut cx), ToolAction::Done));
    assert!(tool.session.content.draft.as_ref().is_some_and(|d| d.focus), "a press opens a focused box");
}
