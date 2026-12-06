//! A displayed point on a page turned half a turn maps back to the user space point opposite it.

use super::*;

#[test]
fn a_half_turned_page_maps_a_shown_point_back_from_the_far_corner() {
    let page = PageInfo { width: 300.0, height: 400.0, label: String::new(), crop: [0.0, 0.0, 300.0, 400.0], rotation: 0 };
    // User space runs up from the page's foot, so a point near the top of the turned page sits near the foot.
    assert_eq!(unturned_point(&page, 180, Point::new(10.0, 20.0)), [290.0, 20.0]);
    assert_eq!(unturned_point(&page, 0, Point::new(10.0, 20.0)), [10.0, 380.0]);
}
