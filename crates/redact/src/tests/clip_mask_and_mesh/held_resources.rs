use super::held_data::{BOXED, SH0, axial, bars, ramp};
use super::*;

/// A glyph description may draw anywhere: ahead of the mark here, over no advance at all.
#[test]
fn a_type3_glyph_drawn_beyond_its_advance_is_found() {
    let font = |bbox: &str, program: &str| {
        let font = format!(
            "<< /Type /Font /Subtype /Type3 /FontBBox [{bbox}] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 8 0 R >> \
             /Encoding << /Differences [65 /a] >> /FirstChar 65 /LastChar 65 /Widths [0] /Resources << >> >>"
        );
        one_page(b"BT /T3 30 Tf 60 96 Td (A) Tj ET", "/Font << /T3 7 0 R /F1 5 0 R >>", vec![font.into_bytes(), stream("", program.as_bytes())])
    };
    let shape = "1101.37 100 m 2900 100 l 2000 800 l h f";
    for (bbox, start) in [("0 0 3000 1000", "0 0 d0"), ("0 0 0 0", "0 0 1100 100 2900 800 d1")] {
        let mut doc = font(bbox, &format!("{start} {shape}"));
        assert_eq!(under(&mut doc, 0, &[AREA]), 1, "{start}");
        let (doc, r) = redacted(doc, &[AREA]);
        assert_eq!(r.glyphs, 1, "{start}");
        assert!(!holds(&doc, b"1101.37"), "{start}");
    }
    let (doc, r) = redacted(font("0 0 3000 1000", "0 0 0 0 900 1000 d1 0 0 899.5 1000 re f"), &[AREA]);
    assert_eq!(r.glyphs, 0, "its own box ends before the mark");
    assert!(holds(&doc, b"899.5"));
}

/// A form without resources of its own may paint with the page's patterns, though it lies apart
/// from the mark and is not read.
#[test]
fn a_form_away_from_the_mark_keeps_the_page_pattern_it_paints_with() {
    let pattern = "/Pattern << /P0 << /Type /Pattern /PatternType 2 /Shading 8 0 R >> >> /XObject << /Fm0 7 0 R >>";
    let form = stream("/Type /XObject /Subtype /Form /BBox [200 200 250 250]", b"/Pattern cs /P0 scn 200 200 50 50 re f");
    let draw = b"q /Pattern cs /P0 scn 95 98 60 20 re f Q /Fm0 Do";
    let before = one_page(draw, pattern, vec![form, axial("/Extend [true true]", "<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0.5] /N 1 >>")]);
    let (doc, r) = redacted(before.clone(), &[AREA]);
    assert_eq!((r.paths_removed, r.patterns_removed), (1, 0));
    assert_eq!(pixel(&doc, 225, 225), pixel(&before, 225, 225));
    assert_ne!(pixel(&doc, 225, 225), [255; 4]);
}

/// Only a Type 3 font may paint with the page's patterns, not any font a graphics state sets.
#[test]
fn text_in_a_font_set_by_a_graphics_state_keeps_no_pattern() {
    let state = b"<< /Type /ExtGState /Font [5 0 R 10] >>".to_vec();
    let res = "/ExtGState << /GS1 7 0 R >> /Pattern << /P0 << /Type /Pattern /PatternType 2 /Shading 8 0 R >> >>";
    let draw = b"q /Pattern cs /P0 scn 95 98 60 20 re f Q /GS1 gs BT 200 200 Td (AB) Tj ET";
    let (_, r) = redacted(one_page(draw, res, vec![state, axial("", "9 0 R"), ramp()]), &[AREA]);
    assert_eq!((r.paths_removed, r.patterns_removed, r.glyphs), (1, 1, 0));
}

