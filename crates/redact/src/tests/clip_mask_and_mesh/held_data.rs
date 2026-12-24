//! Data a page holds beside its paint: the samples of a gradient, the cell of a tiling pattern,
//! what a form takes from the page around it, a glyph drawn ahead of its place.

use super::*;

/// Bars, as the samples of a function.
const BAR_SAMPLES: [u8; 24] = [255, 255, 0, 0, 255, 0, 0, 0, 255, 0, 255, 255, 255, 0, 0, 255, 0, 255, 0, 0, 0, 255, 255, 0];

fn function(samples: &[u8]) -> Vec<u8> {
    stream(&format!("/FunctionType 0 /Domain [0 1] /Range [0 1] /Size [{}] /BitsPerSample 8", samples.len()), samples)
}

fn bars() -> Vec<u8> {
    function(&BAR_SAMPLES)
}

fn ramp() -> Vec<u8> {
    function(&(0..=255).collect::<Vec<_>>())
}

/// A gradient across the marked area with the function that is object `f`.
fn axial(more: &str, f: &str) -> Vec<u8> {
    format!("<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [95 0 165 0] {more} /Function {f} >>").into_bytes()
}

const SH0: &str = "/Shading << /Sh0 7 0 R >>";
const BOXED: &str = "q 92 97 70 25 re W n /Sh0 sh Q";

#[test]
fn a_gradient_that_spells_a_drawing_goes_with_its_samples() {
    let joined = "<< /FunctionType 3 /Domain [0 1] /Bounds [] /Encode [0 1] /Functions [8 0 R] >>";
    let radial = b"<< /ShadingType 3 /ColorSpace /DeviceGray /Coords [130 110 0 130 110 14] /Function 8 0 R >>".to_vec();
    let place = b"<< /ShadingType 1 /ColorSpace /DeviceGray /Matrix [70 0 0 20 95 100] /Function 8 0 R >>".to_vec();
    for (draw, shading) in [
        (BOXED, axial("", "8 0 R")),
        (BOXED, axial("/Extend [true true]", "8 0 R")),
        (BOXED, axial("", joined)),
        // Nothing but its own ends keeps it under the mark.
        ("/Sh0 sh", radial),
        ("/Sh0 sh", place),
    ] {
        let (doc, r) = removes(one_page(draw.as_bytes(), SH0, vec![shading, bars()]), &BAR_SAMPLES);
        assert_eq!(r.paths_removed, 1);
        assert!(!content(&doc, 0).contains("sh"), "{}", content(&doc, 0));
    }
    // The mark covers the page, not the endless gradient.
    removes_under(one_page(b"/Sh0 sh", SH0, vec![axial("/Extend [true true]", "8 0 R"), bars()]), &[[0.0, 0.0, 300.0, 300.0]], &BAR_SAMPLES);
    // A mesh with every vertex outside the mark, coloured by the samples.
    let corners = [(80_u16, 90_u16), (180, 90), (80, 130), (180, 130)];
    let data: Vec<u8> = corners.iter().flat_map(|(x, y)| [&x.to_be_bytes()[..], &y.to_be_bytes(), &[7]].concat()).collect();
    let dict = "/ShadingType 5 /ColorSpace /DeviceGray /BitsPerCoordinate 16 /BitsPerComponent 8 /VerticesPerRow 2 /Decode [0 65535 0 65535 0 1] /Function 8 0 R";
    removes(one_page(BOXED.as_bytes(), SH0, vec![stream(dict, &data), bars()]), &BAR_SAMPLES);
}

#[test]
fn a_gradient_that_spells_a_drawing_and_paints_outside_the_mark_is_refused() {
    refuses("q 85 95 200 30 re W n /Sh0 sh Q", SH0, vec![axial("/Extend [true true]", "8 0 R"), bars()], &format!("a shading {MESH_REASON}"));
    // Beside the mark it is nobody's business.
    keeps("q\n20 20 40 40 re\nW\nn\n/Sh0 sh\nQ", SH0, vec![axial("/Extend [true true]", "8 0 R"), bars()]);
    let ends = b"<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [180 0 280 0] /Function 8 0 R >>".to_vec();
    let (doc, r) = redacted(one_page(b"/Sh0 sh", SH0, vec![ends, bars()]), &[AREA]);
    assert_eq!(r.paths_removed, 0);
    assert!(holds(&doc, &BAR_SAMPLES));
}

