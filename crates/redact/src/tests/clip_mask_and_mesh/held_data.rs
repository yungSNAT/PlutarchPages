//! Data a page holds beside its paint: the samples of a gradient, the cell of a tiling pattern,
//! what a form takes from the page around it, a glyph drawn ahead of its place.

use super::*;

/// Bars, as the samples of a function.
const BAR_SAMPLES: [u8; 24] = [255, 255, 0, 0, 255, 0, 0, 0, 255, 0, 255, 255, 255, 0, 0, 255, 0, 255, 0, 0, 0, 255, 255, 0];

fn function(samples: &[u8]) -> Vec<u8> {
    stream(&format!("/FunctionType 0 /Domain [0 1] /Range [0 1] /Size [{}] /BitsPerSample 8", samples.len()), samples)
}

pub(super) fn bars() -> Vec<u8> {
    function(&BAR_SAMPLES)
}

pub(super) fn ramp() -> Vec<u8> {
    function(&(0..=255).collect::<Vec<_>>())
}

/// A gradient across the marked area with the function that is object `f`.
pub(super) fn axial(more: &str, f: &str) -> Vec<u8> {
    format!("<< /ShadingType 2 /ColorSpace /DeviceGray /Coords [95 0 165 0] {more} /Function {f} >>").into_bytes()
}

pub(super) const SH0: &str = "/Shading << /Sh0 7 0 R >>";
pub(super) const BOXED: &str = "q 92 97 70 25 re W n /Sh0 sh Q";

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