/// A tiling pattern cell that borrows a shading or pattern name from the page is refused.
#[test]
fn a_lost_tiling_cell_that_borrows_page_resources_is_refused() {
    let cell = "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 80 30] /XStep 80 /YStep 30 /Resources << >>";
    let shading_res = "/Pattern << /P0 7 0 R >> /Shading << /Sh1 8 0 R >>";
    let shading_doc = one_page(b"q /Pattern cs /P0 scn 95 98 60 20 re f Q", shading_res, vec![stream(cell, b"/Sh1 sh"), axial("", "9 0 R"), bars()]);
    let mut doc = shading_doc;
    mark(&mut doc, 0, &[AREA], "");
    assert!(apply(&mut doc, None).unwrap_err().to_string().contains("uses a name only the page around it defines"));
    let pat_res = "/Pattern << /P0 7 0 R /P1 << /Type /Pattern /PatternType 2 /Shading 8 0 R >> >>";
    let mut doc = one_page(
        b"q /Pattern cs /P0 scn 95 98 60 20 re f Q",
        pat_res,
        vec![stream(cell, b"/Pattern cs /P1 scn 0 0 80 30 re f"), axial("", "9 0 R"), bars()],
    );
    mark(&mut doc, 0, &[AREA], "");
    assert!(apply(&mut doc, None).unwrap_err().to_string().contains("uses a name only the page around it defines"));
}

/// Sampled Separation tint bars under a mark go with their function; soft-mask `/TR` bars refuse;
/// rewritten forms drop `/OPI`.
#[test]
fn tint_transfer_and_opi_data_are_removed_or_refused() {
    let sep = b"<< /ShadingType 2 /ColorSpace [/Separation /Spot /DeviceGray 8 0 R] /Coords [95 0 165 0] /Extend [true true] /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >>".to_vec();
    refuses("q 85 95 200 30 re W n /Sh0 sh Q", SH0, vec![sep, bars()], &format!("a shading {MESH_REASON}"));
    let state = b"<< /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 8 0 R /TR 9 0 R >> >>".to_vec();
    let group = stream("/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Group << /S /Transparency /CS /DeviceGray >>", b"1 g 0 0 300 300 re f");
    refuses(
        "q /GS1 gs 95 98 60 20 re f Q",
        "/ExtGState << /GS1 7 0 R >>",
        vec![state, group.clone(), bars()],
        "a soft mask transfer function on a marked page holds drawing data",
    );
    let opi =
        stream("/Type /XObject /Subtype /Form /BBox [0 0 300 300] /OPI << /V13 (PRIVATECOPY) >>", b"1 0 0 rg 101.37 100 m 150 100 l 125 120 l h f");
    let (doc, _) = removes(one_page(b"/Fm0 Do", "/XObject << /Fm0 7 0 R >>", vec![opi]), b"PRIVATECOPY");
    assert!(!holds(&doc, b"101.37"));

    // Inline (direct) Type 3 stitched `/TR` holding drawing data is refused too, and reversed `/Domain`.
    let inline_state =
        b"<< /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 8 0 R /TR << /FunctionType 3 /Domain [1 0] /Bounds [] /Encode [0 1] /Functions [9 0 R] >> >> >>".to_vec();
    refuses(
        "q /GS1 gs 95 98 60 20 re f Q",
        "/ExtGState << /GS1 7 0 R >>",
        vec![inline_state, group, bars()],
        "a soft mask transfer function on a marked page holds drawing data",
    );

    // Rewritten partly redacted image drops `/OPI`.
    let img = stream(
        "/Type /XObject /Subtype /Image /Width 10 /Height 10 /BitsPerComponent 8 /ColorSpace /DeviceGray /OPI << /V13 (IMGPRIVATE) >>",
        [0x80; 100],
    );
    let before = one_page(b"q 200 0 0 30 90 95 cm /Im0 Do Q", "/XObject << /Im0 7 0 R >>", vec![img]);
    assert!(holds(&before, b"IMGPRIVATE"));
    let (doc, r) = redacted(before, &[AREA]);
    assert_eq!(r.images_cleared, 1);
    assert!(!holds(&doc, b"IMGPRIVATE") && !holds(&doc, b"/OPI") && holds(&doc, b"/Subtype /Image"));
}