/// Design programs write most gradients as samples.
#[test]
fn a_plain_gradient_written_as_samples_is_cut_like_any_other() {
    let before = one_page(b"/Sh0 sh", SH0, vec![axial("/Extend [true true]", "8 0 R"), ramp()]);
    let (doc, r) = redacted(before.clone(), &[AREA]);
    assert_eq!(r.paths_removed, 0);
    let c = content(&doc, 0);
    assert!(c.find("W*").zip(c.find("/Sh0 sh")).is_some_and(|(w, s)| w < s), "{c}");
    looks_the_same(&before, &doc, &[AREA]);
}

/// The samples of a gradient that went, or of the pattern that filled what went, are kept by
/// whatever else draws with them, though the gradient itself is another.
#[test]
fn samples_something_else_draws_with_are_refused() {
    let used = |draw: &str, res: &str, extra: Vec<Vec<u8>>| {
        let mut doc = one_page(draw.as_bytes(), res, extra);
        mark(&mut doc, 0, &[AREA], "");
        apply(&mut doc, None).map(|_| ())
    };
    let two = "/Shading << /Sh0 7 0 R /Sh1 9 0 R >>";
    let elsewhere = b"<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [200 0 280 0] /Function 8 0 R >>".to_vec();
    let draw = format!("{BOXED} /Sh1 sh");
    assert_eq!(used(&draw, two, vec![axial("", "8 0 R"), bars(), elsewhere.clone()]), Err(RedactError::StillUsed(vec![0])));
    assert_eq!(used(&draw, two, vec![axial("", "8 0 R"), ramp(), elsewhere]), Ok(()));

    let pattern = "/Pattern << /P0 << /Type /Pattern /PatternType 2 /Shading 7 0 R >> >>";
    let image = stream("/Type /XObject /Subtype /Image /Width 1 /Height 1 /ImageMask true /BitsPerComponent 1", b"\0");
    for paint in [
        "/Pattern cs /P0 scn 95 98 60 20 re f",
        "/Pattern CS /P0 SCN 95 98 60 20 re S",
        "/Pattern cs /P0 scn BT /F1 10 Tf 100 105 Td (AB) Tj ET",
        "/Pattern CS /P0 SCN BT 1 Tr /F1 10 Tf 100 105 Td (AB) Tj ET",
        "/Pattern cs /P0 scn q 40 0 0 20 100 100 cm BI /W 1 /H 1 /IM true ID \0 EI Q",
        "/Pattern cs /P0 scn q 40 0 0 20 100 100 cm /Im0 Do Q",
    ] {
        let res = format!("{pattern} /XObject << /Im0 9 0 R >>");
        let objects = |f| vec![axial("", "8 0 R"), f, image.clone()];
        let twice = format!("{paint} /Pattern cs /P0 scn 200 200 50 50 re f");
        assert_eq!(used(&twice, &res, objects(bars())), Err(RedactError::StillUsed(vec![0])), "{paint}");
        assert_eq!(used(&twice, &res, objects(ramp())), Ok(()), "{paint}");
        // Alone, it goes.
        let mut doc = one_page(paint.as_bytes(), &res, objects(bars()));
        mark(&mut doc, 0, &[AREA], "");
        assert_eq!(apply(&mut doc, None).unwrap().patterns_removed, 1, "{paint}");
        assert!(!holds(&doc, &BAR_SAMPLES), "{paint}");
    }
    // What an image with colours of its own, or an unpainted path, covers was not painted with it.
    let picture = stream("/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", b"\0");
    for other in ["q 40 0 0 20 100 100 cm /Im0 Do Q", "95 98 60 20 re n", "95 98 60 20 re S", "BT 1 Tr /F1 10 Tf 100 105 Td (AB) Tj ET"] {
        let twice = format!("/Pattern cs /P0 scn {other} 200 200 50 50 re f");
        let res = format!("{pattern} /XObject << /Im0 9 0 R >>");
        assert_eq!(used(&twice, &res, vec![axial("", "8 0 R"), bars(), picture.clone()]), Ok(()), "{other}");
    }
    // Its samples lie elsewhere: what they paint ends before the mark.
    let apart = b"<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [200 0 280 0] /Function 8 0 R >>".to_vec();
    assert_eq!(used("/Pattern cs /P0 scn 95 98 60 20 re f 200 200 50 50 re f", pattern, vec![apart, bars()]), Ok(()));
    // The second of 2 patterns that went, each used twice under the mark.
    let plain = "/P1 << /Type /Pattern /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 300 0] /Function 10 0 R >> >>";
    let both = format!("{} {plain} >>", pattern.strip_suffix(" >>").unwrap());
    let fills = "95 98 20 9 re f 95 110 20 9 re f";
    let twice = format!("/Pattern cs /P1 scn {fills} /P0 scn {fills} 200 200 50 50 re f");
    let objects = vec![axial("", "8 0 R"), bars(), picture, ramp()];
    assert_eq!(used(&twice, &both, objects), Err(RedactError::StillUsed(vec![0])));
    // The pattern of a form is placed by the form, 100 to the right in the first of these.
    let form = |matrix: &str| {
        let dict = format!("/Type /XObject /Subtype /Form /BBox [-300 -300 300 300] /Matrix [{matrix}] /Resources << {pattern} >>");
        stream(&dict, b"/Pattern cs /P0 scn -300 -300 600 600 re f -95 -200 9 9 re f")
    };
    let first = axial("", "8 0 R");
    let drawn = |matrix: &str| used("/Fm0 Do 0 0 5 5 re f", "/XObject << /Fm0 9 0 R >>", vec![first.clone(), bars(), form(matrix)]);
    assert_eq!(drawn("1 0 0 1 100 0"), Ok(()));
    assert_eq!(drawn("1 0 0 1 10 0"), Err(RedactError::StillUsed(vec![0])));
}

