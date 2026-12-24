//! Drawings that lie under a mark without painting there themselves: a clip's outline, a soft mask
//! set inside a path, the data of a mesh, a path never painted. Each stayed in the saved file
//! whilst the redaction reported success. The clips and masks almost every page has must stay as
//! they are.

use super::*;
use crate::verify::{ProofOptions, Snapshot};

mod held_clips;
mod held_data;

/// The marked area, and an outline inside it told by its first number.
const AREA: [f64; 4] = [90.0, 95.0, 170.0, 125.0];
const SHAPE: &str = "101.37 100 m 150 100 l 125 120 l h";

/// Every stream of the full save, decoded, and its other objects.
fn saved(doc: &Document) -> Vec<u8> {
    let bytes = write_full(doc, &SaveOptions::default()).unwrap();
    let doc = Document::open(Arc::new(bytes.clone())).unwrap();
    let mut all = bytes;
    for n in 1..200 {
        if let Object::Stream(s) = &*doc.get(ObjRef::new(n, 0)) {
            all.extend(s.decoded().unwrap_or_default());
        }
    }
    all
}

fn holds(doc: &Document, needle: &[u8]) -> bool {
    saved(doc).windows(needle.len()).any(|w| w == needle)
}

fn proof(doc: &Document, snap: &Snapshot) -> String {
    let mut doc = doc.clone();
    doc.require_full_save();
    let proof = snap.prove(&doc, None, &ProofOptions::default());
    if proof.passed() { String::new() } else { proof.to_text() }
}

/// Redact `marks`: both checks then pass.
fn redacted(mut doc: Document, marks: &[[f64; 4]]) -> (Document, Report) {
    mark(&mut doc, 0, marks, "");
    let mut snap = Snapshot::capture(&doc, None).unwrap();
    let report = apply(&mut doc, None).unwrap_or_else(|e| panic!("{e}: {marks:?} on {}", content(&doc, 0)));
    snap.set_overlay_streams(&doc, &report.overlays).unwrap();
    assert_eq!(under(&mut doc, 0, marks), 0, "{}", content(&doc, 0));
    assert_eq!(proof(&doc, &snap), "", "{}", content(&doc, 0));
    (doc, report)
}

/// Both checks notice `needle` before the redaction, which removes it, and pass afterwards.
fn removes_under(mut doc: Document, marks: &[[f64; 4]], needle: &[u8]) -> (Document, Report) {
    assert!(holds(&doc, needle));
    assert!(under(&mut doc, 0, marks) > 0, "the verify pass sees nothing: {}", content(&doc, 0));
    let mut marked = doc.clone();
    mark(&mut marked, 0, marks, "");
    let snap = Snapshot::capture(&marked, None).unwrap();
    let p = proof(&marked, &snap);
    assert!(
        p.contains("Redaction proof: FAIL") && (p.contains("inside the region") || p.contains("under the region")),
        "the proof sees nothing: {p}\n{}",
        content(&marked, 0)
    );
    let (doc, report) = redacted(doc, marks);
    assert!(!holds(&doc, needle), "{}", content(&doc, 0));
    (doc, report)
}

fn removes(doc: Document, needle: &[u8]) -> (Document, Report) {
    removes_under(doc, &[AREA], needle)
}

/// Redacting leaves the page's own content byte for byte.
fn keeps(content_stream: &str, res: &str, extra: Vec<Vec<u8>>) {
    let mut doc = one_page(content_stream.as_bytes(), res, extra);
    assert_eq!(under(&mut doc, 0, &[AREA]), 0, "{content_stream}");
    let (doc, r) = redacted(doc, &[AREA]);
    assert_eq!((r.paths_removed, r.paths_clipped), (0, 0), "{content_stream}");
    let c = content(&doc, 0);
    assert!(c.contains(content_stream), "{content_stream} became {c}");
}

