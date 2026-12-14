//! The button order used when the app draws its own title bar.

#[test]
fn the_app_drawn_title_bar_always_has_a_button() {
    // GNOME's setting where `gsettings` has it, otherwise minimise, maximise and close.
    let layout = super::button_layout();
    assert!(!layout.left.is_empty() || !layout.right.is_empty(), "{layout:?}");
}