#[test]
fn a_pattern_that_can_not_be_read_is_refused_where_it_may_show() {
    let broken = stream("/ShadingType 4 /ColorSpace /DeviceGray /BitsPerCoordinate 99", b"");
    let pattern = b"<< /Type /Pattern /PatternType 2 /Shading 7 0 R >>".to_vec();
    let res = "/Pattern << /P0 8 0 R >>";
    refuses(
        "/Pattern cs /P0 scn 200 200 50 50 re f",
        res,
        vec![broken, pattern],
        "a mesh or sampled shading pattern that may reach under a mark can't be read",
    );
}

#[test]
fn an_inline_image_under_a_mark_is_counted_once() {
    let image = b"q 40 0 0 20 100 100 cm BI /W 1 /H 1 /IM true ID \0 EI Q q 40 0 0 20 200 200 cm BI /W 1 /H 1 /IM true ID \0 EI Q";
    assert_eq!(under(&mut one_page(image, "", vec![]), 0, &[AREA]), 1);
}

/// A mesh past what one page may read says that, not that it is broken.
#[test]
fn a_mesh_past_the_allowance_is_refused_for_that() {
    let packed = pdfcraft_filters::encode_flate(&vec![0; pdfcraft_cos::MAX_PAGE_DECODED + 1]);
    let dict =
        "/ShadingType 4 /ColorSpace /DeviceGray /BitsPerCoordinate 32 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 1 0 1 0 1] /Filter /FlateDecode";
    refuses("/Sh0 sh", SH0, vec![stream(dict, &packed)], "a mesh or sampled shading that may reach under a mark goes past what one page may read");
    refuses("/Sh0 sh", SH0, vec![stream(dict, b"no")], "a mesh or sampled shading that may reach under a mark can't be read");
}

fn form(dict: &str, data: &str) -> Vec<u8> {
    stream(&format!("/Type /XObject /Subtype /Form /BBox [0 0 300 300] {dict}"), data.as_bytes())
}

const BORROWED: &str = "a form that reaches under a mark uses a name only the page around it defines, which some viewers draw and others don't";

