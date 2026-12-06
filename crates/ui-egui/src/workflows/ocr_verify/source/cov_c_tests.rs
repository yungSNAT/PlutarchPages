//! The source page's region tool: what a press, drag and release on the page end in.

use super::*;
use craft::behavior::PointerButton;
use craft::ui::canvas::CanvasSpace;

const PAGE: Size = Size::new(600.0, 800.0);

/// A view showing the page at its own size from the screen's origin, so screen and page points agree.
fn view() -> CanvasView {
    CanvasView::new(Rect::from_min_size(Pos2::ZERO, egui::vec2(600.0, 800.0)), Point::new(300.0, 400.0), 1.0)
}

fn cx() -> ToolContext<'static> {
    ToolContext::new(Rect::from_min_size(Pos2::ZERO, egui::vec2(600.0, 800.0)), Some(CanvasSpace::new(view(), 1.0))).slop(4.0)
}

fn at(x: f32, y: f32) -> ToolPointer {
    ToolPointer::new(egui::pos2(x, y), PointerButton::Primary, 0.0)
}

/// A word box in view space, corners in the order the page's words map to: up the page is down the screen.
fn word(key: (usize, usize), x0: f32, y0: f32, x1: f32, y1: f32, removed: bool) -> WordShape {
    WordShape {
        key,
        quad: [egui::pos2(x0, y1), egui::pos2(x1, y1), egui::pos2(x1, y0), egui::pos2(x0, y0)],
        band: Some(ConfidenceBand::Low),
        removed,
        selected: false,
        corrected: false,
    }
}

fn gesture(tool: &mut RegionTool, from: (f32, f32), to: (f32, f32)) -> Option<Finished> {
    let mut cx = cx();
    assert_eq!(tool.press(&at(from.0, from.1), &mut cx), ToolAction::Claimed);
    tool.drag(&at(to.0, to.1), &mut cx);
    tool.release(&at(to.0, to.1), &mut cx);
    tool.finished.take()
}

#[test]
fn a_drag_draws_a_region_kept_on_the_page() {
    let mut tool = RegionTool::new(Vec::new(), None, PAGE);
    // Dragged up and left, past the page's edge: the corners are put in order and held to the page.
    assert_eq!(gesture(&mut tool, (500.0, 700.0), (-50.0, 100.0)), Some(Finished::Region([0.0, 100.0, 500.0, 700.0])));
    assert_eq!(tool.drag, None, "the release ends the drag");
}

#[test]
fn a_flat_drag_encloses_nothing() {
    let mut tool = RegionTool::new(Vec::new(), None, PAGE);
    // Both ends pushed onto the page's left edge.
    assert_eq!(gesture(&mut tool, (-10.0, 100.0), (-90.0, 300.0)), None);
}

#[test]
fn a_release_near_the_press_is_a_click() {
    let mut tool = RegionTool::new(Vec::new(), None, PAGE);
    assert_eq!(gesture(&mut tool, (100.0, 100.0), (102.0, 101.0)), Some(Finished::Click(egui::pos2(102.0, 101.0))));
}

#[test]
fn the_drag_follows_the_pointer_until_cancelled() {
    let mut tool = RegionTool::new(Vec::new(), None, PAGE);
    let mut cx = cx();
    tool.press(&at(10.0, 20.0), &mut cx);
    tool.drag(&at(900.0, 30.0), &mut cx);
    let drag = tool.drag.expect("a drag in progress");
    assert_eq!((drag.start, drag.at), (Point::new(10.0, 20.0), Point::new(600.0, 30.0)));
    tool.cancel(CancelReason::Escape, &mut cx);
    assert_eq!(tool.drag, None);
    // With nothing pressed, a release finishes nothing.
    tool.release(&at(50.0, 50.0), &mut cx);
    assert_eq!(tool.finished, None);
}

#[test]
fn without_a_page_space_the_tool_takes_nothing() {
    let mut tool = RegionTool::new(Vec::new(), None, PAGE);
    let mut bare = ToolContext::new(Rect::from_min_size(Pos2::ZERO, egui::vec2(10.0, 10.0)), None);
    assert_eq!(tool.press(&at(1.0, 1.0), &mut bare), ToolAction::Ignored);
    tool.drag = Some(Drag { press: Pos2::ZERO, start: Point::ZERO, at: Point::ZERO });
    tool.drag(&at(5.0, 5.0), &mut bare);
    assert_eq!(tool.drag.map(|d| d.at), Some(Point::ZERO), "no space, no move");
}

#[test]
fn a_click_picks_the_word_under_it_but_never_a_removed_one() {
    let tool = RegionTool::new(vec![word((0, 0), 10.0, 10.0, 60.0, 30.0, true), word((0, 1), 10.0, 10.0, 60.0, 30.0, false)], None, PAGE);
    assert_eq!(tool.hit(egui::pos2(20.0, 20.0)), Some((0, 1)), "the removed word on top is passed over");
    assert_eq!(tool.hit(egui::pos2(70.0, 20.0)), None);
    assert!(point_in_quad(egui::pos2(10.0, 10.0), &tool.words[1].quad), "an edge is inside");
}

#[test]
fn the_region_names_no_command() {
    let tool = RegionTool::new(Vec::new(), None, PAGE);
    assert!(matches!(tool.command_form(), ToolPath::Freehand(_)));
}
