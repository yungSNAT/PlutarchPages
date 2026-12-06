//! The snapshot tool on a canvas: presses beside the pages, Escape and a drag that lost its page take no snapshot.

use craft::pages::ui::PlacedPage;
use craft::ui::canvas::{CanvasTool, ToolPath};
use craft::ui::testing::ToolFixture;
use egui::vec2;

use super::SnapshotTool;
use crate::canvas::page_box_drag::PageBoxDrag;

/// A snapshot tool on a canvas whose page 1 fills the canvas, or with no pages when `paged` is false.
fn rig(paged: bool) -> ToolFixture<SnapshotTool<'static>> {
    let drag: &'static mut PageBoxDrag = Box::leak(Box::default());
    let rig = ToolFixture::new("Snapshot", SnapshotTool::new(drag, &[], 0, |_| (300.0, 400.0)));
    let room = rig.canvas().rect;
    if paged {
        rig.tool_mut().placed = vec![PlacedPage::new(1, room, 1.0, (0.0, room.height()))];
        rig.tool_mut().sizes = vec![(1, (room.width(), room.height()))];
    }
    rig
}

#[test]
fn a_drag_with_no_page_under_it_takes_no_snapshot() {
    let mut rig = rig(false);
    let from = rig.canvas().rect.center();
    rig.drag_from(from, vec2(80.0, 60.0));
    assert_eq!(rig.tool_mut().take_result(), None);
    assert!(!rig.tool().drag.is_active());
}

#[test]
fn escape_during_a_drag_takes_no_snapshot() {
    let mut rig = rig(true);
    let from = rig.canvas().rect.center();
    rig.drag_and_escape_from(from, vec2(80.0, 60.0));
    assert_eq!(rig.tool_mut().take_result(), None);
    assert!(!rig.tool().drag.is_active(), "Escape ended the drag");
}

#[test]
fn a_release_after_the_drag_was_dropped_takes_no_snapshot() {
    let mut rig = rig(true);
    let from = rig.canvas().rect.center();
    rig.press_at(from).move_to(from + vec2(80.0, 60.0));
    assert!(rig.tool().drag.is_active(), "the press on the page began a drag");
    // The page under the drag is gone from this pass's pages, as when the view scrolled it away.
    rig.tool_mut().placed.clear();
    rig.release_at(from + vec2(80.0, 60.0));
    assert_eq!(rig.tool_mut().take_result(), None);
    assert!(!rig.tool().drag.is_active(), "the drag was let go");
}

#[test]
fn a_full_drag_on_the_page_takes_a_snapshot_of_that_page() {
    let mut rig = rig(true);
    let from = rig.canvas().rect.center();
    rig.drag_from(from, vec2(80.0, 60.0));
    let (page, rect) = rig.tool_mut().take_result().expect("a snapshot rectangle");
    assert_eq!(page, 1);
    assert!(rect[2] > rect[0] && rect[3] > rect[1], "{rect:?}");
}

#[test]
fn the_snapshot_tool_names_the_area_bar_commands_as_its_command_form() {
    let form = rig(true).tool().command_form();
    assert!(matches!(form, ToolPath::Command("the Print area and Save as image commands of the area bar")), "{form:?}");
}
