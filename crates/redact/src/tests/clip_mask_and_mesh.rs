//! Drawings that lie under a mark without painting there themselves: a clip's outline, a soft mask
//! set inside a path, the data of a mesh, a path never painted. Each stayed in the saved file
//! whilst the redaction reported success. The clips and masks almost every page has must stay as
//! they are.

use super::*;
use crate::verify::{ProofOptions, Snapshot};

mod held_clips;
mod held_data;
mod held_resources;
mod visibility;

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
