//! The Measure tool's drags, releases and cancel, and the commands that take its numbers.

use super::*;
use craft::behavior::PointerButton;
use egui::{Rect, pos2, vec2};

#[test]
fn drags_and_releases_leave_the_vertices_and_a_cancel_drops_them() {
    let app = PdfCraftApp::for_unit_tests();
    let mut session = pdfcraft_engine::Session::new();
    let bytes = session.create_blank(300.0, 300.0, 1).unwrap();
    let id = session.open_new("blank.pdf", bytes).unwrap();
    let doc = session.get(id).unwrap();
    let page = pdfcraft_render::PageInfo { width: 300.0, height: 300.0, label: String::new(), crop: [0.0, 0.0, 300.0, 300.0], rotation: 0 };
    let info = pdfcraft_render::DocInfo { pages: vec![page], ..Default::default() };
    let placed = [craft::pages::ui::PlacedPage::new(0, Rect::from_min_size(pos2(0.0, 0.0), vec2(300.0, 300.0)), 1.0, (0.0, 300.0))];
    let canvas = craft::behavior::CanvasView::new(Rect::from_min_size(egui::Pos2::ZERO, vec2(300.0, 300.0)), kurbo::Point::new(150.0, 150.0), 1.0);
    let map = PageMap::new(&info, &placed, 0, canvas);
    let mut view = MeasureView { points: vec![[10.0, 10.0], [40.0, 10.0]], page: Some(0), tool: Some(Tool::Perimeter), ..MeasureView::default() };
    let pointer = ToolPointer::new(pos2(120.0, 80.0), PointerButton::Primary, 0.0);
    let mut cx = ToolContext::new(Rect::from_min_size(egui::Pos2::ZERO, vec2(300.0, 300.0)), None);

    let mut tool = MeasureTool::new(&mut view, doc, &map, Tool::Perimeter, crate::units::Unit::Points, "Tess Example", &app.host, Wake::none());
    tool.drag(&pointer, &mut cx);
    tool.release(&pointer, &mut cx);
    assert_eq!(tool.command_form(), ToolPath::Command("the Measure panel's Apply scale and Export commands"));
    assert_eq!(view.points.len(), 2, "a vertex is placed by a press alone");

    let mut tool = MeasureTool::new(&mut view, doc, &map, Tool::Perimeter, crate::units::Unit::Points, "Tess Example", &app.host, Wake::none());
    tool.cancel(CancelReason::Escape, &mut cx);
    assert!(view.points.is_empty());
    assert_eq!((view.page, view.tool), (None, Some(Tool::Perimeter)), "the tool stays chosen");
}