fn refuses(content_stream: &str, res: &str, extra: Vec<Vec<u8>>, reason: &str) {
    let mut doc = one_page(content_stream.as_bytes(), res, extra);
    assert!(under(&mut doc, 0, &[AREA]) > 0, "{content_stream}");
    mark(&mut doc, 0, &[AREA], "");
    let error = apply(&mut doc, None).unwrap_err().to_string();
    assert_eq!(error, format!("page 1 can't be redacted safely: {reason}; the operation was refused"));
}

/// Page 1, drawn at one pixel to the point.
fn picture(doc: &Document) -> pdfcraft_render::RenderedPage {
    let bytes = write_full(doc, &SaveOptions::default()).unwrap();
    let mut r = pdfcraft_render::PageRenderer::new(Arc::new(bytes), pdfcraft_render::RenderConfig::default());
    let out = r.render(pdfcraft_render::RenderRequest { page: 0, scale: 1.0, ..Default::default() });
    assert!(out.error.is_none(), "{:?}", out.error);
    out
}

/// The colour of a point of page 1.
fn pixel(doc: &Document, x: u32, y: u32) -> [u8; 4] {
    let out = picture(doc);
    let at = (((299 - y) * out.width + x) * 4) as usize;
    out.rgba[at..at + 4].try_into().unwrap()
}

/// Outside the marks, and their edges, page 1 looks as it did.
fn looks_the_same(before: &Document, after: &Document, marks: &[[f64; 4]]) {
    looks_within(before, after, marks, 12);
}

/// As [`looks_the_same`], when no colour is out by `limit` or more.
fn looks_within(before: &Document, after: &Document, marks: &[[f64; 4]], limit: u8) {
    let (old, new) = (picture(before), picture(after));
    for (i, (a, b)) in old.rgba.chunks(4).zip(new.rgba.chunks(4)).enumerate() {
        let (x, y) = (f64::from(i as u32 % old.width), f64::from(299 - i as u32 / old.width));
        if marks.iter().any(|m| x > m[0] - 2.0 && x < m[2] + 1.0 && y > m[1] - 2.0 && y < m[3] + 1.0) {
            continue;
        }
        assert!(a.iter().zip(b).all(|(p, q)| p.abs_diff(*q) < limit), "{a:?} became {b:?} at {x} {y}: {}", content(after, 0));
    }
}

const GRADIENT: &str = "/Shading << /Sh0 << /ShadingType 2 /ColorSpace /DeviceGray /Coords [0 0 300 0] /Function << /FunctionType 2 /Domain [0 1] /C0 [0] /C1 [1] /N 1 >> >> >>";

#[test]
fn a_drawing_spelled_as_a_clip_goes() {
    for paint in ["1 0 0 rg 90 95 80 30 re f", "/Sh0 sh", ""] {
        for rule in ["W", "W*"] {
            let doc = one_page(format!("q {SHAPE} {rule} n {paint} Q").as_bytes(), GRADIENT, vec![]);
            let (doc, r) = removes(doc, b"101.37");
            assert_eq!(r.paths_clipped, 1);
            let c = content(&doc, 0);
            // An empty clip in its place, so that nothing it hid shows, and no gradient under it.
            assert!(c.contains("0 0 0 0 re\nW\nn") && !c.contains(" sh"), "{c}");
        }
    }
}

