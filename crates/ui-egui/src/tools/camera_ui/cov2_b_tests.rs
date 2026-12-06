//! The Enhance page tool's pointer handling: a drag, a cancel and the command it names.

use super::*;
use craft::behavior::PointerButton;
use egui::{Pos2, Rect, pos2, vec2};

/// Page 3 on screen at 300 × 400 from the origin.
fn pages() -> Vec<PlacedPage> {
    vec![PlacedPage::new(3, Rect::from_min_size(Pos2::ZERO, vec2(300.0, 400.0)), 1.0, (0.0, 400.0))]
}

fn cx() -> ToolContext<'static> {
    ToolContext::new(Rect::from_min_size(Pos2::ZERO, vec2(600.0, 800.0)), None)
}

fn at(x: f32, y: f32) -> ToolPointer {
    ToolPointer::new(pos2(x, y), PointerButton::Primary, 0.0)
}

#[test]
fn a_drag_from_a_page_moves_the_quadrilateral_to_that_page_once() {
    let pages = pages();
    let mut tool = CameraTool::new(true, &pages, &PressState::default());
    let mut cx = cx();
    assert!(matches!(tool.press(&at(20.0, 20.0), &mut cx), ToolAction::Claimed));
    tool.drag(&at(500.0, 700.0), &mut cx);
    assert_eq!(tool.moved_to(), Some(3));
    // A second drag step and a release off the page keep the first answer.
    tool.drag(&at(550.0, 750.0), &mut cx);
    tool.release(&at(550.0, 750.0), &mut cx);
    assert_eq!(tool.moved_to(), Some(3));
}

#[test]
fn a_cancelled_press_moves_nothing_when_the_pointer_comes_up_on_the_page() {
    let pages = pages();
    let mut tool = CameraTool::new(true, &pages, &PressState::default());
    let mut cx = cx();
    assert!(matches!(tool.press(&at(20.0, 20.0), &mut cx), ToolAction::Claimed));
    tool.cancel(CancelReason::Escape, &mut cx);
    tool.release(&at(20.0, 20.0), &mut cx);
    assert_eq!(tool.moved_to(), None);
}

#[test]
fn the_tool_names_the_enhance_page_command_as_its_keyboard_form() {
    let pages = pages();
    let tool = CameraTool::new(true, &pages, &PressState::default());
    assert!(matches!(tool.command_form(), ToolPath::Command("the Enhance page command")));
}
