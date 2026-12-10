//! The home screen's tool grid lays its tiles out square.

use super::*;

#[test]
fn tool_tiles_are_square() {
    let tools = Tools(4);
    assert!(matches!(tools.size_hint(0), SizeHint::Aspect(a) if a == 1.0));
    assert!(matches!(tools.size_hint(3), SizeHint::Aspect(a) if a == 1.0));
}
