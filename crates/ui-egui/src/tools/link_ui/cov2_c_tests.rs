//! The Link tool's keys, cancel and command form.

use super::*;
use egui::{pos2, vec2};

fn info() -> DocInfo {
    let page = pdfcraft_render::PageInfo { width: 300.0, height: 400.0, label: String::new(), crop: [0.0, 0.0, 300.0, 400.0], rotation: 0 };
    DocInfo { pages: vec![page], ..Default::default() }
}

fn cx() -> ToolContext<'static> {
    ToolContext::new(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 800.0)), None)
}

#[test]
fn escape_drops_the_selected_link_once_and_other_keys_pass() {
    let info = info();
    let mut view = crate::canvas::DocView::new(pdfcraft_engine::DocId(1), &info, crate::canvas::ViewDefaults::default(), false);
    view.session.links.selected = Some((0, 2));
    let placed = [PlacedPage::new(0, Rect::from_min_size(pos2(0.0, 0.0), vec2(300.0, 400.0)), 1.0, (0.0, 400.0))];
    let mut tool = LinkTool::new(&mut view.session, &placed, &info, PressState::IDLE);
    let mut cx = cx();
    // Cancel ends no drawing: the selection stays until Escape.
    tool.cancel(CancelReason::Escape, &mut cx);
    assert!(!tool.key(&ToolKey::Submit, &mut cx), "Enter is not the tool's");
    assert!(tool.key(&ToolKey::Cancel, &mut cx), "Escape takes the selected link");
    assert!(!tool.key(&ToolKey::Cancel, &mut cx), "with none selected Escape passes on");
    assert_eq!(tool.command_form(), ToolPath::Command("the Link command"));
    assert_eq!(view.session.links.selected, None);
    assert_eq!(view.session.pending_edit, None, "Escape deletes nothing");
}
