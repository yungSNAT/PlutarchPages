use super::*;

/// Lines that run past a mark but show only under it, a clip or the page's edge hiding the rest.
#[test]
fn a_drawing_shown_only_under_a_mark_goes_however_far_its_lines_run() {
    let fill = "1 0 0 rg 0 0 300 300 re f";
    let one_corner = "101.37 113.73 190 180 re 20 20 80 97.91 re";
    for shape in [BARS, STROKES, one_corner] {
        for paint in [format!("W n {fill}"), "n".into()] {
            let source = format!("q 90 95 80 30 re W n {shape} {paint} Q 0 0 1 rg 200 200 20 20 re f");
            let before = one_page(source.as_bytes(), "", vec![]);
            let (doc, _) = removes(before.clone(), b"101.37");
            assert!(content(&doc, 0).contains("90 95 80 30 re\nW\nn"), "the clip around the mark stays");
            looks_the_same(&before, &doc, &[AREA]);
        }
        // The form's box in place of the clip, moved there by its matrix.
        let form = stream(
            "/Type /XObject /Subtype /Form /BBox [80 85 160 115] /Matrix [1 0 0 1 10 10] /Resources << >>",
            format!("1 0 0 1 -10 -10 cm {shape} W n {fill}").as_bytes(),
        );
        removes(one_page(b"/Fm0 Do", "/XObject << /Fm0 7 0 R >>", vec![form]), b"101.37");
    }
    // A mark over the whole page, and lines from beyond its edge.
    let page = [[0.0, 0.0, 300.0, 300.0]];
    for shape in [BARS.replace(" 0 ", " -5 ").replace(" 300 re", " 310 re"), STROKES.replace(" 20 ", " -20 ").replace(" 200 ", " 320 ")] {
        removes_under(one_page(format!("q {shape} W n -50 -50 400 400 re f Q").as_bytes(), "", vec![]), &page, b"101.37");
        removes_under(one_page(format!("{shape} n").as_bytes(), "", vec![]), &page, b"101.37");
    }
    // A soft mask's group shows within the page too.
    let group = mask(&format!("q {STROKES} W n 1 g -50 -50 400 400 re f Q").replace(" 20 ", " -20 ").replace(" 200 ", " 320 "));
    removes_under(one_page(b"/GS1 gs 0 0 300 300 re f", "/ExtGState << /GS1 7 0 R >>", group), &page, b"101.37");

    // Bars that show outside the mark as well are given by what shows there.
    let shown = "0 0 1 rg\n0 0 300 70 re\nf";
    keeps(&format!("q\n90 60 80 65 re\nW\nn\n{}\nW\nn\n{shown}\nQ", BARS.replace(" re ", " re\n")), "", vec![]);
}

/// A form shows through its own box; the group of a soft mask through the page's, whatever clip is
/// in force where the mask is set.
#[test]
fn a_form_is_judged_by_its_own_box_and_a_mask_by_the_page() {
    let form = |bbox: &str, data: &str| {
        let dict = format!("/Type /XObject /Subtype /Form /BBox [{bbox}] /Group << /S /Transparency /CS /DeviceGray >> /Resources << {GRADIENT} >>");
        stream(&dict, data.as_bytes())
    };
    let masked = |data: &str| {
        let gs = b"<< /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 8 0 R >> >>".to_vec();
        one_page(b"0 0 50 50 re W n /GS1 gs 0 0 5 5 re f", "/ExtGState << /GS1 7 0 R >>", vec![gs, form("0 0 300 300", data)])
    };
    let drawn = one_page(b"/Fm0 Do", "/XObject << /Fm0 7 0 R >>", vec![form("95 100 160 120", "/Sh0 sh")]);
    for before in [drawn, masked("95 100 65 20 re W n /Sh0 sh")] {
        assert!(holds(&before, b"/Sh0 sh"));
        let (doc, _) = redacted(before, &[AREA]);
        assert!(!holds(&doc, b"/Sh0 sh"));
    }
    assert_eq!(under(&mut masked(&format!("{BARS} W n 1 g 0 0 300 50 re f")), 0, &[AREA]), 0);
}

