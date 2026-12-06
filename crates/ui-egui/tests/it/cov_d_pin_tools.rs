//! Pin tools to Home: a press on a row's Pin button pins that tool and the row then reads Pinned.

use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

#[test]
fn pressing_pin_in_the_dialog_pins_the_tool_and_the_row_says_so() {
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 1000.0)).build_eframe(|cc| {
        crate::support::install_runtime(&cc.egui_ctx);
        let mut app = crate::support::inline_app();
        app.set_option(&egui::Context::default(), "language", "en").unwrap();
        app
    });
    h.run_steps(4);
    h.get_by_label("Pin a tool…").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Dialog, "Pin tools to Home");
    assert!(h.state().pinned_tools.is_empty());
    assert!(h.query_by_label("Pinned").is_none());

    h.get_all_by_label("Pin").next().expect("a row to pin").click();
    h.run_steps(3);
    assert_eq!(h.state().pinned_tools.len(), 1, "the pressed row's tool is pinned");
    let pinned = h.state().pinned_tools[0].clone();
    assert!(h.state().is_tool_pinned(&pinned));
    h.get_by_label("Pinned");

    // Pressing it again unpins it.
    h.get_by_label("Pinned").click();
    h.run_steps(3);
    assert!(h.state().pinned_tools.is_empty());
}
