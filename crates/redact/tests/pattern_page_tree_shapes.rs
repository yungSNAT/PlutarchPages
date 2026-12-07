//! Pattern redaction over unusual page trees -- cyclic, deep, wide, inconsistent, packed in
//! object streams, or reached only through `/Parent` -- and over Type 3 fonts reached other than
//! by `Tf` in the scope that paints. Each test reads the saved bytes back.

mod common;

use std::sync::Arc;

use common::*;
use pdfcraft_cos::{Document, SaveOptions, write_full};
use pdfcraft_redact::apply;
use pdfcraft_testkit::stream_obj;

/// Round-trip through a full save with object streams, so every dictionary lives in one.
fn packed(doc: &Document) -> Document {
    Document::open(Arc::new(write_full(doc, &SaveOptions { object_streams: true, ..SaveOptions::default() }).unwrap())).unwrap()
}

/// The root `/Pages` node carries a `/Parent` to a node outside the `/Kids` tree that names the
/// pattern. A full save follows that `/Parent`, so the node and the cell are written.
#[test]
fn a_node_reached_only_through_the_roots_parent_does_not_keep_the_pruned_cell() {
    let doc = open(vec![
        catalog(),
        format!("<< /Type /Pages /Kids [3 0 R] /Count 1 /Parent 7 0 R /Resources {RES} >>").into_bytes(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 500 300] /Contents 5 0 R >>".to_vec(),
        FONT.to_vec(),
        stream_obj("", CONTENT),
        stream_obj(PATTERN, TEXT_CELL),
        format!("<< /Type /Pages /Kids [] /Count 0 /Resources {RES} >>").into_bytes(),
    ]);
    confidential_or_refused(doc, 0);
}
/// As above, one level down: an intermediate node in `/Kids` whose `/Parent` leads elsewhere.
#[test]
fn a_node_reached_only_through_an_intermediate_parent_does_not_keep_the_pruned_cell() {
    let doc = open(vec![
        catalog(),
        b"<< /Type /Pages /Kids [8 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 8 0 R /MediaBox [0 0 500 300] /Contents 5 0 R >>".to_vec(),
        FONT.to_vec(),
        stream_obj("", CONTENT),
        stream_obj(PATTERN, TEXT_CELL),
        format!("<< /Type /Pages /Kids [] /Count 0 /Resources {RES} >>").into_bytes(),
        format!("<< /Type /Pages /Parent 7 0 R /Kids [3 0 R] /Count 1 /Resources {RES} >>").into_bytes(),
    ]);
    confidential_or_refused(doc, 0);
}
/// `/Parent` cycles: the root's parent is itself, and the page's chain loops through it.
#[test]
fn a_parent_cycle_is_confidential_or_refused() {
    let doc = open(vec![
        catalog(),
        format!("<< /Type /Pages /Kids [3 0 R] /Count 1 /Parent 2 0 R /Resources {RES} >>").into_bytes(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 500 300] /Contents 5 0 R >>".to_vec(),
        FONT.to_vec(),
        stream_obj("", CONTENT),
        stream_obj(PATTERN, TEXT_CELL),
    ]);
    confidential_or_refused(doc, 0);
}
/// A page 5,000 levels below the root that holds the pattern (past `resource_source`'s 4,096).
#[test]
fn a_very_deep_tree_is_confidential_or_refused() {
    const DEPTH: usize = 5000;
    let mut objs = vec![
        catalog(),
        format!("<< /Type /Pages /Kids [7 0 R] /Count 1 /Resources {RES} >>").into_bytes(),
        format!("<< /Type /Page /Parent {} 0 R /MediaBox [0 0 500 300] /Contents 5 0 R >>", 7 + DEPTH - 1).into_bytes(),
        FONT.to_vec(),
        stream_obj("", CONTENT),
        stream_obj(PATTERN, TEXT_CELL),
    ];
    for i in 0..DEPTH {
        let num = 7 + i;
        let parent = if i == 0 { 2 } else { num - 1 };
        let kid = if i + 1 == DEPTH { 3 } else { num + 1 };
        objs.push(format!("<< /Type /Pages /Parent {parent} 0 R /Kids [{kid} 0 R] /Count 1 >>").into_bytes());
    }
    confidential_or_refused(doc_or(objs), 0);
}
fn doc_or(objs: Vec<Vec<u8>>) -> Document {
    open(objs)
}
/// The shadowed-root and missing-parent shapes again, with every dictionary in object streams.
#[test]
fn page_tree_shapes_in_object_streams_are_confidential_or_refused() {
    let shadowed = open(vec![
        catalog(),
        format!("<< /Type /Pages /Kids [7 0 R] /Count 1 /Resources {RES} >>").into_bytes(),
        b"<< /Type /Page /Parent 7 0 R /MediaBox [0 0 500 300] /Contents 5 0 R >>".to_vec(),
        FONT.to_vec(),
        stream_obj("", CONTENT),
        stream_obj(PATTERN, TEXT_CELL),
        format!("<< /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 1 /Resources {RES} >>").into_bytes(),
    ]);
    assert!(confidential_or_refused(packed(&shadowed), 0), "the shadowed root applies");
    let missing = open(vec![
        catalog(),
        format!("<< /Type /Pages /Kids [3 0 R] /Count 1 /Resources {RES} >>").into_bytes(),
        b"<< /Type /Page /MediaBox [0 0 500 300] /Contents 5 0 R >>".to_vec(),
        FONT.to_vec(),
        stream_obj("", CONTENT),
        stream_obj(PATTERN, TEXT_CELL),
    ]);
    confidential_or_refused(packed(&missing), 0);
}
/// The shadowed root's `/Resources` object is also a form's resources, drawn outside the mark on
/// the redacted page: unlinking from the root must not reach through to the form.
#[test]
fn a_root_resource_dictionary_shared_with_a_form_is_confidential_or_refused() {
    let doc = open(vec![
        catalog(),
        b"<< /Type /Pages /Kids [7 0 R] /Count 1 /Resources 9 0 R >>".to_vec(),
        b"<< /Type /Page /Parent 7 0 R /MediaBox [0 0 500 300] /Contents 5 0 R >>".to_vec(),
        FONT.to_vec(),
        stream_obj("", b"BT /F1 20 Tf 40 250 Td (PUBLIC) Tj ET\n/Pattern cs /P0 scn 35 110 170 35 re f\nq 1 0 0 1 300 200 cm /Fm Do Q\n"),
        stream_obj(PATTERN, TEXT_CELL),
        b"<< /Type /Pages /Parent 2 0 R /Kids [3 0 R] /Count 1 /Resources << /Font << /F1 4 0 R >> /Pattern << /P0 6 0 R >> /XObject << /Fm 8 0 R >> >> >>".to_vec(),
        stream_obj("/Type /XObject /Subtype /Form /BBox [0 0 100 50] /Resources 9 0 R", b"0 0 1 rg 0 0 50 20 re f\n"),
        RES.as_bytes().to_vec(),
    ]);
    confidential_or_refused(doc, 0);
}
/// A document of 17,000 pages whose first page names a pattern: only that page has patterns.
/// Redacting it should apply as it does in a short document.
#[test]
fn a_long_document_with_a_pattern_on_one_page_still_applies() {
    const PAGES: usize = 17_000;
    let kids: String = (0..PAGES).map(|i| format!("{} 0 R ", if i == 0 { 3 } else { 7 + i - 1 })).collect();
    let mut objs = vec![
        catalog(),
        format!("<< /Type /Pages /Kids [{kids}] /Count {PAGES} >>").into_bytes(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 500 300] /Contents 5 0 R /Resources {RES} >>").into_bytes(),
        FONT.to_vec(),
        stream_obj("", CONTENT),
        stream_obj(PATTERN, TEXT_CELL),
    ];
    for _ in 1..PAGES {
        objs.push(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 500 300] >>".to_vec());
    }
    let mut doc = open(objs);
    mark(&mut doc, 0);
    let result = apply(&mut doc, None);
    assert!(result.is_ok(), "a long document refuses: {result:?}");
    assert!(!saved_contains(&doc, SECRET));
}
/// Control for the above: the same with 1,000 pages.
#[test]
fn control_a_shorter_document_with_a_pattern_on_one_page_applies() {
    const PAGES: usize = 1000;
    let kids: String = (0..PAGES).map(|i| format!("{} 0 R ", if i == 0 { 3 } else { 7 + i - 1 })).collect();
    let mut objs = vec![
        catalog(),
        format!("<< /Type /Pages /Kids [{kids}] /Count {PAGES} >>").into_bytes(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 500 300] /Contents 5 0 R /Resources {RES} >>").into_bytes(),
        FONT.to_vec(),
        stream_obj("", CONTENT),
        stream_obj(PATTERN, TEXT_CELL),
    ];
    for _ in 1..PAGES {
        objs.push(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 500 300] >>".to_vec());
    }
    let mut doc = open(objs);
    mark(&mut doc, 0);
    assert!(apply(&mut doc, None).is_ok());
    assert!(!saved_contains(&doc, SECRET));
}

