//! A signature widget whose rectangle is not finite gets no verdict mark.

use egui::{Rect, pos2};

#[test]
fn a_widget_that_is_not_finite_gets_no_verdict_mark() {
    let page = Rect::from_min_max(pos2(0.0, 0.0), pos2(300.0, 400.0));
    let widget = Rect::from_min_max(pos2(10.0, 10.0), pos2(f32::INFINITY, 40.0));
    assert_eq!(super::verdict_mark_rect(widget, page, pos2(10.0, 10.0)), None);
    assert_eq!(super::verdict_mark_rect(Rect::NAN, page, pos2(10.0, 10.0)), None);
}
