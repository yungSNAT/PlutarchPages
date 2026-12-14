//! The Header & Footer lists, Insert Date, the even-pages range, and the printer-marks arms that
//! only a direct call reaches (printer marks have a dialog of their own).

use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

use super::*;

fn marks(kind: MarkKind) -> Harness<'static, PdfCraftApp> {
    let mut app = PdfCraftApp::new();
    app.run_inline = true;
    app.set_option("language", "en").unwrap();
    let bytes = app.session.create_blank(200.0, 300.0, 3).unwrap();
    app.open_bytes("marks.pdf", None, bytes.to_vec()).unwrap();
    let mut h = Harness::builder().with_size(egui::vec2(900.0, 1100.0)).with_accessibility_check(false).build_ui_state(
        move |ui, app: &mut PdfCraftApp| {
            let t = Tokens::get(ui.ctx());
            body(ui, app, &t, kind);
        },
        app,
    );
    h.run_steps(3);
    h
}

#[test]
fn header_footer_lists_even_pages_and_insert_date() {
    let mut h = marks(MarkKind::HeaderFooter);
    let lists = h.query_all_by_role(Role::ComboBox).count();
    assert!(lists >= 3, "the page subset, page number format and date format lists");
    for i in 0..lists {
        h.query_all_by_role(Role::ComboBox).nth(i).unwrap().click();
        h.run_steps(2);
        h.query_all_by_role(Role::ComboBox).nth(i).unwrap().click();
        h.run_steps(2);
    }
    h.state_mut().marks_draft.range.subset = Subset::Even;
    h.run_steps(2);
    assert!(h.query_by_label("Even pages only").is_some() || h.query_all_by_label_contains("Even pages only").count() > 0);

    let focused = h.state().marks_draft.focused_box;
    let before = h.state().marks_draft.hf.text[focused].len();
    h.get_by_label("Insert Date").click();
    h.run_steps(2);
    assert!(h.state().marks_draft.hf.text[focused].len() > before);
}

#[test]
fn printer_marks_through_the_marks_dialog() {
    let h = marks(MarkKind::PrinterMarks);
    assert!(h.query_by_label("Add printer marks").is_some() || h.query_all_by_label_contains("printer marks").count() > 0);
    let d = MarksDraft::default();
    assert!(matches!(edit(&d, MarkKind::PrinterMarks, 3), Edit::AddPrinterMarks { .. }));
}

#[test]
fn a_watermark_not_fitted_keeps_its_font_size() {
    let mut d = MarksDraft::default();
    d.wm.text = "DRAFT".into();
    d.wm.font_size = 40.0;
    d.fit = false;
    let made = edit(&d, MarkKind::Watermark, 3);
    assert!(matches!(&made, Edit::AddWatermark { settings, .. } if settings.font_size == 40.0), "{made:?}");
}