#[test]
fn tiling_max_side_pattern_guard_and_inherited_type3_resources() {
    // Pattern drawn >72 pt under the first mark, <=72 pt under the second mark, and <=72 pt
    // across >=2x2 tiles outside both marks keeps max side (>72 pt) and refuses safely.
    let cell = "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 40 40] /XStep 40 /YStep 40 /Resources << >>";
    let mark2 = [200.0, 95.0, 260.0, 125.0];
    let body = b"q /Pattern cs /P0 scn 2 0 0 2 0 0 cm 48 49 20 10 re f Q q /Pattern cs /P0 scn 0.5 0 0 0.5 0 0 cm 410 200 80 40 re f Q q /Pattern cs /P0 scn 0.5 0 0 0.5 0 0 cm 400 400 100 100 re f Q";
    let mut doc = one_page(body, "/Pattern << /P0 7 0 R >>", vec![stream(cell, b"1 0 0 rg 5.37 5 m 30 5 l 15 30 l h f")]);
    mark(&mut doc, 0, &[AREA, mark2], "");
    assert!(apply(&mut doc, None).is_err());

    // Borrowed `/Properties` and `/Font` in a tiling cell are refused by `pattern_guard`.
    let props_cell = "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 40 40] /XStep 40 /YStep 40 /Resources << >>";
    let props_res = "/Pattern << /P0 7 0 R >> /Properties << /MC0 << /ActualText (PROPSECRET) >> >>";
    let mut doc = one_page(
        b"q /Pattern cs /P0 scn 95 98 60 20 re f Q q /Pattern cs /P0 scn 200 200 60 60 re f Q",
        props_res,
        vec![stream(props_cell, b"/Span /MC0 BDC 0 0 40 40 re f EMC")],
    );
    mark(&mut doc, 0, &[AREA], "");
    assert!(apply(&mut doc, None).is_err());

    let font_res = "/Pattern << /P0 7 0 R >> /Font << /F1 5 0 R >>";
    let mut doc = one_page(
        b"q /Pattern cs /P0 scn 95 98 60 20 re f Q q /Pattern cs /P0 scn 200 200 60 60 re f Q",
        font_res,
        vec![stream(props_cell, b"BT /F1 10 Tf 0 0 Td (x) Tj ET")],
    );
    mark(&mut doc, 0, &[AREA], "");
    assert!(apply(&mut doc, None).is_err());

    // Direct shading pattern lost on the page and kept in a resource-inheriting form refuses safely.
    let pat_res = "/Pattern << /P0 << /Type /Pattern /PatternType 2 /Shading 7 0 R >> >> /XObject << /Fm0 9 0 R >>";
    let form_keep = stream("/Type /XObject /Subtype /Form /BBox [200 200 260 260]", b"/Pattern cs /P0 scn 200 200 50 50 re f");
    let mut doc = one_page(b"q /Pattern cs /P0 scn 95 98 60 20 re f Q /Fm0 Do", pat_res, vec![axial("", "8 0 R"), bars(), form_keep]);
    assert!(under(&mut doc, 0, &[AREA]) > 0);
    mark(&mut doc, 0, &[AREA], "");
    let err = apply(&mut doc, None).unwrap_err().to_string();
    assert!(err.contains("outside the marks") || err.contains("written inside resources"), "{err}");
}

#[test]
fn type3_on_pages_node_finds_borrowed_resource_on_child_page() {
    let glyph = stream("", b"1000 0 d0 /X0 Do");
    let t3 = b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 7 0 R >> /Encoding << /Type /Encoding /Differences [65 /a] >> /FirstChar 65 /LastChar 65 /Widths [1000] >>".to_vec();
    let img = stream("/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray", b"\x00");
    let content = stream("", b"BT /T3 30 Tf 95 96 Td (A) Tj ET");
    // (a) `/Pages` lists `/T3` and child `/Page` has its own `/Resources` holding `/X0`.
    let page_own = b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Resources << /XObject << /X0 9 0 R >> >> /Contents 10 0 R >>".to_vec();
    let bytes = pdfcraft_testkit::Pdf::new()
        .objs(vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [8 0 R] /Count 1 /Resources << /Font << /T3 6 0 R >> >> >>".to_vec(),
            b"<< >>".to_vec(),
            b"<< >>".to_vec(),
            b"<< >>".to_vec(),
            t3.clone(),
            glyph.clone(),
            page_own,
            img.clone(),
            content.clone(),
        ])
        .build();
    let mut doc = Document::open(std::sync::Arc::new(bytes)).unwrap();
    mark(&mut doc, 0, &[AREA], "");
    assert!(apply(&mut doc, None).is_err() || !holds(&doc, b"/X0"));

    // (b) True PDF inheritance: `/Pages` carries both `/T3` and `/X0`, child `/Page` has no `/Resources`.
    let page_inh = b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 10 0 R >>".to_vec();
    let bytes = pdfcraft_testkit::Pdf::new()
        .objs(vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [8 0 R] /Count 1 /Resources << /Font << /T3 6 0 R >> /XObject << /X0 9 0 R >> >> >>".to_vec(),
            b"<< >>".to_vec(),
            b"<< >>".to_vec(),
            b"<< >>".to_vec(),
            t3,
            glyph,
            page_inh,
            img,
            content,
        ])
        .build();
    let doc = Document::open(std::sync::Arc::new(bytes)).unwrap();
    let (doc, _) = redacted(doc, &[AREA]);
    assert!(!holds(&doc, b"/X0"));
}

