//! The crop tool on a canvas: a double click opens the page boxes dialog, a document that forbids cropping ignores
//! presses, and the drag under it keeps to the page it began on.

use craft::pages::ui::PlacedPage;
use craft::ui::canvas::{CanvasTool, ToolPath};
use craft::ui::testing::ToolFixture;
use egui::{Rect, pos2, vec2};

use super::CropTool;
use crate::canvas::page_box_drag::PageBoxDrag;

/// A crop tool on a canvas whose page 3 fills the canvas.
fn rig(allowed: bool) -> ToolFixture<CropTool<'static>> {
    let drag: &'static mut PageBoxDrag = Box::leak(Box::default());
    let rig = ToolFixture::new("Crop", CropTool::new(allowed, drag, &[], 0, |_| (300.0, 400.0)));
    let room = rig.canvas().rect;
    rig.tool_mut().placed = vec![PlacedPage::new(3, room, 1.0, (0.0, room.height()))];
    rig
}

#[test]
fn a_double_click_on_a_page_opens_its_page_boxes() {
    let mut rig = rig(true);
    let at = rig.canvas().rect.center();
    rig.double_press_at(at);
    assert_eq!(rig.tool_mut().take_open_boxes(), Some(3));
    assert_eq!(rig.tool_mut().take_result(), None, "a double click crops nothing");
}

#[test]
fn a_document_that_forbids_cropping_ignores_a_drag() {
    let mut rig = rig(false);
    let from = rig.canvas().rect.center();
    rig.drag_from(from, vec2(80.0, 60.0));
    assert_eq!(rig.tool_mut().take_result(), None);
    assert_eq!(rig.tool().drag.current(), None, "no drag began");
}

#[test]
fn the_crop_tool_names_the_page_boxes_dialog_as_its_command_form() {
    let form = rig(true).tool().command_form();
    assert!(matches!(form, ToolPath::Command("the Set Page Boxes dialog")), "{form:?}");
}

#[test]
fn a_page_box_drag_starts_only_on_its_page_and_moves_only_once_started() {
    let page = PlacedPage::new(0, Rect::from_min_size(pos2(0.0, 0.0), vec2(300.0, 400.0)), 1.0, (0.0, 400.0));
    let mut drag = PageBoxDrag::default();
    drag.drag(pos2(50.0, 50.0));
    assert_eq!(drag.current(), None, "a move before a press starts nothing");
    assert!(!drag.press(&page, pos2(350.0, 50.0)), "a press beside the page starts no drag");
    assert_eq!(drag.current(), None);
    assert!(drag.press(&page, pos2(10.0, 10.0)));
    drag.drag(pos2(500.0, 120.0));
    assert_eq!(drag.release(4.0), Some((0, Rect::from_min_max(pos2(10.0, 10.0), pos2(300.0, 120.0)))), "the corner is kept on the page");
}
