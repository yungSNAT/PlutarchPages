//! Marquee Zoom (View ▸ Zoom ▸ Marquee Zoom): a rectangle dragged on a page zooms the view in on it.

use egui::{Event, Modifiers, PointerButton, Pos2, vec2};
use egui_kittest::Harness;
use pdfcraft_ui_egui::{PdfCraftApp, QuickTool};

use crate::support::input::one_frame;

fn harness() -> Harness<'static, PdfCraftApp> {
    let bytes = crate::support::fixtures::pdf_pages(2);
    let mut h = Harness::builder().with_size(egui::vec2(1400.0, 900.0)).build_eframe(move |cc| {
        crate::support::install_runtime(&cc.egui_ctx);
        let mut app = crate::control::new_app();
        app.set_option(&egui::Context::default(), "language", "en").unwrap();
        app.set_option(&egui::Context::default(), "left", "closed").unwrap();
        app.open_bytes(&egui::Context::default(), "survey.pdf", None, bytes).expect("opens");
        app
    });
    crate::support::settle(&mut h);
    h
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }
}

#[test]
fn a_marquee_dragged_on_the_page_zooms_in_on_it() {
    let mut h = harness();
    crate::support::fire_menu(&mut h, "view.marquee_zoom");
    h.run_steps(2);
    assert!(matches!(h.state().quick_tool, QuickTool::MarqueeZoom));
    let before = h.state().views[0].zoom();
    let page = h.state().views[0].visible_page_rects().first().map(|(_, r)| *r).expect("a page is shown");
    let (a, b) = (page.center() - vec2(60.0, 40.0), page.center() + vec2(60.0, 40.0));
    one_frame(&mut h, [Event::PointerMoved(a)]);
    one_frame(&mut h, [button(a, true)]);
    for i in 1..=6 {
        one_frame(&mut h, [Event::PointerMoved(a + (b - a) * (i as f32 / 6.0))]);
    }
    one_frame(&mut h, [button(b, false)]);
    crate::support::settle(&mut h);
    let after = h.state().views[0].zoom();
    assert!(after > before * 2.0, "a 120 by 80 point marquee zooms well in: {before} to {after}");
}