/// A clip reaching out of the mark keeps its part outside, where it goes on hiding what it hid.
#[test]
fn a_clip_partly_under_a_mark_keeps_its_part_outside() {
    // A triangle whose tip is under the mark, and paint that ends below it.
    let source = b"q 40 20 m 260 20 l 131.37 110 l h W n 0 0 1 rg 0 0 300 80 re f Q";
    let before = one_page(source, "", vec![]);
    let (doc, r) = removes(one_page(source, "", vec![]), b"131.37");
    assert_eq!((r.paths_clipped, r.paths_removed), (1, 0));
    assert!(content(&doc, 0).contains("0 0 300 80 re"));
    for (x, y) in [(20, 30), (60, 25), (131, 60), (100, 78), (60, 70), (220, 70), (240, 25), (280, 30)] {
        assert_eq!(pixel(&before, x, y), pixel(&doc, x, y), "at {x} {y}: {}", content(&doc, 0));
    }

    // A painted path goes whole; dropping its clip as well would show the text outside it.
    let source = b"q 40 20 m 260 20 l 131.37 110 l h W f 0 0 1 rg 0 0 300 80 re f Q";
    let (doc, r) = removes(one_page(source, "", vec![]), b"131.37");
    assert_eq!((r.paths_clipped, r.paths_removed), (0, 1));
    assert_eq!(pixel(&doc, 20, 60), [255; 4], "{}", content(&doc, 0));
    assert_eq!(pixel(&doc, 131, 40), [0, 0, 255, 255], "{}", content(&doc, 0));

    // A curve with no point under the mark still runs through it.
    let source = b"q 60 110 m 60 111.37 200 111.37 200 110 c 200 20 l 60 20 l h W n 0 0 1 rg 0 0 300 80 re f Q";
    let (doc, _) = removes(one_page(source, "", vec![]), b"111.37");
    assert_eq!(pixel(&doc, 131, 40), [0, 0, 255, 255]);
    assert_eq!(pixel(&doc, 30, 40), [255; 4]);
}

/// The clips of ordinary pages: around the mark, across it, with a corner or an edge at it.
#[test]
fn a_clip_that_shows_nothing_marked_is_left_alone() {
    for clip in [
        "0 0 300 300 re",
        "0 0 m 300 0 l 300 300 l 0 300 l h",
        "100 0 20 300 re",
        "0 100 300 10 re",
        "120 110 100 100 re",
        "90 125 80 40 re",
        "0 0 300 300 re 200 200 50 50 re",
        "20 20 m 280 20 l 150 290 l h",
        "10 10 m 290 290 l 290 10 l h",
        "0 0 0 0 re",
    ] {
        for rule in ["W", "W*"] {
            // Paint on every side of the mark, of which each clip shows some.
            let paint = "0 0 1 rg\n0 0 300 90 re\nf\n0 130 300 170 re\nf\n0 95 80 30 re\nf";
            keeps(&format!("q\n{clip} {rule} n\n{paint}\nQ"), "", vec![]);
        }
    }
}

fn mask(group: &str) -> Vec<Vec<u8>> {
    vec![
        b"<< /Type /ExtGState /SMask << /Type /Mask /S /Luminosity /G 8 0 R >> >>".to_vec(),
        stream("/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Group << /S /Transparency /CS /DeviceGray >>", group.as_bytes()),
    ]
}

#[test]
fn a_soft_mask_set_inside_a_path_is_redacted() {
    for painted in ["90 95 80 30 re /GS1 gs f", "10 10 20 20 re /GS1 gs 0 g f", "10 10 20 20 re /GS1 gs W n"] {
        let doc = one_page(painted.as_bytes(), "/ExtGState << /GS1 7 0 R >>", mask(&format!("1 g {SHAPE} f 1 g 5 5 80 80 re f")));
        let (doc, _) = removes(doc, b"101.37");
        assert!(holds(&doc, b"5 5 80 80 re"), "the rest of the mask stays");
    }
    keeps("10 10 20 20 re\n/GS1 gs\nf", "/ExtGState << /GS1 7 0 R >>", mask("1 g 5 5 80 80 re f"));
}

/// A free-form triangle mesh over 0 to 300 both ways: its vertices.
fn mesh(vertices: &[(u16, u16)]) -> Vec<u8> {
    let data: Vec<u8> = vertices
        .iter()
        .flat_map(|(x, y)| {
            let at = |v: u16| (f64::from(v) / 300.0 * 65535.0) as u16;
            [&[0][..], &at(*x).to_be_bytes(), &at(*y).to_be_bytes(), &[200]].concat()
        })
        .collect();
    stream("/ShadingType 4 /ColorSpace /DeviceGray /BitsPerCoordinate 16 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [0 300 0 300 0 1]", &data)
}