/// Through a clip that is no box a line shows where the clip's shape has it: what the shape hides
/// of it outside the mark goes too.
#[test]
fn a_drawing_shown_through_an_odd_shape_goes() {
    let fill = "1 0 0 rg 0 0 300 300 re f";
    let elbow = "10 10 m 20 10 l 20 99 l 165 99 l 165 121 l 10 121 l h W n";
    for outer in [elbow, "95 99 70 22 re 10 10 5 5 re 290 290 5 5 re W n", "-5 -5 310 310 re 1 -5 298 104 re 1 121 298 184 re W* n"] {
        let source = format!("q {outer} {BARS} W n {fill} Q 0 0 1 rg 200 200 20 20 re f");
        let before = one_page(source.as_bytes(), "", vec![]);
        let (doc, _) = removes(before.clone(), b"101.37");
        looks_the_same(&before, &doc, &[AREA]);
    }
    let turned = stream(
        "/Type /XObject /Subtype /Form /BBox [-20 -20 20 20] /Matrix [0.7 0.7 -0.7 0.7 130 110] /Resources << >>",
        format!("0.7 -0.7 0.7 0.7 -170 15 cm {BARS} W n {fill}").as_bytes(),
    );
    removes(one_page(b"/Fm0 Do", "/XObject << /Fm0 7 0 R >>", vec![turned]), b"101.37 0");
    // An image's box that runs past its cell under the mark, where the cell hides it.
    let before = one_page(b"q 100 100 90 100 re W n 90.37 80 150 60 re W n /Sh0 sh Q", GRADIENT, vec![]);
    let (doc, _) = removes(before.clone(), b"90.37");
    assert!(content(&doc, 0).contains("100 80 m\n240.37 80 l\n240.37 140 l\n100 140 l\nh\nW\nn"), "{}", content(&doc, 0));
    looks_the_same(&before, &doc, &[AREA]);
    // Two strips that cross at the mark let the bars through beside it as well.
    let strips = "0 0 m 20 0 l 270 220 l 250 220 l h W n 270 0 m 250 0 l 0 220 l 20 220 l h W n";
    let before = one_page(format!("q {strips} {BARS} W n {fill} Q").as_bytes(), "", vec![]);
    let (doc, r) = redacted(before.clone(), &[AREA]);
    assert!(r.paths_clipped > 1, "{}", content(&doc, 0));
    looks_the_same(&before, &doc, &[AREA]);
    // Panels with cut corners, and one cut at the mark, leave the clips in them as they are.
    let card = "25 20 m\n275 20 l\n280 25 l\n280 280 l\n20 280 l\n20 25 l\nh\nW\nn";
    keeps(&format!("q\n{card}\n60 40 90 200 re\nW\nn\n0 0 1 rg\n60 40 20 20 re\nf\nQ"), "", vec![]);
    let source = format!("q 80 85 m 200 85 l 200 280 l 100 110 l h W n 85 90 30 180 re W n {fill} 0 0 1 rg 0 0 300 94 re f Q");
    let (doc, r) = redacted(one_page(source.as_bytes(), "", vec![]), &[AREA]);
    assert!(r.paths_clipped == 1 && content(&doc, 0).contains("85 90 30 180 re"), "{}", content(&doc, 0));
    // Where text lets a line through is not worked out.
    let text = format!("q BT /F1 10 Tf 7 Tr 20 200 Td (KEPT) Tj ET {BARS} W n {fill} Q");
    let (doc, r) = redacted(one_page(text.as_bytes(), "", vec![]), &[AREA]);
    assert!(r.paths_clipped == 1 && holds(&doc, b"KEPT"), "{}", content(&doc, 0));
}

