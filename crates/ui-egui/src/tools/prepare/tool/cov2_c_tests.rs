//! The Prepare tool on a document that refuses form changes, with no gesture under way, and its command form.

use super::*;
use craft::behavior::PointerButton;

#[test]
fn a_refused_document_takes_no_press_and_an_idle_drag_or_release_changes_nothing() {
    let page = pdfcraft_render::PageInfo { width: 300.0, height: 400.0, label: String::new(), crop: [0.0, 0.0, 300.0, 400.0], rotation: 0 };
    let info = DocInfo { pages: vec![page], ..Default::default() };
    let placed = [PlacedPage::new(0, Rect::from_min_size(Pos2::ZERO, vec2(300.0, 400.0)), 1.0, (0.0, 400.0))];
    let mut prepare = PrepareView::default();
    let mut cx = ToolContext::new(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 800.0)), None);
    let on_page = ToolPointer::new(egui::pos2(100.0, 100.0), PointerButton::Primary, 0.0);

    let mut tool = PrepareTool::new(None, false, &[], &mut prepare, &placed, &info, &[]);
    assert_eq!(tool.press(&on_page, &mut cx), ToolAction::Ignored);
    tool.drag(&on_page, &mut cx);
    tool.release(&on_page, &mut cx);
    assert_eq!(tool.command_form(), ToolPath::Command("the Field Properties dialog sets a field's position and size"));
    assert_eq!(prepare, PrepareView::default());
}
