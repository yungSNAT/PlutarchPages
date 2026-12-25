// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! PlutarchPages' own tests of the parent module, kept apart from upstream's so upstream merges
//! leave its file alone (PATCHES.md, 'Merging upstream').

use super::*;

#[test]
fn crop_drag_survives_bounds_that_round() {
    // 6.1 - 0.1 rounds to 6.0, and 6.1 - 6.0 is then just below 0.1.
    let (low, high) = (0.1_f32, 6.1_f32);
    assert!(high - (high - low) < low);
    for bounds in [
        Rect::from_min_max(Pos2::new(low, 0.0), Pos2::new(high, 100.0)),
        Rect::from_min_max(Pos2::new(0.0, low), Pos2::new(100.0, high)),
        Rect::from_min_max(Pos2::new(low, low), Pos2::new(high, high)),
    ] {
        for drag in [
            Rect::from_min_max(Pos2::new(-5.0, -5.0), Pos2::new(50.0, 50.0)),
            Rect::from_min_max(Pos2::new(3.0, 3.0), Pos2::new(3.0, 3.0)),
            Rect::from_min_max(Pos2::new(50.0, 50.0), Pos2::new(60.0, 60.0)),
        ] {
            let kept = clamp_crop(bounds, drag);
            assert!(kept.min.x >= bounds.min.x && kept.min.y >= bounds.min.y, "{kept:?}");
            assert!(kept.max.x <= bounds.max.x && kept.max.y <= bounds.max.y, "{kept:?}");
            assert!(kept.min.x <= kept.max.x && kept.min.y <= kept.max.y, "{kept:?}");
        }
    }
}

#[test]
fn more_than_max_outlines_still_frames_the_selected_image() {
    let mut ops = String::new();
    for i in 0..=MAX_OUTLINES {
        let x = (i % 20) * 10 + 10;
        let y = (i / 20) * 10 + 10;
        ops.push_str(&format!("q 8 0 0 8 {x} {y} cm /Im0 Do Q\n"));
    }
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Resources << /XObject << /Im0 5 0 R >> >> /Contents 4 0 R >>".to_string(),
        format!("<< /Length {} >>\nstream\n{ops}\nendstream", ops.len()),
        "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length 1 >>\nstream\n\0\nendstream"
            .to_string(),
    ];
    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (i, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend_from_slice(format!("{} 0 obj\n{object}\nendobj\n", i + 1).as_bytes());
    }
    let xref = pdf.len();
    pdf.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for offset in offsets {
        pdf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
    }
    pdf.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1).as_bytes());

    let mut session = pdfcraft_engine::Session::new();
    let id = session.open("many.pdf", None, pdf.into(), None).expect("open");
    let (images, info) = {
        let doc = session.get(id).expect("doc");
        (doc.page_images(0), doc.info.clone())
    };
    assert!(images.len() > MAX_OUTLINES);
    let mut view = DocView::new(id, &info, crate::canvas::ViewDefaults::default());
    view.image_selection = Some(ImageSelection::at(0, 0));
    let xf = PageXform { rect: Rect::from_min_size(Pos2::ZERO, egui::vec2(300.0, 300.0)), rot: 0, pw: 300.0, ph: 300.0 };
    let ptr = PagePointer::default();
    let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(320.0, 320.0)).with_accessibility_check(false).build_ui_state(
        move |ui, (session, view, images): &mut (pdfcraft_engine::Session, DocView, Vec<pdfcraft_engine::PageImage>)| {
            let doc = session.get(id).expect("doc");
            let resp = ui.allocate_response(egui::vec2(300.0, 300.0), egui::Sense::click_and_drag());
            let cx = ImageCx { ui, resp: &resp, xf: &xf, ptr: &ptr, page: 0, doc, info: &info, press: PagePress::Free, gate: false };
            let _ = image_input(&cx, images, view);
        },
        (session, view, images),
    );
    h.run_steps(1);
    let framed = h.output().shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Rect(r) if r.stroke == Stroke::new(0.75, ACCENT)));
    assert!(framed, "selected image stays framed when boxes exceed MAX_OUTLINES");
}