/// The clip in force is the one written: cut at a mark, it hides more of what comes after it.
#[test]
fn a_clip_inside_one_that_was_cut_is_judged_by_what_is_left() {
    // The outer clip lies under the mark and goes; so does what only showed through it.
    let source = format!("q 91 96 78 28 re W n {BARS} W n 1 0 0 rg 0 0 300 300 re f Q");
    removes(one_page(source.as_bytes(), "", vec![]), b"101.37");
    // Its tip under the mark reached as high as the end of the lines inside it.
    let source = "q 40 20 m 260 20 l 131.37 110 l h W n 60 0 m 61 300 l 200 300 l 200 0 l h W n 0 0 1 rg 0 0 300 80 re f Q";
    removes(one_page(source.as_bytes(), "", vec![]), b"131.37");
    // An empty clip in place of clipping text that went.
    let source = format!("q BT /F1 10 Tf 7 Tr 100 100 Td (SECRET) Tj ET {BARS} W n 1 0 0 rg 0 0 300 300 re f Q");
    let (doc, _) = removes(one_page(source.as_bytes(), "", vec![]), b"101.37");
    assert!(!holds(&doc, b"SECRET"));
    // As the painted path that clips, whose paint goes.
    let source = format!("q 91 96 78 28 re W f {BARS} W n 1 0 0 rg 0 0 300 300 re f Q");
    removes(one_page(source.as_bytes(), "", vec![]), b"101.37");
}

/// Lines and curves with no current point draw and clip nothing, in the renderer as here.
#[test]
fn lines_with_no_current_point_go_and_clip_nothing() {
    let lines = "101.37 100 l 150 100 l 125 120 l h";
    for paint in ["n", "W n", "f"] {
        let source = format!("q {lines} {paint} 0 0 1 rg 200 200 50 50 re f Q");
        let before = one_page(source.as_bytes(), "", vec![]);
        let (doc, _) = removes(before.clone(), b"101.37");
        assert_eq!(pixel(&doc, 220, 220), [0, 0, 255, 255], "{}", content(&doc, 0));
        looks_the_same(&before, &doc, &[AREA]);
    }
    let marked = mesh(&[(110, 100), (150, 100), (125, 120)]);
    for clip in ["280 280 l W n", "280 280 281 281 282 280 c h W* n"] {
        let source = format!("q {clip} /Sh0 sh Q");
        removes(one_page(source.as_bytes(), "/Shading << /Sh0 7 0 R >>", vec![marked.clone()]), &VERTEX);
        let before = one_page(source.as_bytes(), GRADIENT, vec![]);
        let (doc, _) = redacted(before.clone(), &[AREA]);
        let c = content(&doc, 0);
        assert!(c.contains("h\nW*\nn\n/Sh0 sh"), "the mark is cut out of the gradient: {c}");
        looks_the_same(&before, &doc, &[AREA]);
    }
}

/// A path that paints and clips loses its paint, and what of its outline lies under the mark.
#[test]
fn the_outline_of_a_removed_paint_is_cut_wherever_it_shows() {
    for (outline, needle) in [("120.37 110.73 100 100 re", "120.37 110.73"), ("40 60 m 260 70 l 250 80 l 110.37 140 l h", "")] {
        for op in ["W f", "W* B", "W S"] {
            let source = format!("q {outline} {op} 0 0 1 rg 190 60 100 200 re f Q");
            let doc = one_page(source.as_bytes(), "", vec![]);
            let (doc, r) = if needle.is_empty() { redacted(doc, &[AREA]) } else { removes(doc, needle.as_bytes()) };
            assert_eq!((r.paths_removed, r.paths_clipped), (1, 0));
            let c = content(&doc, 0);
            assert!(!c.contains(outline) && !c.contains(" re\nW"), "{c}");
            // The blue goes on showing inside the outline only.
            let inside = if needle.is_empty() { (200, 72) } else { (200, 150) };
            assert_eq!(pixel(&doc, inside.0, inside.1), [0, 0, 255, 255], "{c}");
            assert_eq!(pixel(&doc, 280, 250), [255; 4], "{c}");
        }
    }
}

