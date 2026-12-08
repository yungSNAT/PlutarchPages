//! Coverage tests for canvas find rotation/fallback and text-layer cache edge cases.

use super::*;

fn sample_doc_view(pages: usize) -> DocView {
    let page = pdfcraft_render::PageInfo { width: 300.0, height: 400.0, label: String::new(), crop: [0.0, 0.0, 300.0, 400.0], rotation: 0 };
    let info = DocInfo { pages: vec![page; pages], ..Default::default() };
    DocView::new(DocId(1), &info, ViewDefaults::default(), false)
}

fn page_text_with_glyph(text: &str, rect: [f32; 4]) -> Arc<pdfcraft_render::PageText> {
    let [x0, y0, x1, y1] = rect;
    let quad = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
    let glyphs: Vec<_> = text.chars().map(|c| pdfcraft_render::TextGlyph { text: c.to_string(), rect, quad, direction: [1.0, 0.0] }).collect();
    let n = glyphs.len();
    Arc::new(pdfcraft_render::PageText { glyphs, line_of: vec![0; n], space_before: vec![false; n], truncated: false })
}

#[test]
fn find_go_to_match_oob_and_rotations_and_nan_fallback() {
    let mut v = sample_doc_view(2);
    v.session.texts.insert(0, page_text_with_glyph("hello", [20.0, 40.0, 60.0, 52.0]));
    v.open_find();
    v.find.as_mut().unwrap().query = "hello".to_string();
    v.rerun_find();

    // Out-of-bounds index is a no-op.
    v.go_to_match(999);

    // Rotations 90, 180, 270 exercise all match_centre branches.
    for rot in [90u16, 180, 270, 0] {
        v.view.rotation = rot;
        v.go_to_match(0);
    }

    // NaN x-coordinate triggers flash_match fallback with finite y.
    v.session.texts.insert(0, page_text_with_glyph("hello", [f32::NAN, 40.0, 60.0, 52.0]));
    v.rerun_find();
    v.go_to_match(0);

    // Non-finite y-coordinate triggers the final view.go_to(page) fallback.
    v.session.texts.insert(0, page_text_with_glyph("hello", [f32::NAN, f32::NAN, 60.0, 52.0]));
    v.rerun_find();
    v.go_to_match(0);
}

#[test]
fn cache_page_changed_and_retain_text_layers() {
    let mut v = sample_doc_view(40);
    v.session.text.selection = Some(craft::pages::ui::TextSelection::new(0, craft::pages::ui::TextSpan::run(0, 0, 1)));
    v.page_changed(0);
    assert!(v.session.text.selection.is_none());

    for p in 0..38 {
        v.session.texts.insert(p, page_text_with_glyph("needle", [10.0, 10.0, 30.0, 20.0]));
    }
    v.open_find();
    v.find.as_mut().unwrap().query = "needle".to_string();
    v.rerun_find();
    if let Some(f) = v.find.as_mut() {
        f.case_query.clear();
    }
    let session = pdfcraft_engine::Session::new();
    v.want_text(&session, &[0], &[]);
    assert!(v.session.texts.len() <= 38);
}