/// The first vertex of `mesh(&[(110, 100), ..])` as it is stored.
const VERTEX: [u8; 4] = [0x5d, 0xdd, 0x55, 0x55];
const MESH_REASON: &str = "that is still painted outside the marks holds mesh points or colour changes from under one";

#[test]
fn a_mesh_under_a_mark_goes_with_its_data() {
    let marked = [(110, 100), (150, 100), (125, 120)];
    let (doc, r) = removes(one_page(b"/Sh0 sh", "/Shading << /Sh0 7 0 R >>", vec![mesh(&marked)]), &VERTEX);
    assert_eq!(r.paths_removed, 1);
    assert!(!content(&doc, 0).contains("sh"));
    // A mesh that reaches further, clipped to the mark.
    let wide = [(110, 100), (290, 100), (125, 290)];
    removes(one_page(b"q 95 98 60 20 re W n /Sh0 sh Q", "/Shading << /Sh0 7 0 R >>", vec![mesh(&wide)]), &VERTEX);
    // In a form, with resources of its own or its caller's.
    for (own, page) in [("/Resources << /Shading << /Sh0 7 0 R >> >>", ""), ("", "/Shading << /Sh0 7 0 R >>")] {
        let form = stream(&format!("/Type /XObject /Subtype /Form /BBox [0 0 300 300] {own}"), b"/Sh0 sh");
        removes(one_page(b"/Fm0 Do", &format!("/XObject << /Fm0 8 0 R >> {page}"), vec![mesh(&marked), form]), &VERTEX);
    }
    // As the pattern of a path under the mark, on the page and in a form.
    let pattern = b"<< /Type /Pattern /PatternType 2 /Shading 7 0 R >>".to_vec();
    let fill = b"/Pattern cs /P0 scn 95 98 60 20 re f";
    let mut doc = one_page(fill, "/Pattern << /P0 8 0 R >>", vec![mesh(&marked), pattern.clone()]);
    mark(&mut doc, 0, &[AREA], "");
    assert_eq!(apply(&mut doc, None).unwrap().patterns_removed, 1);
    assert!(!holds(&doc, &VERTEX));
    let form = stream("/Type /XObject /Subtype /Form /BBox [0 0 300 300] /Resources << /Pattern << /P0 8 0 R >> >>", fill);
    let mut doc = one_page(b"/Fm0 Do", "/XObject << /Fm0 9 0 R >>", vec![mesh(&marked), pattern, form]);
    mark(&mut doc, 0, &[AREA], "");
    assert_eq!(apply(&mut doc, None).unwrap().patterns_removed, 1);
    assert!(!holds(&doc, &VERTEX));
}

#[test]
fn a_mesh_with_data_under_a_mark_and_paint_outside_it_is_refused() {
    let wide = mesh(&[(110, 100), (290, 100), (125, 290)]);
    refuses("/Sh0 sh", "/Shading << /Sh0 7 0 R >>", vec![wide.clone()], &format!("a shading {MESH_REASON}"));
    let pattern = b"<< /Type /Pattern /PatternType 2 /Shading 7 0 R >>".to_vec();
    let fill = "/Pattern cs /P0 scn 200 150 20 20 re f";
    refuses(fill, "/Pattern << /P0 8 0 R >>", vec![wide.clone(), pattern], &format!("a shading pattern {MESH_REASON}"));
    // Samples fill the whole domain of a function-based shading.
    let samples = stream("/FunctionType 0 /Domain [0 1 0 1] /Range [0 1] /Size [2 2] /BitsPerSample 8", b"\x00\x40\x80\xff");
    let sampled = b"<< /ShadingType 1 /ColorSpace /DeviceGray /Matrix [300 0 0 300 0 0] /Function 7 0 R >>".to_vec();
    refuses("/Sh0 sh", "/Shading << /Sh0 8 0 R >>", vec![samples, sampled], &format!("a shading {MESH_REASON}"));
    let broken = stream("/ShadingType 4 /ColorSpace /DeviceGray /BitsPerCoordinate 16", b"\x00");
    refuses("/Sh0 sh", "/Shading << /Sh0 7 0 R >>", vec![broken], "a mesh or sampled shading that may reach under a mark can't be read");
}

