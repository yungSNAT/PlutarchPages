//! Argument checks that the tool tests elsewhere don't reach: each call names one bad argument
//! and expects the tool to refuse it with a clear message.

use super::*;

/// The tool's refusal, which must name the bad argument rather than fail on something else.
fn refused(a: &mut Automation, tool: &str, args: Value) -> String {
    match a.call(tool, &args) {
        Err(e) => e.to_string(),
        Ok(c) => panic!("{tool} {args} should fail: {c:?}"),
    }
}

/// One 200 × 200 page showing a 1 × 1 grey image, drawn 50 points square.
fn image_page() -> Vec<u8> {
    let content = "q 50 0 0 50 20 20 cm /Im1 Do Q";
    pdfcraft_testkit::Pdf::new()
        .obj("<< /Type /Catalog /Pages 2 0 R >>")
        .obj("<< /Type /Pages /Kids [3 0 R] /Count 1 >>")
        .obj("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << /XObject << /Im1 5 0 R >> >> >>")
        .stream("", content)
        .stream("/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", [0x80u8])
        .build()
}

#[test]
fn default_and_wall_clock_builders_make_a_working_automation() {
    let mut a = Automation::default().with_wall_clock(|| 1_700_000_000, || 0);
    let doc = search_document(&mut a, 1);
    assert_eq!(json(&mut a, "doc_list", json!({}))["documents"][0]["doc"], json!(doc.0));
}

#[test]
fn comment_geometry_that_is_not_points_is_refused() {
    let mut a = Automation::new();
    let doc = search_document(&mut a, 1).0;
    let e = refused(&mut a, "comment_add", json!({ "doc": doc, "page": 1, "type": "highlight", "quads": [[1, 2, 3]] }));
    assert!(e.contains("quads must be arrays of 8 numbers"), "{e}");
    let e = refused(&mut a, "comment_add", json!({ "doc": doc, "page": 1, "type": "ink", "strokes": [[[1]]] }));
    assert!(e.contains("strokes must be an array"), "{e}");
    let e = refused(&mut a, "comment_add", json!({ "doc": doc, "page": 1, "type": "polygon", "points": [[1, 2], [3]] }));
    assert!(e.contains("polygon needs `points`"), "{e}");

    json(&mut a, "comment_add", json!({ "doc": doc, "page": 1, "type": "oval", "rect": [10, 10, 80, 60] }));
    let e = refused(&mut a, "comment_edit", json!({ "doc": doc, "page": 1, "index": 1, "points": [[1, 2], "x"] }));
    assert!(e.contains("points must be an array of [x, y] points"), "{e}");
}

#[test]
fn an_attachment_with_an_unknown_icon_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("note.txt");
    std::fs::write(&file, b"attached").unwrap();
    let mut a = Automation::new();
    let doc = search_document(&mut a, 1).0;
    let e = refused(&mut a, "comment_add", json!({ "doc": doc, "page": 1, "type": "attachment", "at": [10, 10], "path": file, "icon": "Balloon" }));
    assert!(e.contains("unknown icon \"Balloon\""), "{e}");
}

#[test]
fn camera_clean_and_image_edit_refuse_unknown_names() {
    let mut a = Automation::new();
    let doc = search_document(&mut a, 1).0;
    let corners = [10, 10, 190, 10, 190, 290, 10, 290];
    let e = refused(&mut a, "page_enhance_camera", json!({ "doc": doc, "page": 1, "corners": corners, "mode": "sepia" }));
    assert!(e.contains("unknown mode \"sepia\""), "{e}");

    let id = a.session.open("image.pdf", None, Arc::new(image_page()), None).unwrap().0;
    let listed = json(&mut a, "page_images", json!({ "doc": id, "page": 1 }));
    assert_eq!(listed["count"], 1, "{listed}");
    let e = refused(&mut a, "image_edit", json!({ "doc": id, "page": 1, "image": 1, "action": "melt" }));
    assert!(e.contains("unknown action \"melt\""), "{e}");
}

#[test]
fn form_tools_refuse_bad_widths_and_moves_and_accept_every_choice_flag() {
    let mut a = Automation::new();
    let doc = search_document(&mut a, 1).0;
    let e = refused(
        &mut a,
        "form_add_field_table",
        json!({ "doc": doc, "page": 1, "rect": [20, 20, 180, 120], "rows": 2, "columns": 2, "widths": ["wide", 1] }),
    );
    assert!(e.contains("widths must be an array of numbers"), "{e}");

    json(&mut a, "form_add_field", json!({ "doc": doc, "page": 1, "type": "text", "rect": [20, 20, 180, 42], "name": "Qty" }));
    let flags = json!({ "sort": true, "editable": true, "multi_select": true, "commit_immediately": true, "radios_in_unison": true });
    // Whether the field takes them or not, every flag name is one the tool knows.
    if let Err(e) = a.call("form_set_props", &json!({ "doc": doc, "field": "Qty", "flags": flags })) {
        assert!(!e.to_string().contains("unknown flag"), "{e}");
    }

    let e = refused(&mut a, "form_calculation_order", json!({ "doc": doc, "field": "Qty", "move": "later" }));
    assert!(e.contains("is not a calculated field"), "{e}");
    let e = refused(&mut a, "form_calculation_order", json!({ "doc": doc, "field": "Qty", "move": "sideways" }));
    assert!(e.contains("move must be earlier or later"), "{e}");
}

#[test]
fn layer_blank_page_and_batch_arguments_are_checked() {
    let mut a = Automation::new();
    let doc = search_document(&mut a, 1).0;
    // The tool schema requires `layer`; the tool itself still refuses a call without it.
    let e = a.layer_set(&Args(&json!({ "doc": doc, "visible": false }))).unwrap_err().to_string();
    assert!(e.contains("missing argument layer"), "{e}");
    let e = refused(&mut a, "page_insert_blank", json!({ "doc": doc, "at": 1, "width": 0 }));
    assert!(e.contains("width and height must be between 1 and 14400 points"), "{e}");

    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out");
    let e = refused(&mut a, "doc_batch", json!({ "steps": ["convert"], "dpi": 300, "paths": [dir.path()], "out_dir": out }));
    assert!(e.contains("dpi/language/skip_text_pages settings need the ocr step"), "{e}");
}

#[test]
fn ocr_region_needs_exactly_one_page_and_a_known_language_is_kept() {
    let mut a = Automation::new();
    let language = pdfcraft_engine::ocr::LANGUAGES[0].0;
    let settings = a.ocr_settings(&Args(&json!({ "language": language }))).unwrap();
    assert_eq!(settings.language, language);

    let doc = search_document(&mut a, 2).0;
    for tool in ["ocr_recognize", "ocr_words"] {
        let e = refused(&mut a, tool, json!({ "doc": doc, "pages": [1, 2], "region": [0, 0, 50, 50] }));
        assert!(e.contains("region reads one page"), "{tool}: {e}");
    }
}

#[test]
fn optimising_keeps_a_named_group_4_mono_compression() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = Automation::new();
    let doc = search_document(&mut a, 1).0;
    for name in ["ccitt_g4", "ccitt", "g4"] {
        let path = dir.path().join(format!("{name}.pdf"));
        let out = json(&mut a, "doc_optimize", json!({ "doc": doc, "path": path, "mono": { "compression": name } }));
        assert!(path.is_file(), "{name}: {out}");
    }
}