#[test]
fn inherited_shading_pattern_in_shifted_form_uses_selection_base() {
    // Page selects `/P0` at identity base where its Type 1 shading sits wholly inside `AREA`, then
    // draws a resource-inheriting form whose `/BBox` touches `AREA` (so it is entered) whilst its
    // `/Matrix` shifts coordinates by `+160,+110` and it paints a kept rect outside `AREA` without
    // re-selecting `/P0`. Checking at the form's CTM (`+160,+110`) would miss `AREA`.
    let place = b"<< /ShadingType 1 /ColorSpace /DeviceGray /Matrix [70 0 0 20 95 100] /Function 8 0 R >>".to_vec();
    let pat_res = "/Pattern << /P0 << /Type /Pattern /PatternType 2 /Shading 7 0 R >> >> /XObject << /Fm0 9 0 R >>";
    let form = stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Matrix [1 0 0 1 160 110]", b"40 40 50 50 re f");
    let mut doc = one_page(b"/Pattern cs /P0 scn /Fm0 Do", pat_res, vec![place, bars(), form]);
    assert!(under(&mut doc, 0, &[AREA]) > 0);
    mark(&mut doc, 0, &[AREA], "");
    let err = apply(&mut doc, None).unwrap_err().to_string();
    assert!(err.contains("shading pattern"), "{err}");
}

const DIRECT_ZIGZAG: &str = "<< /FunctionType 3 /Domain [0 1] /Bounds [0.2 0.4 0.6 0.8] /Encode [0 1 0 1 0 1 0 1 0 1] /Functions [ \
    << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> \
    << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >> \
    << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> \
    << /FunctionType 2 /Domain [0 1] /C0 [1] /C1 [0] /N 1 >> \
    << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> ] >>";

fn two_page_doc(page1_content: &[u8], page1_res: &str) -> Document {
    pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 5 0 R /Resources << {page1_res} >> >>").into_bytes(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 6 0 R >>".to_vec(),
        stream("", page1_content),
        stream("", b""),
    ])
}