/// The same mesh drawn on another page, outside the marks, would keep its data in the file.
#[test]
fn a_mesh_another_page_still_draws_is_refused() {
    let marked = mesh(&[(110, 100), (150, 100), (125, 120)]);
    let pattern = b"<< /Type /Pattern /PatternType 2 /Shading 6 0 R >>".to_vec();
    for draw in ["/Sh0 sh", "/Pattern cs /P0 scn 95 98 60 20 re f"] {
        let page = |own: &str| format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 5 0 R /Resources << {own} >> >>").into_bytes();
        let res = "/Shading << /Sh0 6 0 R >> /Pattern << /P0 7 0 R >>";
        let (first, second) = if draw.contains("sh") { ("/Shading << /Sh0 6 0 R >>", res) } else { ("/Pattern << /P0 7 0 R >>", res) };
        let mut doc = pdf(vec![
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
            page(first),
            page(second),
            stream("", draw.as_bytes()),
            marked.clone(),
            pattern.clone(),
        ]);
        mark(&mut doc, 0, &[AREA], "");
        assert_eq!(apply(&mut doc, None), Err(RedactError::StillUsed(vec![1])), "{draw}");
    }
}

/// The mesh of a pattern whose paint was removed must not stay for another page that draws it.
#[test]
fn the_mesh_of_a_removed_pattern_another_page_draws_is_refused() {
    let page = |contents: u8, res: &str| {
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents {contents} 0 R /Resources << {res} >> >>").into_bytes()
    };
    let mut doc = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
        page(5, "/Pattern << /P0 7 0 R >>"),
        page(8, "/Shading << /Sh0 6 0 R >>"),
        stream("", b"/Pattern cs /P0 scn 95 98 60 20 re f"),
        mesh(&[(110, 100), (150, 100), (125, 120)]),
        b"<< /Type /Pattern /PatternType 2 /Shading 6 0 R >>".to_vec(),
        stream("", b"/Sh0 sh"),
    ]);
    mark(&mut doc, 0, &[AREA], "");
    assert_eq!(apply(&mut doc, None), Err(RedactError::StillUsed(vec![1])));
}

/// A mesh with no point under the mark, drawn across it or clipped away from it, is not refused.
#[test]
fn a_mesh_with_no_data_under_a_mark_stays() {
    let across = mesh(&[(20, 20), (280, 20), (150, 290)]);
    let (doc, _) = redacted(one_page(b"/Sh0 sh", "/Shading << /Sh0 7 0 R >>", vec![across]), &[AREA]);
    let c = content(&doc, 0);
    assert!(c.find("W*").zip(c.find("/Sh0 sh")).is_some_and(|(w, s)| w < s), "{c}");

    let wide = mesh(&[(110, 100), (290, 100), (125, 290)]);
    keeps("q\n200 200 20 20 re\nW\nn\n/Sh0 sh\nQ", "/Shading << /Sh0 7 0 R >>", vec![wide]);
}

#[test]
fn a_path_never_painted_goes() {
    let (doc, r) = removes(one_page(format!("{SHAPE} 0 0 1 rg n 10 10 20 20 re f").as_bytes(), "", vec![]), b"101.37");
    assert_eq!(r.paths_removed, 1);
    let c = content(&doc, 0);
    assert!(c.contains("0 0 1 rg") && c.contains("10 10 20 20 re\nf"), "the colour set inside the path stays: {c}");
    // A line has no height, and lies under the mark all the same.
    removes(one_page(b"101.37 110 m 150 110 l n", "", vec![]), b"101.37");
    // Left open where a page or a form ends.
    removes(one_page(SHAPE.as_bytes(), "", vec![]), b"101.37");
    let form = stream("/Type /XObject /Subtype /Form /BBox [0 0 300 300]", SHAPE.as_bytes());
    removes(one_page(b"1 0 0 rg /Fm0 Do f", "/XObject << /Fm0 7 0 R >>", vec![form]), b"101.37");

    keeps("200 200 20 20 re\nn", "", vec![]);
    // A page fill turned off, which adding a background does and removing it undoes.
    keeps("1 g\n0 0 300 300 re\nn", "", vec![]);
    let form = stream("/Type /XObject /Subtype /Form /BBox [0 0 300 300]", b"200 200 20 20 re");
    keeps("/Fm0 Do", "/XObject << /Fm0 7 0 R >>", vec![form]);
}

