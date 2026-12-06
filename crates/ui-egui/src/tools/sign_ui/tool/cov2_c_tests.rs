//! The signature area tool off every page, and the command each of its forms names.

use super::*;
use craft::behavior::PointerButton;
use egui::{Rect, pos2, vec2};

fn info() -> DocInfo {
    let page = pdfcraft_render::PageInfo { width: 300.0, height: 400.0, label: String::new(), crop: [0.0, 0.0, 300.0, 400.0], rotation: 0 };
    DocInfo { pages: vec![page], ..Default::default() }
}

fn placed() -> [PlacedPage; 1] {
    [PlacedPage::new(0, Rect::from_min_size(pos2(100.0, 100.0), vec2(300.0, 400.0)), 1.0, (0.0, 400.0))]
}

fn at(x: f32, y: f32) -> ToolPointer {
    ToolPointer::new(pos2(x, y), PointerButton::Primary, 0.0)
}

fn cx(pointer: Option<ToolPointer>) -> ToolContext<'static> {
    ToolContext::new(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 800.0)), None).pointer(pointer)
}

#[test]
fn off_every_page_the_tool_takes_no_press_and_shows_the_plain_cursor() {
    let (info, placed) = (info(), placed());
    let mut drag = PageBoxDrag::default();
    let mut tool = SignAreaTool::new(false, &mut drag, &placed, 0, &info);
    assert_eq!(tool.press(&at(20.0, 20.0), &mut cx(None)), ToolAction::Ignored);
    assert_eq!(tool.cursor(&cx(Some(at(20.0, 20.0)))), Cursor::System(CursorIcon::Default));
    assert_eq!(tool.cursor(&cx(None)), Cursor::System(CursorIcon::Default));
    assert_eq!(tool.cursor(&cx(Some(at(200.0, 200.0)))), Cursor::System(CursorIcon::Crosshair));
    assert_eq!(tool.finished(), None);
}

#[test]
fn signing_and_certifying_name_their_own_command() {
    let (info, placed) = (info(), placed());
    let mut drag = PageBoxDrag::default();
    assert_eq!(SignAreaTool::new(false, &mut drag, &placed, 0, &info).command_form(), ToolPath::Command("the Digitally Sign command"));
    assert_eq!(SignAreaTool::new(true, &mut drag, &placed, 0, &info).command_form(), ToolPath::Command("the Certify command"));
}