/// Outlines placed by a matrix and drawn with every curve operator are cut where they lie.
#[test]
fn a_cut_curve_looks_the_same_outside_the_mark() {
    let paint = "0 0 1 rg -300 -300 900 900 re f";
    for outline in [
        "101.37 60 m 101.37 200 220 200 220 60 c h",
        "60 60 m 101.37 200 220 60 v 101.37 60 60 60 y h",
        "101.37 60 m 60 160 l 160 110 l 220 70 180 50 101.37 60 c",
    ] {
        for cm in ["1 0 0 1 0 0", "0.8 0.6 -0.6 0.8 70 -40", "0 1 -1 0 225 -20"] {
            // Shown in a soft mask, whose own paint is no part of the page's.
            let group = mask(&format!("q {cm} cm {outline} W n 1 g -300 -300 900 900 re f Q 1 g 0 0 5 5 re f"));
            let clipped = format!("q {cm} cm {outline} W n /Sh0 sh Q");
            let before = one_page(clipped.as_bytes(), GRADIENT, vec![]);
            let (doc, r) = redacted(before.clone(), &[AREA]);
            assert_eq!(r.paths_clipped, 1, "{clipped}");
            assert!(!holds(&doc, format!("{outline} W").as_bytes()));
            // The renderer follows a curve to a quarter of a pixel, more loosely than the cut does.
            looks_within(&before, &doc, &[AREA], 80);
            let doc = one_page(format!("/GS1 gs {paint}").as_bytes(), "/ExtGState << /GS1 7 0 R >>", group);
            redacted(doc, &[AREA]);
        }
    }
    // Numbers of a small space stretched a hundredfold and turned.
    let source = "q 70.7 70.7 -70.7 70.7 130 100 cm 0.0137 0.02 0.1234 0.1111 re W n /Sh0 sh Q";
    removes(one_page(source.as_bytes(), GRADIENT, vec![]), b"0.1234");
}

/// A pattern's mesh goes with the text it painted, and stays with text that stays.
#[test]
fn a_mesh_pattern_goes_with_the_text_it_painted() {
    let marked = mesh(&[(110, 100), (150, 100), (125, 120)]);
    let pattern = b"<< /Type /Pattern /PatternType 2 /Shading 7 0 R >>".to_vec();
    let extra = || vec![marked.clone(), pattern.clone()];
    let source = "/Pattern cs /P0 scn BT /F1 10 Tf 100 100 Td (SECR) Tj 0 g 0 100 Td (KEPT) Tj ET";
    let (doc, r) = redacted(one_page(source.as_bytes(), "/Pattern << /P0 8 0 R >>", extra()), &[AREA]);
    assert_eq!((r.glyphs, r.patterns_removed), (4, 1));
    assert!(!holds(&doc, &VERTEX) && holds(&doc, b"KEPT"));
    let source = "/Pattern cs /P0 scn BT /F1 10 Tf 100 100 Td (SECR) Tj 0 100 Td (KEPT) Tj ET";
    refuses(source, "/Pattern << /P0 8 0 R >>", extra(), &format!("a shading pattern {MESH_REASON}"));
}

/// The colour in force when an image is drawn is no paint of its own, unless it is a mask.
#[test]
fn an_image_does_not_keep_the_pattern_in_force() {
    let marked = mesh(&[(110, 100), (150, 100), (125, 120)]);
    let pattern = b"<< /Type /Pattern /PatternType 2 /Shading 7 0 R >>".to_vec();
    let source = "/Pattern cs /P0 scn 95 98 60 20 re f q 20 0 0 20 200 200 cm /Im0 Do Q";
    let res = "/Pattern << /P0 8 0 R >> /XObject << /Im0 9 0 R >>";
    let image = |kind: &str| stream(&format!("/Type /XObject /Subtype /Image /Width 1 /Height 1 {kind}"), b"\x40");
    for own in ["/ColorSpace /DeviceGray /BitsPerComponent 8", "/ImageMask false /ColorSpace /DeviceGray /BitsPerComponent 8"] {
        let (doc, r) = redacted(one_page(source.as_bytes(), res, vec![marked.clone(), pattern.clone(), image(own)]), &[AREA]);
        assert_eq!(r.patterns_removed, 1);
        assert!(!holds(&doc, &VERTEX));
        assert_eq!(pixel(&doc, 210, 210), [0x40, 0x40, 0x40, 255]);
    }
    let extra = vec![marked, pattern, image("/ImageMask true /BitsPerComponent 1")];
    refuses(source, res, extra, &format!("a shading pattern {MESH_REASON}"));
}