#[test]
fn type3_borrowed_resource_walk_handles_duplicates_images_forms_and_direct_entries() {
    let t3 = b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 7 0 R >> /Encoding << /Type /Encoding /Differences [65 /a] >> /FirstChar 65 /LastChar 65 /Widths [1000] >>".to_vec();
    let glyph_xo = stream("", b"1000 0 d0 /X0 Do");
    let img = stream("/Type /XObject /Subtype /Image /Width 1 /Height 1 /BitsPerComponent 8 /ColorSpace /DeviceGray", b"\x00");
    let form_with_xo = stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100] /Resources << /XObject << /X0 9 0 R >> >>", b"");
    let form_no_res = stream("/Type /XObject /Subtype /Form /BBox [0 0 100 100]", b"");
    let content = stream("", b"BT /T3 30 Tf 95 96 Td (A) Tj ET");
    // Duplicate `/Kids` entry, an Image XObject, duplicate Form ref, a form without
    // `/Resources`, and a form without `/T3`.
    let mut doc = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [8 0 R 13 0 R 13 0 R] /Count 1 /Resources << /Font << /T3 6 0 R >> /XObject << /Im 9 0 R /FmA 11 0 R /FmDup 11 0 R /FmNoRes 12 0 R >> >> >>"
            .to_vec(),
        b"<< >>".to_vec(),
        b"<< >>".to_vec(),
        b"<< >>".to_vec(),
        t3,
        glyph_xo,
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 10 0 R >>".to_vec(),
        img,
        content,
        form_with_xo,
        form_no_res,
        b"<< /Type /Pages /Kids [] /Count 0 >>".to_vec(),
    ]);
    mark(&mut doc, 0, &[AREA], "");
    assert!(matches!(apply(&mut doc, None), Ok(_) | Err(RedactError::StillUsed(_))));

    // Removed Type 3 glyph borrowing a direct/inline resource on the page is refused.
    let t3_gs = b"<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] /CharProcs << /a 8 0 R >> /Encoding << /Type /Encoding /Differences [65 /a] >> /FirstChar 65 /LastChar 65 /Widths [1000] >>".to_vec();
    let glyph_gs = stream("", b"1000 0 d0 /G0 gs /Missing gs");
    let mut doc = one_page(
        b"BT /T3 30 Tf 95 96 Td (A) Tj ET",
        "/Font << /T3 7 0 R >> /ExtGState << /G0 << /Type /ExtGState >> >>",
        vec![t3_gs.clone(), glyph_gs.clone()],
    );
    mark(&mut doc, 0, &[AREA], "");
    let err = apply(&mut doc, None).unwrap_err().to_string();
    assert!(err.contains("written inside the resources"), "{err}");

    // Form holder listing `/T3` with an indirect borrowed resource runs cleanly through the walk.
    let form_ind = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Resources << /Font << /T3 7 0 R >> /ExtGState << /G0 10 0 R >> >>",
        b"BT /T3 30 Tf 95 96 Td (A) Tj ET",
    );
    let gs_ind = b"<< /Type /ExtGState >>".to_vec();
    let mut doc = one_page(b"/FmInd Do", "/XObject << /FmInd 9 0 R >>", vec![t3_gs.clone(), glyph_gs.clone(), form_ind, gs_ind]);
    mark(&mut doc, 0, &[AREA], "");
    assert!(matches!(apply(&mut doc, None), Ok(_) | Err(RedactError::StillUsed(_))));

    // Form holder listing `/T3` with a direct/inline borrowed resource is refused.
    let form_dir = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Resources << /Font << /T3 7 0 R >> /ExtGState << /G0 << /Type /ExtGState >> >> >>",
        b"BT /T3 30 Tf 95 96 Td (A) Tj ET",
    );
    let mut doc = one_page(b"/FmDir Do", "/XObject << /FmDir 9 0 R >>", vec![t3_gs, glyph_gs, form_dir]);
    mark(&mut doc, 0, &[AREA], "");
    let err = apply(&mut doc, None).unwrap_err().to_string();
    assert!(err.contains("written inside the resources"), "{err}");
}

#[test]
fn soft_mask_tr_identity_and_unreadable_stream() {
    let group = stream("/Type /XObject /Subtype /Form /BBox [0 0 300 300]", b"1 g 10 10 10 10 re f");
    let gs_id = b"<< /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 7 0 R /TR /Identity >> >>".to_vec();
    let _ = redacted(one_page(b"/GS1 gs 10 10 20 20 re f", "/ExtGState << /GS1 8 0 R >>", vec![group.clone(), gs_id]), &[AREA]);

    let bad_tr = stream("/FunctionType 0 /Filter /FlateDecode /Domain [0 1] /Range [0 1] /Size [2] /BitsPerSample 8", b"not-zlib");
    let gs_bad = b"<< /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 7 0 R /TR 8 0 R >> >>".to_vec();
    let mut doc = one_page(b"/GS1 gs 10 10 20 20 re f", "/ExtGState << /GS1 9 0 R >>", vec![group, bad_tr, gs_bad]);
    mark(&mut doc, 0, &[AREA], "");
    let err = apply(&mut doc, None).unwrap_err().to_string();
    assert!(err.contains("soft mask transfer function"), "{err}");
}

#[test]
fn shading_under_zero_area_clip_and_direct_drawing_shading_on_two_pages() {
    // Plain gradient under a zero-area clip has no data under the mark and stays as written.
    let doc = one_page(b"q 0 0 0 0 re W n /Sh0 sh Q", GRADIENT, vec![]);
    let (doc, _) = redacted(doc, &[AREA]);
    assert!(content(&doc, 0).contains("/Sh0 sh"), "{}", content(&doc, 0));

    // Direct shading with a direct zig-zag function wholly under the mark on a 2-page PDF is refused.
    let sh_res = format!("/Shading << /Sh0 << /ShadingType 2 /ColorSpace /DeviceGray /Coords [95 0 165 0] /Function {DIRECT_ZIGZAG} >> >>");
    let mut doc = two_page_doc(BOXED.as_bytes(), &sh_res);
    mark(&mut doc, 0, &[AREA], "");
    let err = apply(&mut doc, None).unwrap_err().to_string();
    assert!(err.contains("written inside resources"), "{err}");
}

