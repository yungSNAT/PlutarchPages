//! The old bar's dock sides and the picker's colour as the bar stores it.

use super::*;

#[test]
fn an_old_bar_docked_right_or_bottom_keeps_its_side() {
    assert_eq!(migrate_legacy(&serde_json::json!({ "dock": "right" })).1, Some(DockSide::End));
    assert_eq!(migrate_legacy(&serde_json::json!({ "dock": "bottom" })).1, Some(DockSide::Bottom));
}

#[test]
fn a_picked_colour_keeps_its_channels() {
    assert_eq!(from_srgba(Srgba::rgb(0.25, 0.5, 1.0)), [0.25, 0.5, 1.0]);
}
