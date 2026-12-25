//! Clips whose lines run past a mark, settled by what is painted through them after they are set.

use super::*;

const FILL: &str = "1 0 0 rg 0 0 300 300 re f";
/// Paint that lies under the mark alone.
const BOX: &str = "1 0 0 rg 92 97 76 26 re f";
const ELSEWHERE: &str = "0 0 1 rg 200 200 20 20 re f";

fn form(bbox: &str, dict: &str, data: &str) -> Vec<u8> {
    stream(&format!("/Type /XObject /Subtype /Form /BBox [{bbox}] /Resources << {dict} >>"), data.as_bytes())
}

fn image(dict: &str) -> Vec<u8> {
    stream(&format!("/Type /XObject /Subtype /Image /Width 1 /Height 1 {dict}"), b"\x40")
}

const GRAY: &str = "/ColorSpace /DeviceGray /BitsPerComponent 8";

/// The clip shows nothing once its paint has gone, so its outline goes with it.
#[test]
fn a_clip_goes_with_what_was_painted_through_it() {
    let xobject = "/XObject << /X0 7 0 R >>";
    let under_mark = || form("90 95 170 125", "", FILL);
    for (paint, res, extra) in [
        (BOX, "", vec![]),
        ("q 1 0 0 rg 92 97 30 26 re f Q q 130 97 30 26 re f Q", "", vec![]),
        // A narrower clip, or the box of a form, that comes after it.
        (&format!("90 95 80 30 re W n {FILL}"), "", vec![]),
        ("/X0 Do", xobject, vec![under_mark()]),
        ("q 91 96 m 169 96 l 169 124 l 91 124 l 90.5 110 l h W n /Sh0 sh Q", GRADIENT, vec![]),
        ("80 0 0 30 90 95 cm /X0 Do", xobject, vec![image(GRAY)]),
        ("80 0 0 30 90 95 cm BI /W 1 /H 1 /IM true ID \0 EI", "", vec![]),
        ("BT /F1 10 Tf 100 105 Td (AB) Tj ET", "", vec![]),
        ("BT 2 Tr /F1 10 Tf 100 105 Td (AB) Tj ET", "", vec![]),
        ("5 w 100 110 m 160 110 l S", "", vec![]),
    ] {
        for shape in [BARS, STROKES] {
            let source = format!("q {shape} W n {paint} Q {ELSEWHERE}");
            let before = one_page(source.as_bytes(), res, extra.clone());
            let (doc, _) = removes(before.clone(), b"101.37");
            let c = content(&doc, 0);
            assert!(c.contains("q\n0 0 0 0 re\nW\nn"), "{c}");
            looks_the_same(&before, &doc, &[AREA]);
        }
    }
    // In a form that draws another, in a soft mask, and under 2 marks that touch.
    let outer = form("0 0 300 300", "/XObject << /Fm1 8 0 R >>", &format!("q {BARS} W n /Fm1 Do Q {ELSEWHERE}"));
    removes(one_page(b"/X0 Do", xobject, vec![outer, under_mark()]), b"101.37");
    let group = mask(&format!("1 g 200 100 50 20 re f q {BARS} W n 90 95 80 30 re W n {FILL} Q"));
    let source = format!("q /GS1 gs {BOX} 1 0 0 rg 200 100 50 20 re f Q");
    removes(one_page(source.as_bytes(), "/ExtGState << /GS1 7 0 R >>", group), b"101.37");
    let halves = [[90.0, 95.0, 130.0, 125.0], [130.0, 95.0, 170.0, 125.0]];
    let source = format!("q {BARS} W n 1 0 0 rg 92 97 30 26 re f 122 97 40 26 re f Q");
    removes_under(one_page(source.as_bytes(), "", vec![]), &halves, b"101.37");
}