/// A form without resources places the caller's pattern in its own space, not in the caller's.
#[test]
fn a_pattern_in_a_form_is_judged_where_the_form_draws_it() {
    let pattern = b"<< /Type /Pattern /PatternType 2 /Shading 7 0 R >>".to_vec();
    let form = |bbox: &str| stream(&format!("/Type /XObject /Subtype /Form /BBox {bbox}"), b"/Pattern cs /P0 scn 95 98 60 20 re f");
    let res = "/Pattern << /P0 8 0 R >> /XObject << /Fm0 9 0 R >>";
    let marked = mesh(&[(110, 100), (150, 100), (125, 120)]);
    // Drawn 150 pt above the mark, with a box that reaches down to it. The page selects it too.
    for select in ["", "/Pattern cs /P0 scn 0 g "] {
        let source = format!("{select}q 1 0 0 1 0 150 cm /Fm0 Do Q");
        let doc = one_page(source.as_bytes(), res, vec![marked.clone(), pattern.clone(), form("[0 -150 300 150]")]);
        let (doc, r) = redacted(doc, &[AREA]);
        assert_eq!(r.patterns_removed, 0);
        assert!(holds(&doc, &VERTEX));
    }
    // What the page itself paints with the pattern is judged on the page.
    let source = "/Pattern cs /P0 scn 200 200 20 20 re f q 1 0 0 1 0 150 cm /Fm0 Do Q";
    let objects = vec![marked, pattern.clone(), form("[0 -150 300 150]")];
    refuses(source, res, objects, &format!("a shading pattern {MESH_REASON}"));
    // Drawn from below up to the mark, the mesh lies under it there.
    let low = mesh(&[(110, 0), (150, 0), (125, 20)]);
    let form = stream("/Type /XObject /Subtype /Form /BBox [0 0 300 150]", b"/Pattern cs /P0 scn 95 98 60 20 re f");
    refuses("q 1 0 0 1 0 100 cm /Fm0 Do Q", res, vec![low, pattern, form], &format!("a shading pattern {MESH_REASON}"));
}

#[test]
fn page_thumbnail_is_removed_and_retired_on_redaction() {
    let thumb = stream("/Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", b"THUMB_DATA_MARK");
    let mut doc = one_page(b"BT /F1 12 Tf 100 105 Td (TEXT) Tj ET", "", vec![thumb]);
    doc.update_dict(ObjRef::new(3, 0), |d| d.set(b"Thumb".to_vec(), Object::Ref(ObjRef::new(7, 0)))).unwrap();
    assert!(holds(&doc, b"THUMB_DATA_MARK"));
    let (doc, _) = redacted(doc, &[AREA]);
    assert!(doc.get(ObjRef::new(3, 0)).as_dict().unwrap().get(b"Thumb").is_none());
    assert!(!holds(&doc, b"THUMB_DATA_MARK"));
}