/// A form with resources of its own uses a name only the page has: some viewers draw it.
#[test]
fn a_form_that_borrows_a_name_from_the_page_is_refused() {
    let triangle = form("/Resources << >>", &format!("{SHAPE} f"));
    let layer = b"<< /Type /ExtGState /CA 1 >>".to_vec();
    let pattern = b"<< /Type /Pattern /PatternType 2 /Shading << /ShadingType 2 >> >>".to_vec();
    for (draw, res, object) in [
        ("/It Do", "/XObject << /Fm0 7 0 R /It 8 0 R >>", triangle.clone()),
        ("/It gs", "/ExtGState << /It 8 0 R >>", layer.clone()),
        ("/It sh", "/Shading << /It 8 0 R >>", axial("", "<< /FunctionType 2 /Domain [0 1] /N 1 >>")),
        ("/Pattern cs /It scn", "/Pattern << /It 8 0 R >>", pattern.clone()),
        ("/Pattern CS /It SCN", "/Pattern << /It 8 0 R >>", pattern),
        ("/OC /It BDC EMC", "/Properties << /It 8 0 R >>", layer.clone()),
        ("/OC /It DP", "/Properties << /It 8 0 R >>", layer.clone()),
        ("BT /F1 9 Tf 100 105 Td (AB) Tj ET", "", layer),
    ] {
        let res = if res.contains("/XObject") { res.to_string() } else { format!("{res} /XObject << /Fm0 7 0 R >>") };
        let page = |own: &str| one_page(b"/Fm0 Do", &res, vec![form(own, draw), object.clone()]);
        let mut doc = page("/Resources << /ProcSet [/PDF] >>");
        // The form, and the glyphs it shows.
        assert_eq!(under(&mut doc, 0, &[AREA]), if draw.contains("Tj") { 3 } else { 1 }, "{draw}");
        mark(&mut doc, 0, &[AREA], "");
        let error = apply(&mut doc, None).unwrap_err().to_string();
        assert_eq!(error, format!("page 1 can't be redacted safely: {BORROWED}; the operation was refused"), "{draw}");

        // Without resources of its own it takes the page's, as every viewer does.
        redacted(page(""), &[AREA]);
        // Away from the mark, the form is not touched.
        let mut doc = one_page(b"q 0.1 0 0 0.1 0 0 cm /Fm0 Do Q", &res, vec![form("/Resources << >>", draw), object.clone()]);
        assert_eq!(under(&mut doc, 0, &[AREA]), 0, "{draw}");
        redacted(doc, &[AREA]);
    }
}

#[test]
fn a_name_is_looked_for_in_every_resource_around_a_form() {
    // From the page, past a form that has not got it either.
    let inner = form("/Resources << >>", "/Name Do");
    refuses(
        "/Fm0 Do",
        "/XObject << /Fm0 7 0 R /Name 9 0 R >>",
        vec![form("/Resources << /XObject << /Fm1 8 0 R >> >>", "/Fm1 Do"), inner.clone(), form("/Resources << >>", "")],
        BORROWED,
    );
    // A name nobody has draws nothing anywhere, and what a form that has ended had is out of reach.
    let has_it = form("/Resources << /XObject << /Name 10 0 R /Fm1 9 0 R >> >>", "/Fm1 Do");
    let doc = one_page(
        b"/Fm0 Do /Fm2 Do",
        "/XObject << /Fm0 7 0 R /Fm2 8 0 R >>",
        vec![has_it, inner, form("/Resources << >>", ""), form("/Resources << >>", "")],
    );
    redacted(doc, &[AREA]);
}

/// A tiling pattern's cell that draws what only the page's resources name can't be checked.
#[test]
fn a_cell_that_borrows_a_form_from_the_page_is_refused() {
    let cell = |own: &str| stream(&format!("{} /Resources << {own} >>", tile(300)), b"/Fm0 Do");
    let page = |own: &str| {
        let res = "/Pattern << /P0 7 0 R >> /XObject << /Fm0 8 0 R >>";
        let mut doc =
            one_page(b"/Pattern cs /P0 scn 90 95 80 30 re f 200 200 50 50 re f", res, vec![cell(own), form("/Resources << >>", "0 0 9 9 re f")]);
        mark(&mut doc, 0, &[[92.0, 97.0, 100.0, 99.0]], "");
        apply(&mut doc, None)
    };
    for own in ["", "/XObject << /Fm1 8 0 R >>"] {
        let error = page(own).unwrap_err();
        assert!(matches!(error, RedactError::Pattern { reason: PatternProblem::Unreadable, .. }), "{error}");
    }
}