/// Of the lines of a clip those stay that the paint left shows beside the mark.
#[test]
fn a_clip_keeps_what_the_paint_left_shows_of_it() {
    // The first 2 bars show below the mark too, the others did nowhere but under it.
    for (paint, res, extra) in [
        (format!("{BOX} 0 0 1 rg 100 10 7 40 re f"), "", vec![]),
        (format!("{BOX} q 100 10 7 40 re W n /Sh0 sh Q"), GRADIENT, vec![]),
        (format!("{BOX} q 7 0 0 40 100 10 cm /X0 Do Q"), "/XObject << /X0 7 0 R >>", vec![image(GRAY)]),
        (format!("{BOX} q 7 0 0 40 100 10 cm BI /W 1 /H 1 /CS /G /BPC 8 ID \x01 EI Q"), "", vec![]),
        // Forms with a box that lies apart from the mark, and that reaches it.
        (format!("{BOX} /X0 Do"), "/XObject << /X0 7 0 R >>", vec![form("100 10 107 50", "", "0 0 1 rg 0 0 300 300 re f")]),
        (format!("{BOX} /X0 Do"), "/XObject << /X0 7 0 R >>", vec![form("0 0 300 300", "", "0 0 1 rg 100 10 7 40 re f")]),
    ] {
        let source = format!("q {BARS} W n {paint} Q");
        let before = one_page(source.as_bytes(), res, extra);
        assert_ne!(pixel(&before, 102, 30), [255; 4], "{paint}");
        let (doc, r) = removes(before.clone(), b"113.73 0");
        assert_eq!((r.paths_removed, r.paths_clipped), (1, 1), "{paint}");
        let c = content(&doc, 0);
        assert!(c.contains("101.37 0 2 300 re\n105 0 1 300 re\nW\nn"), "{c}");
        looks_the_same(&before, &doc, &[AREA]);
    }
    // Text shows what lies around its letters.
    let source = format!("q {BARS} W n {BOX} BT /F1 40 Tf 95 20 Td (H) Tj ET Q");
    let before = one_page(source.as_bytes(), "", vec![]);
    let (doc, _) = redacted(before.clone(), &[AREA]);
    assert!(holds(&doc, b"101.37 0 2 300 re"));
    looks_the_same(&before, &doc, &[AREA]);
    // The cell of a table stays as it is when only its text goes.
    let cell = "q\n85 90 60 100 re\nW\nn";
    let source = format!("{cell} BT /F1 10 Tf 100 105 Td (AB) Tj ET 0 0 1 rg 86 170 50 10 re f Q");
    let (doc, r) = redacted(one_page(source.as_bytes(), "", vec![]), &[AREA]);
    assert_eq!((r.glyphs, r.paths_clipped), (2, 0));
    assert!(content(&doc, 0).contains(cell));
}

/// Paint away from the marks shows the clip around it, whatever paints it.
#[test]
fn a_clip_around_paint_away_from_the_mark_goes_on_showing_it() {
    let around = "40 20 m 260 20 l 260 280 l 130.37 110 l 40 280 l h W n";
    let sh = "/Shading << /Sh0 << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 300 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [0.5] /N 1 >> >> >>";
    for (paint, res, extra) in [
        ("0 0 1 rg 200 30 40 40 re f", "", vec![]),
        ("q 200 30 40 40 re W n /Sh0 sh Q", sh, vec![]),
        ("q 40 0 0 40 200 30 cm /X0 Do Q", "/XObject << /X0 7 0 R >>", vec![image(GRAY)]),
        ("/X0 Do", "/XObject << /X0 7 0 R >>", vec![form("200 30 240 70", "", "0 0 1 rg 0 0 300 300 re f")]),
        ("q 40 0 0 40 200 30 cm BI /W 1 /H 1 /CS /G /BPC 8 ID \x01 EI Q", "", vec![]),
        ("1 0 0 RG 40 w 200 50 m 240 50 l S", "", vec![]),
    ] {
        let source = format!("q {around} {paint} Q");
        let before = one_page(source.as_bytes(), res, extra);
        assert_ne!(pixel(&before, 220, 50), [255; 4], "{paint}");
        let (doc, r) = removes(before.clone(), b"130.37");
        assert_eq!((r.paths_removed, r.paths_clipped), (0, 1), "{paint}");
        looks_the_same(&before, &doc, &[AREA]);
    }
}

/// A clip nothing was painted through is judged like one whose paint went: afterwards they are the
/// same, and the last check has to tell what a removal left.
#[test]
fn a_clip_with_no_paint_goes() {
    let boxed = one_page(b"", "", vec![]);
    let black = pixel(&redacted(boxed, &[AREA]).0, 130, 110);
    for source in ["q 101.37 0 20 300 re W n Q", "101.37 0 20 300 re W n", "101.37 0 20 300 re W n 3 Tr BT /F1 9 Tf 105 200 Td (A) Tj ET"] {
        let (doc, r) = removes(one_page(source.as_bytes(), "", vec![]), b"101.37");
        assert_eq!((r.paths_removed, r.paths_clipped), (0, 1));
        assert_eq!(pixel(&doc, 130, 110), black, "the box over the mark is drawn outside the page's own clips: {}", content(&doc, 0));
    }
}

