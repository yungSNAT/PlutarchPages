//! Coverage tests for page_menu rows, field arrangement submenus, and link rows.

use egui_kittest::kittest::Queryable;
use pdfcraft_engine::{FormField, FormFieldKind, FormWidget};

use super::*;

fn sample_view() -> DocView {
    let page = pdfcraft_render::PageInfo { width: 300.0, height: 400.0, label: String::new(), crop: [0.0, 0.0, 300.0, 400.0], rotation: 0 };
    let info = pdfcraft_render::DocInfo { pages: vec![page], ..Default::default() };
    DocView::new(pdfcraft_engine::DocId(1), &info, crate::canvas::ViewDefaults::default(), false)
}

fn sample_field(name: &str, rect: [f64; 4]) -> FormField {
    FormField {
        name: name.into(),
        obj: pdfcraft_cos::ObjRef::new(4, 0),
        kind: FormFieldKind::Text,
        value: Vec::new(),
        default: Vec::new(),
        flags: 0,
        max_len: None,
        options: Vec::new(),
        selected: Vec::new(),
        single_value_is_array: false,
        da: String::new(),
        quadding: 0,
        tooltip: None,
        widgets: vec![FormWidget {
            mouse_up_script: None,
            mouse_down: false,
            obj: pdfcraft_cos::ObjRef::new(4, 0),
            page: Some(0),
            rect,
            on_state: None,
            state: None,
            tab: 0,
            locked: false,
            hidden: false,
            read_only: false,
            rotation: 0,
            caption: None,
            list: None,
            round: false,
        }],
        actions: Default::default(),
        button: None,
    }
}

#[test]
fn page_menu_field_rows_link_rows_and_show_rows_render_and_dispatch() {
    let form = std::sync::Arc::new(vec![sample_field("f1", [10.0, 10.0, 90.0, 30.0]), sample_field("f2", [120.0, 50.0, 220.0, 80.0])]);
    let mut v = sample_view();
    v.session.prepare.also = vec![("f2".to_string(), 0)];
    let anchor = ("f1".to_string(), 0usize);
    let others = vec![("f2".to_string(), 0usize)];

    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(500.0, 700.0)).build_ui(|ui| {
        let mut pick = PageMenuPick::default();
        field_rows(ui, &mut v, &form, true, "f1".to_string(), 0, &mut pick);
        arrange_row(ui, &mut v, &form, &anchor, &others, crate::prepare::Arrange::AlignLeft, "Left", true);
        link_rows(ui, &mut v, true, 0, 0);
        show_rows(
            ui,
            vec![
                PageMenuRow::Icons(vec![(IconId::new("rotate_cw"), "Rotate right".to_string(), true, PageMenuAction::RotateCW)]),
                PageMenuRow::Separator,
                PageMenuRow::Item {
                    label: "Rotate clockwise".to_string(),
                    enabled: true,
                    pick: RowPick::Page(PageMenuAction::RotateCW),
                    chord_of: Some("page.rotate"),
                },
            ],
            &mut pick,
        );
    });
    h.run_steps(2);
    for label in ["Align", "Distribute", "Set Fields to Same Size"] {
        if let Some(node) = h.query_all_by_label(label).next() {
            node.hover();
        }
        h.run_steps(2);
        if let Some(node) = h.query_all_by_label(label).next() {
            node.click();
        }
        h.run_steps(2);
    }
    for label in ["Left", "Rotate right", "Properties…", "Delete", "Remove all links"] {
        let count = h.query_all_by_label(label).count();
        for idx in 0..count {
            if let Some(node) = h.query_all_by_label(label).nth(idx) {
                node.click();
            }
            h.run_steps(1);
        }
    }
}