/// Marks that overlap, touch or lie in one another cut a shading, and an outline, as one.
#[test]
fn marks_that_overlap_or_touch_cut_as_one() {
    let sets: [&[[f64; 4]]; 5] = [
        &[[50.0, 110.0, 250.0, 124.0], [100.0, 100.0, 200.0, 112.0]],
        &[[90.0, 95.0, 170.0, 125.0], [100.0, 100.0, 120.0, 110.0]],
        &[[60.0, 60.0, 120.0, 120.0], [120.0, 60.0, 180.0, 120.0]],
        &[[60.0, 60.0, 120.0, 120.0], [120.0, 60.0, 180.0, 120.0], [100.0, 80.0, 140.0, 100.0]],
        &[[90.0, 95.0, 150.0, 125.0], [110.0, 95.0, 170.0, 125.0]],
    ];
    for marks in sets {
        for source in ["/Sh0 sh", "q 0.6 0.8 -0.8 0.6 130 -60 cm /Sh0 sh Q", "q 300 0 0 -300 0 300 cm 0.01 0 0 0.01 0 0 cm /Sh0 sh Q"] {
            let before = one_page(source.as_bytes(), GRADIENT, vec![]);
            let (doc, _) = redacted(before.clone(), marks);
            assert!(content(&doc, 0).contains("/Sh0 sh"));
            looks_the_same(&before, &doc, marks);
        }
        let source = b"q 40 20 m 260 20 l 131.37 109 l h W n 0 0 1 rg 0 0 300 55 re f Q";
        let before = one_page(source, "", vec![]);
        let (doc, _) = removes_under(before.clone(), marks, b"131.37");
        looks_the_same(&before, &doc, marks);
    }
    // A vertex in the middle of what two marks share is one like any other.
    let marks = [[90.0, 95.0, 150.0, 125.0], [110.0, 95.0, 170.0, 125.0]];
    removes_under(one_page(b"q 130 110 m 290 290 l 280.37 20 l h W n Q", "", vec![]), &marks, b"130 110 m");
}

/// A form drawn twice is cut with the marks of both draws, which a check of one does not know, and
/// the outline covers a corner where they overlap.
#[test]
fn a_form_drawn_under_different_marks_is_cut_with_all_of_them() {
    let form = stream(
        "/Type /XObject /Subtype /Form /BBox [0 0 300 150] /Resources << >>",
        b"q 40 20 m 260 20 l 250 145 l 131.37 110 l h W n 0 0 1 rg 0 0 300 80 re f Q",
    );
    let before = one_page(b"/Fm0 Do q 1 0 0 1 0.1 150.3 cm /Fm0 Do Q", "/XObject << /Fm0 7 0 R >>", vec![form]);
    let marks = [[90.0, 95.0, 170.0, 125.0], [100.0, 240.0, 180.0, 270.0]];
    let (doc, r) = removes_under(before.clone(), &marks, b"131.37");
    assert_eq!((r.paths_clipped, r.shared_redacted), (2, 2));
    looks_the_same(&before, &doc, &marks);
}

const BARS: &str = "101.37 0 2 300 re 105 0 1 300 re 113.73 0 1 300 re 131 0 2 300 re";
const STROKES: &str = "101.37 20 m 104 20 l 114 200 l 111 200 l h 117.91 20 m 120 20 l 108 200 l 105 200 l h";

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
