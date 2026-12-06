//! A cancelled stamp press places nothing, and the command that places a stamp by numbers.

use super::*;
use craft::behavior::PointerButton;
use egui::{Rect, pos2, vec2};

#[test]
fn a_cancelled_press_places_no_stamp() {
    let page = pdfcraft_render::PageInfo { width: 300.0, height: 300.0, label: String::new(), crop: [0.0, 0.0, 300.0, 300.0], rotation: 0 };
    let info = pdfcraft_render::DocInfo { pages: vec![page], ..Default::default() };
    let placed = [craft::pages::ui::PlacedPage::new(0, Rect::from_min_size(Pos2::ZERO, vec2(300.0, 300.0)), 1.0, (0.0, 300.0))];
    let view =
        craft::behavior::CanvasView::new(Rect::from_min_size(Pos2::ZERO, vec2(300.0, 300.0)), craft::behavior::kurbo::Point::new(150.0, 150.0), 1.0);
    let map = PageMap::new(&info, &placed, 0, view);
    let mut press = None;
    let mut cx = ToolContext::new(Rect::from_min_size(Pos2::ZERO, vec2(300.0, 300.0)), None).slop(4.0);
    let at = ToolPointer::new(pos2(100.0, 100.0), PointerButton::Primary, 0.0);

    let mut tool = StampTool::new(StampChoice::Builtin(StampKind::Approved), String::new(), None, "Tess Example".into(), &map, &mut press);
    assert_eq!(tool.command_form(), ToolPath::Command("the Add a stamp command"));
    assert_eq!(tool.press(&at, &mut cx), ToolAction::Claimed);
    tool.cancel(CancelReason::Escape, &mut cx);
    tool.release(&at, &mut cx);
    assert_eq!(tool.placed(), None, "the cancel dropped the press");
    assert!(press.is_none());
}
