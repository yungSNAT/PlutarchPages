//! `fit_line` when not even one character fits beside the ellipsis.

use super::fit_line;

#[test]
fn a_line_with_no_room_for_any_character_is_an_ellipsis_or_nothing() {
    // Every text is too wide except the ellipsis on its own.
    let width = |s: &str| if s == "\u{2026}" { 1.0 } else { 100.0 };
    assert_eq!(fit_line("abc", 5.0, width), "\u{2026}");
    assert_eq!(fit_line("abc", 0.5, width), "", "not even the ellipsis fits");
}