/// What a removal could leave behind, as earlier versions did, is noticed by the last check.
#[test]
fn a_drawing_left_behind_when_its_paint_went_is_noticed() {
    let marked = mesh(&[(110, 100), (150, 100), (125, 120)]);
    for (left, res, extra, count) in [
        (format!("q {BARS} W n Q"), "", vec![], 1),
        (format!("q {STROKES} W n q 90 95 80 30 re W n Q Q"), "", vec![], 1),
        ("q 0 0 0 0 re W n /Sh0 sh Q".into(), "/Shading << /Sh0 7 0 R >>", vec![marked.clone()], 1),
        // Both the clip strictly inside the mark and the mesh under it are noticed.
        ("q 91 96 78 28 re W n /Sh0 sh Q".into(), "/Shading << /Sh0 7 0 R >>", vec![marked], 2),
    ] {
        let mut doc = one_page(left.as_bytes(), res, extra);
        assert_eq!(under(&mut doc, 0, &[AREA]), count, "{left}");
        // And goes, if it is asked for again.
        let (doc, _) = redacted(doc, &[AREA]);
        assert!(!content(&doc, 0).contains("sh") && !holds(&doc, b"101.37"), "{}", content(&doc, 0));
    }
}

/// A clip set under clipping text, whose shape is not followed, keeps nothing its own paint showed.
#[test]
fn a_painted_clip_under_clipping_text_goes_with_its_paint() {
    let text = "BT /F1 36 Tf 7 Tr 92 97 Td (HHHHHHHH) Tj ET";
    for clip in [format!("1 0 0 rg {BARS} W f"), format!("1 0 0 rg {BARS} W f {FILL}"), format!("{BARS} W n {FILL}")] {
        removes(one_page(format!("q {text} {clip} Q {ELSEWHERE}").as_bytes(), "", vec![]), b"113.73 0");
    }
}

/// The crop box is a setting of the page and can be undone: what the content draws outside it is no
/// less there.
#[test]
fn a_clip_keeps_what_it_shows_outside_the_crop_box() {
    let source = "q 20 20 m 280 20 l 280 280 l 130.37 110 l 20 280 l h W n 0 0 1 rg 10 25 280 30 re f 10 200 40 40 re f 250 200 40 40 re f Q";
    let before = one_page(source.as_bytes(), "", vec![]);
    let page = ObjRef::new(3, 0);
    let mut cropped = before.clone();
    cropped.update_dict(page, |d| d.set(b"CropBox".to_vec(), Object::Array([60, 60, 240, 240].map(Object::Int).to_vec()))).unwrap();
    let (mut doc, r) = removes(cropped, b"130.37");
    assert_eq!(r.paths_clipped, 1);
    doc.update_dict(page, |d| {
        d.remove(b"CropBox");
    })
    .unwrap();
    looks_the_same(&before, &doc, &[AREA]);
}

/// The widths of a drawing can be spelled as the dashes of a line.
#[test]
fn a_dash_pattern_goes_with_the_strokes_drawn_in_it() {
    let dashes = "[2.137 1 3.373 2] 0 d";
    let line = "28 w 100 110 m 160 110 l S";
    let state = b"<< /Type /ExtGState /D [[4 4] 0] >>".to_vec();
    let res = "/ExtGState << /GS1 7 0 R >> /XObject << /X0 8 0 R >>";
    let page = |source: &str| one_page(source.as_bytes(), res, vec![state.clone(), form("0 0 300 300", "", "1 w 20 20 m 90 20 l S")]);
    for source in [
        format!("q {dashes} {line} Q"),
        format!("q {dashes} BT 1 Tr /F1 10 Tf 100 105 Td (AB) Tj ET Q"),
        // The other line is drawn in other dashes, or in none.
        format!("q {dashes} {line} [5 5] 0 d 20 20 m 90 20 l S Q"),
        format!("q {dashes} {line} [] 0 d 20 20 m 90 20 l S Q"),
        format!("q {dashes} {line} /GS1 gs 20 20 m 90 20 l S Q"),
        format!("q {dashes} {line} Q 20 20 m 90 20 l S"),
        format!("q {dashes} {line} 20 20 9 9 re f Q"),
    ] {
        let before = page(&source);
        let (doc, _) = redacted(before.clone(), &[AREA]);
        assert!(!holds(&doc, b"2.137") && holds(&doc, b"[] 0 d"), "{source}: {}", content(&doc, 0));
        looks_the_same(&before, &doc, &[AREA]);
    }
    for other in ["20 20 m 90 20 l S", "q 20 20 m 90 20 l S Q", "BT 1 Tr /F1 10 Tf 20 20 Td (AB) Tj ET", "/X0 Do"] {
        let before = page(&format!("q {dashes} {line} {other} Q"));
        let (doc, _) = redacted(before.clone(), &[AREA]);
        assert!(holds(&doc, b"2.137"), "{other}: {}", content(&doc, 0));
        looks_the_same(&before, &doc, &[AREA]);
    }
    keeps("[2.137 1 3.373 2] 0 d\n20 20 m\n90 20 l\nS", "", vec![]);
}