#[test]
fn verify_geometry_handles_ap_without_resources_malformed_tr_plain_sh_smask_tr_and_direct_form() {
    // Annotation appearance without its own `/Resources` inherits `ResScope::Page`.
    let ap_stream = stream("/Type /XObject /Subtype /Form /BBox [0 0 40 40]", b"0 0 40 40 re f");
    let annot = b"<< /Type /Annot /Subtype /Stamp /Rect [10 10 50 50] /AP << /N 8 0 R >> >>".to_vec();
    let mut doc = one_page(b"Tr q 0 0 0 0 re W n /Sh0 sh /Missing sh Q", GRADIENT, vec![annot, ap_stream]);
    doc.update_dict(ObjRef::new(3, 0), |d| d.set(b"Annots".to_vec(), Object::Array(vec![Object::Ref(ObjRef::new(7, 0))]))).unwrap();
    mark(&mut doc, 0, &[AREA], "");
    let snap = Snapshot::capture(&doc, None).unwrap();
    assert_eq!(proof(&doc, &snap), "");

    // Soft mask `/TR`: capture a clean snapshot before injecting drawing data or an unreadable
    // stream so `verify::geometry` inspects both cases during `prove`.
    let group = stream("/Type /XObject /Subtype /Form /BBox [0 0 300 300]", b"1 g 10 10 10 10 re f");
    let clean_tr = b"<< /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >>".to_vec();
    let gs_tr = b"<< /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 7 0 R /TR 8 0 R >> >>".to_vec();
    let mut doc = one_page(b"/GS1 gs 10 10 20 20 re f", "/ExtGState << /GS1 9 0 R >>", vec![group, clean_tr, gs_tr]);
    mark(&mut doc, 0, &[AREA], "");
    let snap = Snapshot::capture(&doc, None).unwrap();

    // Sampled drawing `/TR` reports a finding.
    let bars_dict = pdfcraft_cos::Dict::from_iter([
        (b"FunctionType".to_vec(), Object::Int(0)),
        (b"Domain".to_vec(), Object::Array([0, 1].map(Object::Int).to_vec())),
        (b"Range".to_vec(), Object::Array([0, 1].map(Object::Int).to_vec())),
        (b"Size".to_vec(), Object::Array(vec![Object::Int(24)])),
        (b"BitsPerSample".to_vec(), Object::Int(8)),
    ]);
    let bars_data = vec![255, 255, 0, 0, 255, 0, 0, 0, 255, 0, 255, 255, 255, 0, 0, 255, 0, 255, 0, 0, 0, 255, 255, 0];
    doc.set(ObjRef::new(8, 0), Object::Stream(pdfcraft_cos::Stream::from_raw(bars_dict, bars_data)));
    assert!(proof(&doc, &snap).contains("Redaction proof: FAIL"));

    // Unreadable `/TR` stream is reported as unverifiable.
    let bad_dict = pdfcraft_cos::Dict::from_iter([
        (b"FunctionType".to_vec(), Object::Int(0)),
        (b"Filter".to_vec(), Object::name("FlateDecode")),
        (b"Domain".to_vec(), Object::Array([0, 1].map(Object::Int).to_vec())),
        (b"Range".to_vec(), Object::Array([0, 1].map(Object::Int).to_vec())),
        (b"Size".to_vec(), Object::Array(vec![Object::Int(2)])),
        (b"BitsPerSample".to_vec(), Object::Int(8)),
    ]);
    doc.set(ObjRef::new(8, 0), Object::Stream(pdfcraft_cos::Stream::from_raw(bad_dict, b"not-zlib".to_vec())));
    assert!(proof(&doc, &snap).contains("Redaction proof: FAIL"));

    // Direct/inline Form `Object::Stream` with its own `/Resources` allocates `ResScope::Direct`.
    let mut doc = one_page(b"/Fm0 Do", "", vec![]);
    let form_dict = pdfcraft_cos::Dict::from_iter([
        (b"Type".to_vec(), Object::name("XObject")),
        (b"Subtype".to_vec(), Object::name("Form")),
        (b"BBox".to_vec(), Object::Array([0, 0, 300, 300].map(Object::Int).to_vec())),
        (b"Resources".to_vec(), Object::Dict(pdfcraft_cos::Dict::new())),
    ]);
    let direct_form = pdfcraft_cos::Stream::from_raw(form_dict, b"10 10 20 20 re f".to_vec());
    doc.update_dict(ObjRef::new(3, 0), |d| {
        let mut xo = pdfcraft_cos::Dict::new();
        xo.set(b"Fm0".to_vec(), Object::Stream(direct_form));
        let mut res = pdfcraft_cos::Dict::new();
        res.set(b"XObject".to_vec(), Object::Dict(xo));
        d.set(b"Resources".to_vec(), Object::Dict(res));
    })
    .unwrap();
    mark(&mut doc, 0, &[AREA], "");
    let snap = Snapshot::capture(&doc, None).unwrap();
    assert_eq!(proof(&doc, &snap), "");
}