fn tile(side: u32) -> String {
    format!("/Type /Pattern /PatternType 1 /PaintType 1 /TilingType 1 /BBox [0 0 {side} {side}] /XStep {side} /YStep {side}")
}

const TWO_FILLS: &str = "/Pattern cs /P0 scn 90 95 80 30 re f 200 200 50 50 re f";
const P0: &str = "/Pattern << /P0 7 0 R >>";

/// A cell as large as the page is a drawing, of which each fill shows a part.
#[test]
fn a_drawing_in_a_cell_that_another_fill_uses_is_refused() {
    let cell = || stream(&format!("{} /Resources << >>", tile(300)), format!("1 0 0 rg {SHAPE} f 190 190 70 70 re f").as_bytes());
    let mut doc = one_page(TWO_FILLS.as_bytes(), P0, vec![cell()]);
    mark(&mut doc, 0, &[AREA], "");
    let before = write_full(&doc, &SaveOptions::default()).unwrap();
    assert_eq!(apply(&mut doc, None), Err(RedactError::StillUsed(vec![0])));
    assert_eq!(write_full(&doc, &SaveOptions::default()).unwrap(), before);

    // Used once, it goes with its fill.
    let mut doc = one_page(b"/Pattern cs /P0 scn 90 95 80 30 re f", P0, vec![cell()]);
    mark(&mut doc, 0, &[AREA], "");
    assert_eq!(apply(&mut doc, None).unwrap().patterns_removed, 1);
    assert!(!holds(&doc, b"101.37"));

    // Neither fill reaches the mark.
    let doc = one_page(b"/Pattern cs /P0 scn 10 10 30 30 re f 200 200 50 50 re f", P0, vec![cell()]);
    let (doc, _) = redacted(doc, &[AREA]);
    assert!(holds(&doc, b"101.37"));
}

/// The hatches and dots of charts and maps.
#[test]
fn a_texture_that_another_fill_uses_stays() {
    let hatch = |side: u32| stream(&format!("{} /Resources << >>", tile(side)), b"1 0 0 RG 0 0 m 7.25 7 l S");
    let before = one_page(TWO_FILLS.as_bytes(), P0, vec![hatch(8)]);
    let (doc, r) = redacted(before.clone(), &[AREA]);
    assert_eq!((r.paths_removed, r.patterns_removed), (1, 0));
    assert!(holds(&doc, b"7.25 7 l"));
    looks_the_same(&before, &doc, &[AREA]);

    // Each of 2 fills shows but 1 tile, which is then a drawing: the marked one is 40 at its widest.
    let small = |side: u32, fills: &str| {
        let mut doc = one_page(fills.as_bytes(), P0, vec![hatch(side)]);
        mark(&mut doc, 0, &[AREA], "");
        apply(&mut doc, None).map(|r| r.paths_removed)
    };
    assert_eq!(small(20, "/Pattern cs /P0 scn 100 100 40 20 re f 200 200 20 20 re f"), Ok(1));
    assert_eq!(small(21, "/Pattern cs /P0 scn 100 100 40 20 re f 200 200 20 20 re f"), Err(RedactError::StillUsed(vec![0])));
    assert_eq!(small(21, "/Pattern cs /P0 scn 100 100 20 20 re f 200 200 21 42 re f"), Ok(1), "a fill that stays shows 2");
    // One narrower than a tile never shows the whole of it, however far it runs.
    assert_eq!(small(21, "/Pattern cs /P0 scn 100 100 20 20 re f 200 0 20 300 re f"), Err(RedactError::StillUsed(vec![0])));
    assert_eq!(small(21, "/Pattern cs /P0 scn 100 100 20 20 re f q 200 200 41 41 re W n 200 200 90 90 re f Q"), Err(RedactError::StillUsed(vec![0])));
    assert_eq!(small(21, "/Pattern cs /P0 scn 100 100 20 20 re f 280 280 90 90 re f"), Err(RedactError::StillUsed(vec![0])));
    assert_eq!(small(21, "/Pattern cs /P0 scn 100 100 20 20 re f 200 200 90 90 re S 200 200 9 9 re f"), Err(RedactError::StillUsed(vec![0])));
}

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