/// The Type 3 font without `/Resources` is selected through an ExtGState `/Font` entry, not `Tf`.
#[test]
fn a_type3_font_set_by_extgstate_keeps_the_page_pattern_it_paints_with() {
    let mut doc = open(vec![
        catalog(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 500 300] /Contents 5 0 R /Resources << /Font << /F1 4 0 R >> /ExtGState << /G 9 0 R >> /Pattern << /P0 6 0 R >> >> >>".to_vec(),
        FONT.to_vec(),
        stream_obj("", b"/G gs BT 300 230 Td (a) Tj ET\n/Pattern cs /P0 scn 35 110 170 35 re f\n"),
        stream_obj(PATTERN, BLUE_CELL),
        T3.to_vec(),
        stream_obj("", b"40 0 d0 /Pattern cs /P0 scn 0 0 40 40 re f\n"),
        b"<< /Type /ExtGState /Font [7 0 R 1] >>".to_vec(),
    ]);
    let before = glyph_pixel(&doc, 320, 50);
    assert_eq!(before, vec![0, 0, 255], "the glyph paints with the page pattern before the redaction");
    mark(&mut doc, 0);
    let report = apply(&mut doc, None).unwrap();
    assert_eq!(glyph_pixel(&doc, 320, 50), before, "the unmarked glyph lost its pattern paint ({report:?})");
}
/// The Type 3 font without `/Resources` is shown inside a form that has its own `/Resources`
/// (with no `/Pattern`); the page paints `/P0` under the mark.
#[test]
fn a_type3_glyph_in_a_form_with_resources_renders_the_same_after_the_redaction() {
    let mut doc = open(vec![
        catalog(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 500 300] /Contents 5 0 R /Resources << /Font << /F1 4 0 R >> /XObject << /Fm 9 0 R >> /Pattern << /P0 6 0 R >> >> >>".to_vec(),
        FONT.to_vec(),
        stream_obj("", b"/Fm Do\n/Pattern cs /P0 scn 35 110 170 35 re f\n"),
        stream_obj(PATTERN, BLUE_CELL),
        T3.to_vec(),
        stream_obj("", b"40 0 d0 /Pattern cs /P0 scn 0 0 40 40 re f\n"),
        stream_obj("/Type /XObject /Subtype /Form /BBox [0 0 500 300] /Resources << /Font << /T3 7 0 R >> >>", b"BT /T3 1 Tf 300 230 Td (a) Tj ET\n"),
    ]);
    let before = glyph_pixel(&doc, 320, 50);
    mark(&mut doc, 0);
    let report = apply(&mut doc, None).unwrap();
    assert_eq!(glyph_pixel(&doc, 320, 50), before, "the unmarked glyph renders differently ({report:?}, before {before:?})");
}