#[test]
fn proof_flags_empty_clip_shading_and_ignores_empty_paint_before_clip_ends() {
    let mesh_obj = stream(
        "/ShadingType 4 /ColorSpace /DeviceGray /BitsPerCoordinate 16 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 300 0 300 0 1]",
        [0, 0x5d, 0xdd, 0x55, 0x55, 0x80, 0, 0x80, 0x00, 0x55, 0x55, 0x80, 0, 0x6a, 0xaa, 0x66, 0x66, 0x80],
    );
    let mut doc = one_page(b"q 0 0 0 0 re W n /Sh0 sh Q", "/Shading << /Sh0 7 0 R >>", vec![mesh_obj]);
    mark(&mut doc, 0, &[AREA], "");
    let snap = Snapshot::capture(&doc, None).unwrap();
    assert!(proof(&doc, &snap).contains("Redaction proof: FAIL"));

    let mut doc = one_page(b"q 100 100 20 20 re W n 0 0 0 0 re f Q", "", vec![]);
    mark(&mut doc, 0, &[AREA], "");
    let snap = Snapshot::capture(&doc, None).unwrap();
    assert!(proof(&doc, &snap).contains("Redaction proof: FAIL"));
}

#[test]
fn partly_redacted_image_keeps_clip_outside_marks() {
    let img = stream("/Type /XObject /Subtype /Image /Width 10 /Height 10 /BitsPerComponent 8 /ColorSpace /DeviceGray", [0x80; 100]);
    let before = one_page(
        b"q 90 95 m 290 95 l 290 125 l 131.37 110 l 90 125 l h W n q 200 0 0 30 90 95 cm /Im0 Do Q Q",
        "/XObject << /Im0 7 0 R >>",
        vec![img],
    );
    let (doc, r) = redacted(before.clone(), &[AREA]);
    assert_eq!(r.images_cleared, 1);
    assert!(!holds(&doc, b"131.37"));
    looks_the_same(&before, &doc, &[AREA]);
}

