//! Prepare a form: Escape drops the selection, Escape during a marquee restores the selection it
//! started from, and the selected field's corner handle resizes it.

use crate::support::AppHarness as _;
use egui::Pos2;
use egui_kittest::Harness;
use pdfcraft_ui_egui::PdfCraftApp;

fn harness() -> Harness<'static, PdfCraftApp> {
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_eframe(move |cc| {
        crate::support::install_runtime(&cc.egui_ctx);
        let mut app = crate::control::new_app();
        app.set_option(&egui::Context::default(), "language", "en").unwrap();
        app.open_bytes(&egui::Context::default(), "form.pdf", None, include_bytes!("../data/form.pdf").to_vec()).unwrap();
        app.set_option(&egui::Context::default(), "zoom", "150").unwrap();
        app
    });
    crate::support::settle(&mut h);
    h
}

/// Points per screen point, and page 1's height in points.
fn scale(h: &Harness<'static, PdfCraftApp>) -> (f32, f32) {
    let s = h.state();
    let height = s.session.get(s.views[0].id).unwrap().info.pages[0].height;
    (s.views[0].page_screen_rect(0).expect("on screen").width() / 300.0, height)
}

/// A point on page 1 at (x, y) points from its top-left.
fn at(h: &Harness<'static, PdfCraftApp>, x: f32, y: f32) -> Pos2 {
    let r = h.state().views[0].page_screen_rect(0).expect("on screen");
    r.min + egui::vec2(x, y) * scale(h).0
}

/// The screen position of user-space point (`x`, `y`) on page 1.
fn user_at(h: &Harness<'static, PdfCraftApp>, x: f64, y: f64) -> Pos2 {
    at(h, x as f32, scale(h).1 - y as f32)
}

fn press_and_move(h: &mut Harness<'static, PdfCraftApp>, a: Pos2, b: Pos2) {
    h.hover_at(a);
    h.run_steps(1);
    h.drag_at(a);
    h.run_steps(1);
    for k in 1..=4 {
        h.hover_at(a + (b - a) * (k as f32 / 4.0));
        h.run_steps(1);
    }
}

fn drag(h: &mut Harness<'static, PdfCraftApp>, a: Pos2, b: Pos2) {
    press_and_move(h, a, b);
    h.drop_at(b);
    h.run_steps(4);
}

fn selected(h: &Harness<'static, PdfCraftApp>) -> Option<String> {
    h.state().views[0].session.prepare.selected.as_ref().map(|s| s.0.clone())
}

fn rect_of(h: &Harness<'static, PdfCraftApp>, name: &str) -> [f64; 4] {
    let s = h.state();
    s.session.get(s.views[0].id).unwrap().form.iter().find(|f| f.name == name).unwrap().widgets[0].rect
}

/// A new text field, Text1, drawn in the empty lower part of the page and selected.
fn with_new_field() -> Harness<'static, PdfCraftApp> {
    let mut h = harness();
    assert!(h.execute("form.add.text"));
    h.run_steps(2);
    let (a, b) = (at(&h, 40.0, 300.0), at(&h, 200.0, 322.0));
    drag(&mut h, a, b);
    h.run_steps(2);
    assert_eq!(selected(&h).as_deref(), Some("Text1"));
    h
}

#[test]
fn escape_drops_the_selected_field_and_then_is_the_apps() {
    let mut h = with_new_field();
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert_eq!(selected(&h), None);
    assert!(h.state().views[0].session.prepare.also.is_empty());
    // With nothing selected, Escape leaves the form as it was.
    let r = rect_of(&h, "Text1");
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert_eq!((selected(&h), rect_of(&h, "Text1")), (None, r));
}

/// A Shift marquee adds to the selection it starts from; Escape before the release restores that
/// selection, without the field the marquee had reached.
#[test]
fn escape_during_a_marquee_restores_the_selection_it_started_from() {
    let mut h = with_new_field();
    let other = {
        let s = h.state();
        let doc = s.session.get(s.views[0].id).unwrap();
        let field =
            doc.form.iter().find(|f| f.name != "Text1" && f.widgets.first().is_some_and(|w| w.page == Some(0))).expect("another field on page 1");
        field.widgets[0].rect
    };
    let (a, b) = (user_at(&h, other[0] - 4.0, other[1] - 4.0), user_at(&h, other[2] + 4.0, other[3] + 4.0));
    let shift = egui::Modifiers::SHIFT;
    h.hover_at(a);
    h.event(egui::Event::ModifiersChanged(shift));
    h.run_steps(1);
    h.event(egui::Event::PointerButton { pos: a, button: egui::PointerButton::Primary, pressed: true, modifiers: shift });
    h.run_steps(1);
    for k in 1..=4 {
        h.hover_at(a + (b - a) * (k as f32 / 4.0));
        h.run_steps(1);
    }
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    h.event(egui::Event::PointerButton { pos: b, button: egui::PointerButton::Primary, pressed: false, modifiers: shift });
    h.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
    h.run_steps(3);
    assert_eq!(selected(&h).as_deref(), Some("Text1"), "the cancelled marquee keeps the field selected");
    assert!(h.state().views[0].session.prepare.also.is_empty(), "and adds nothing it reached");
}

#[test]
fn the_fields_context_menu_deletes_it() {
    let mut h = with_new_field();
    let r = rect_of(&h, "Text1");
    let middle = user_at(&h, (r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0);
    h.hover_at(middle);
    h.run_steps(1);
    h.event(egui::Event::PointerButton { pos: middle, button: egui::PointerButton::Secondary, pressed: true, modifiers: egui::Modifiers::NONE });
    h.event(egui::Event::PointerButton { pos: middle, button: egui::PointerButton::Secondary, pressed: false, modifiers: egui::Modifiers::NONE });
    h.run_steps(2);
    egui_kittest::kittest::Queryable::get_by_label(&h, "Delete").click();
    h.run_steps(3);
    let s = h.state();
    assert!(s.session.get(s.views[0].id).unwrap().form.iter().all(|f| f.name != "Text1"), "the field is gone");
    assert_eq!(selected(&h), None);
}

#[test]
fn the_selected_fields_corner_handle_resizes_it() {
    let mut h = with_new_field();
    let before = rect_of(&h, "Text1");
    let k = scale(&h).0;
    // The bottom-right corner: user (x1, y0).
    let corner = user_at(&h, before[2], before[1]);
    drag(&mut h, corner, corner + egui::vec2(30.0 * k, 0.0));
    let after = rect_of(&h, "Text1");
    assert!((after[0] - before[0]).abs() < 0.5, "the left edge stays: {before:?} → {after:?}");
    assert!((after[2] - before[2] - 30.0).abs() < 2.0, "30 points wider: {before:?} → {after:?}");
    assert_eq!(selected(&h).as_deref(), Some("Text1"));
}
