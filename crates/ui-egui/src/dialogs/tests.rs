use std::cell::Cell;
use std::rc::Rc;

use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use crate::{Dialog, PdfCraftApp};
use pdfcraft_engine::{Edit, PageOrientation, PageParity};

fn rotation_dialog() -> Harness<'static, PdfCraftApp> {
    let mut h = Harness::builder().with_size(egui::vec2(1200.0, 900.0)).build_eframe(|_| {
        let mut app = PdfCraftApp::new();
        app.run_inline = true;
        app.set_option("language", "en").unwrap();
        let bytes = app.session.create_blank(200.0, 300.0, 6).unwrap();
        app.open_bytes("rotate.pdf", None, bytes.to_vec()).unwrap();
        assert!(app.apply_edit(Edit::RotatePages { pages: vec![3], degrees: 90 }));
        app.run_command("page.rotate_dialog");
        app
    });
    h.run_steps(4);
    assert_eq!(h.state().dialog, Some(Dialog::RotatePages));
    h
}

fn page_rotations(app: &PdfCraftApp) -> Vec<u16> {
    let (_, id) = app.active_ids().unwrap();
    app.session.get(id).unwrap().info.pages.iter().map(|page| page.rotation).collect()
}

fn choose_rotation_option(h: &mut Harness<'_, PdfCraftApp>, shown: &str, chosen: &str) {
    h.query_all_by_role(Role::ComboBox).find(|node| node.value().as_deref() == Some(shown)).expect(shown).click();
    h.run_steps(2);
    h.get_by_label(chosen).click();
    h.run_steps(3);
}

#[test]
fn rotate_pages_applies_direction_range_and_filters() {
    let mut h = rotation_dialog();
    for (shown, chosen) in [
        ("Clockwise 90 degrees", "Counterclockwise 90 degrees"),
        ("Even and Odd Pages", "Even Pages Only"),
        ("Landscape and Portrait Pages", "Portrait Pages"),
    ] {
        choose_rotation_option(&mut h, shown, chosen);
    }
    h.get_by_role_and_label(Role::RadioButton, "From").click();
    h.run_steps(2);
    assert_eq!(h.state().rotate_draft.which, 2);
    let range = &mut h.state_mut().rotate_draft;
    range.from = 2;
    range.to = 5;
    h.run_steps(2);

    h.get_by_label("OK").click();
    h.run_steps(2);

    assert_eq!(h.state().dialog, None);
    // Page 4 is landscape, page 6 is outside the range and the odd pages are filtered out.
    assert_eq!(page_rotations(h.state()), [0, 270, 0, 90, 0, 0]);
}

#[test]
fn cancelling_rotate_pages_leaves_the_document_untouched() {
    let mut h = rotation_dialog();
    for (shown, chosen) in
        [("Clockwise 90 degrees", "180 degrees"), ("Even and Odd Pages", "Odd Pages Only"), ("Landscape and Portrait Pages", "Landscape Pages")]
    {
        choose_rotation_option(&mut h, shown, chosen);
    }
    let draft = &h.state().rotate_draft;
    assert_eq!(draft.degrees, 180);
    assert_eq!(draft.parity, PageParity::Odd);
    assert_eq!(draft.orientation, PageOrientation::Landscape);
    h.get_by_label("Cancel").click();
    h.run_steps(2);

    assert_eq!(h.state().dialog, None);
    assert_eq!(page_rotations(h.state()), [0, 0, 0, 90, 0, 0]);
}

#[test]
fn preferences_scroll_preserves_disabled_animation() {
    for animated in [false, true] {
        let scroll = Rc::new(Cell::new(false));
        let requested = scroll.clone();
        let mut h = Harness::builder().with_size(egui::vec2(600.0, 400.0)).with_step_dt(1.0 / 60.0).build_ui(move |ui| {
            super::preferences_scroll(ui, 200.0, |ui| {
                ui.add_space(1000.0);
                let target = ui.label("Scroll target");
                if requested.replace(false) {
                    ui.scroll_to_rect(target.rect, Some(egui::Align::BOTTOM));
                }
                ui.add_space(300.0);
            });
        });
        h.ctx.all_styles_mut(|style| {
            style.scroll_animation = if animated { egui::style::ScrollAnimation::default() } else { egui::style::ScrollAnimation::none() };
        });
        h.run_steps(4);
        let before = h.get_by_label("Scroll target").rect().top();
        scroll.set(true);
        h.run_steps(4);
        let early = h.get_by_label("Scroll target").rect().top();
        h.run_steps(20);
        let settled = h.get_by_label("Scroll target").rect().top();
        assert!((before - settled).abs() > 50.0, "the target must scroll: {before} -> {settled}");
        assert_eq!((early - settled).abs() > 1.0, animated, "animated: {animated}, early: {early}, settled: {settled}");
    }
}