#[test]
fn soft_mask_dedup_bounds_dag_and_keeps_distinct_caller_scopes() {
    // (a) A DAG of `/Resources`-less (and `/Resources null`) soft-mask groups invoking each other
    // twice per level completes immediately without exponential re-walk.
    let mut objs: Vec<Vec<u8>> = Vec::new();
    let leaf = stream("/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Resources null", b"0 g 10 10 10 10 re f");
    objs.push(leaf); // 7 0 R
    let levels = 20_usize;
    let mut gs_entries = String::new();
    for lvl in 0..levels {
        let child = 7 + lvl * 2;
        let state = format!("<< /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G {child} 0 R >> >>").into_bytes();
        let body = if lvl == 0 { "0 g 10 10 10 10 re f".to_string() } else { format!("q /G{} gs Q q /G{} gs Q", lvl - 1, lvl - 1) };
        let group = stream("/Type /XObject /Subtype /Form /BBox [0 0 300 300]", body.as_bytes());
        gs_entries.push_str(&format!("/G{lvl} {} 0 R ", 8 + lvl * 2));
        objs.push(state);
        objs.push(group);
    }
    let mut doc = one_page(format!("/G{} gs 10 10 10 10 re f", levels - 1).as_bytes(), &format!("/ExtGState << {gs_entries}>>"), objs);
    mark(&mut doc, 0, &[AREA], "");
    let snap = Snapshot::capture(&doc, None).unwrap();
    assert_eq!(proof(&doc, &snap), "");

    // (b) One `/Resources`-less soft-mask group invoked under two forms with distinct `/Resources`
    // at the same CTM checks both caller resource contexts.
    let group = stream("/Type /XObject /Subtype /Form /BBox [0 0 300 300]", b"q /FmX Do Q");
    let gs_mask = b"<< /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 7 0 R >> >>".to_vec();
    let safe_x = stream("/Type /XObject /Subtype /Form /BBox [0 0 300 300]", b"0 0 10 10 re f");
    let bad_x = stream("/Type /XObject /Subtype /Form /BBox [0 0 300 300]", b"100 100 20 20 re f");
    let form_a = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Resources << /ExtGState << /GS1 8 0 R >> /XObject << /FmX 9 0 R >> >>",
        b"/GS1 gs 10 10 10 10 re f",
    );
    let form_b = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Resources << /ExtGState << /GS1 8 0 R >> /XObject << /FmX 10 0 R >> >>",
        b"/GS1 gs 10 10 10 10 re f",
    );
    let mut doc = one_page(b"/FA Do /FB Do", "/XObject << /FA 11 0 R /FB 12 0 R >>", vec![group, gs_mask, safe_x, bad_x, form_a, form_b]);
    mark(&mut doc, 0, &[AREA], "");
    let snap = Snapshot::capture(&doc, None).unwrap();
    assert!(proof(&doc, &snap).contains("Redaction proof: FAIL"));
}

#[test]
fn a_clip_exceeding_comparison_work_limit_is_refused() {
    // One clip with 25,001 `re` subpaths (outline.len() = 100,004) over 10,000 kept paints
    // exceeds `MAX_WORK` (1,000,000,000) on the first clip without calling `cut()`.
    let mut content_buf = String::with_capacity(420_000);
    content_buf.push_str("q 100 100 10 10 re ");
    for _ in 0..25_000 {
        content_buf.push_str("1 1 2 2 re ");
    }
    content_buf.push_str("W n ");
    for _ in 0..10_000 {
        content_buf.push_str("1 1 1 1 re f ");
    }
    content_buf.push('Q');
    let mut doc = one_page(content_buf.as_bytes(), "", vec![]);
    mark(&mut doc, 0, &[AREA], "");
    let err = apply(&mut doc, None).unwrap_err().to_string();
    assert!(err.contains("the clips on a marked page and what is painted through them are too many to compare"), "{err}");
}

#[test]
fn a_stray_clip_and_a_clip_narrowed_past_a_kept_paint_settle_cleanly() {
    // A stray line clip (`outline.bounds()` is `None`) crossing `AREA` between visible endpoints
    // stays during the walk, is held, and settles with no bounds when its inner paint goes.
    let stray = "q 10 110 l 200 110 l W n 10 10 20 20 re f 100 100 10 10 re f Q";
    let (doc, _) = redacted(one_page(stray.as_bytes(), "", vec![]), &[AREA]);
    assert!(!content(&doc, 0).contains("10 110 l"), "{}", content(&doc, 0));

    // A clip with a kept subpath and a crossing triangle (corner inside `AREA`) holds a kept paint
    // outside the kept subpath's bounds; pass 1 drops the trimmed triangle and excludes that paint,
    // causing `settle` to run a second pass and emit an empty clip.
    let resettled = "q 10 10 20 20 re 100 80 m 120 80 l 110 110 l h W n 50 10 15 15 re f Q";
    let (doc, _) = redacted(one_page(resettled.as_bytes(), "", vec![]), &[AREA]);
    assert!(content(&doc, 0).contains("0 0 0 0 re\nW\nn"), "{}", content(&doc, 0));
}

#[test]
fn malformed_path_operators_are_ignored_in_outline() {
    // Missing operands for `l`, `c`, `v`, and `y` take the empty `op.nums::<N>()` branch.
    let source = b"q 10 10 m l c v y 100 100 10 10 re W n Q";
    let (doc, _) = redacted(one_page(source, "", vec![]), &[AREA]);
    assert!(!content(&doc, 0).contains("100 100 10 10 re"), "{}", content(&doc, 0));
}