#[test]
fn pattern_shading_and_tiling_edge_cases_in_verify_and_apply() {
    // Surviving and lost shading patterns using a function-based plain shading (`Ok(None)`).
    let plain_pat = b"<< /Type /Pattern /PatternType 2 /Shading << /ShadingType 1 /ColorSpace /DeviceGray /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >> >>".to_vec();
    let _ = redacted(one_page(b"/Pattern cs /P0 scn 200 200 20 20 re f", "/Pattern << /P0 7 0 R >>", vec![plain_pat.clone()]), &[AREA]);
    let _ = redacted(one_page(b"q /Pattern cs /P0 scn 95 98 60 20 re f Q", "/Pattern << /P0 7 0 R >>", vec![plain_pat]), &[AREA]);

    // Lost direct shading pattern with direct drawing function on a 2-page PDF (Verify and Apply).
    let pat_res = format!(
        "/Pattern << /P0 << /Type /Pattern /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceGray /Coords [95 0 165 0] /Function {DIRECT_ZIGZAG} >> >> >>"
    );
    let mut doc = two_page_doc(b"q /Pattern cs /P0 scn 95 98 60 20 re f Q", &pat_res);
    assert!(under(&mut doc, 0, &[AREA]) > 0);
    mark(&mut doc, 0, &[AREA], "");
    let err = apply(&mut doc, None).unwrap_err().to_string();
    assert!(err.contains("written inside resources"), "{err}");

    // Lost shading pattern with an unreadable shading stream (Verify and Apply).
    let bad_sh = stream(
        "/ShadingType 4 /Filter /FlateDecode /ColorSpace /DeviceGray /BitsPerCoordinate 16 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 300 0 300 0 1]",
        b"not-zlib",
    );
    let bad_sh_pat = b"<< /Type /Pattern /PatternType 2 /Shading 7 0 R >>".to_vec();
    let mut doc = one_page(b"q /Pattern cs /P0 scn 95 98 60 20 re f Q", "/Pattern << /P0 8 0 R >>", vec![bad_sh, bad_sh_pat]);
    assert!(under(&mut doc, 0, &[AREA]) > 0);
    mark(&mut doc, 0, &[AREA], "");
    let err = apply(&mut doc, None).unwrap_err().to_string();
    assert!(err.contains("shading pattern"), "{err}");

    // Lost shading pattern with a malformed `/Matrix` (Verify and Apply).
    let bad_mtx_pat = b"<< /Type /Pattern /PatternType 2 /Shading 7 0 R /Matrix [1 2] >>".to_vec();
    let mut doc = one_page(b"q /Pattern cs /P0 scn 95 98 60 20 re f Q", "/Pattern << /P0 9 0 R >>", vec![axial("", "8 0 R"), bars(), bad_mtx_pat]);
    assert!(under(&mut doc, 0, &[AREA]) > 0);
    mark(&mut doc, 0, &[AREA], "");
    let err = apply(&mut doc, None).unwrap_err().to_string();
    assert!(err.contains("shading pattern"), "{err}");

    // Lost tiling pattern borrowing a caller resource in Verify mode.
    let borrow_cell = stream(
        "/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 40 40] /XStep 40 /YStep 40 /Resources << >>",
        b"BT /F1 10 Tf 0 0 Td (x) Tj ET",
    );
    let mut doc = one_page(b"q /Pattern cs /P0 scn 95 98 60 20 re f Q", "/Pattern << /P0 7 0 R >>", vec![borrow_cell]);
    assert!(under(&mut doc, 0, &[AREA]) > 0);

    // Lost tiling pattern with an unreadable cell stream (Verify and Apply).
    let bad_cell =
        stream("/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 40 40] /XStep 40 /YStep 40 /Filter /FlateDecode", b"not-zlib");
    let mut doc = one_page(b"q /Pattern cs /P0 scn 95 98 60 20 re f Q", "/Pattern << /P0 7 0 R >>", vec![bad_cell]);
    assert!(under(&mut doc, 0, &[AREA]) > 0);
    mark(&mut doc, 0, &[AREA], "");
    let err = apply(&mut doc, None).unwrap_err().to_string();
    assert!(err.contains("pattern"), "{err}");

    // Lost non-shading pattern stored as a direct dictionary.
    let _ =
        redacted(one_page(b"q /Pattern cs /P0 scn 95 98 60 20 re f Q", "/Pattern << /P0 << /Type /Pattern /PatternType 1 >> >>", vec![]), &[AREA]);
}
