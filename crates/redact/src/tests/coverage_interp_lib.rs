// Copyright 2026 Ryan Duguid
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Targeted unit tests for coverage of `interp.rs`, `interp/prune.rs` and `lib.rs`.

use super::*;

#[test]
fn interp_malformed_ops_type0_without_encoding_and_bare_bdc() {
    let mut doc = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Resources << /Font << /F1 4 0 R /F2 6 0 R >> >> >>".to_vec(),
        FONT.replace("95 0 R", "5 0 R").into_bytes(),
        widths(),
        // Type0 font with no /Encoding exercises the fallback arm of `is_vertical`.
        b"<< /Type /Font /Subtype /Type0 /BaseFont /X >>".to_vec(),
    ]);
    let page = pdfcraft_model::pages(&doc).swap_remove(0);
    let res = page.dict.get(b"Resources").and_then(|r| doc.resolve(r).as_dict().cloned()).unwrap();
    let mut rep = Report::default();
    let mut images = pdfcraft_cos::ImageBudget::with_work(0);
    let ops = b"0.5 scn 1 2 cm BDC 100 100 60 20 re f EMC BT /F2 10 Tf 10 Td 1 2 Tm /F1 10 Tf 10 200 Td [(AB) /NonNum (CD)] TJ ET";
    let out = {
        let mut scope = Scope::new(&[[90.0, 95.0, 170.0, 125.0]], Mode::Apply, &mut rep, pdfcraft_cos::DecodeBudget::page(), &mut images);
        process(&mut doc, &mut scope, &[ops.to_vec()], &res, pdfcraft_content::Matrix::IDENTITY)
    };
    assert!(!out.vertical && !out.unparsed);
    assert_eq!((rep.paths_removed, rep.replacement_text), (1, 0));
}

#[test]
fn interp_image_partly_then_wholly_covered_drops_cleared_copy() {
    const PIXELS: [u8; 8] = [0xCA, 0xFE, 0xBA, 0xBE, 0x11, 0x22, 0x33, 0x44];
    let img = stream("/Type /XObject /Subtype /Image /Width 8 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", PIXELS);
    let mut doc = one_page(b"q 80 0 0 10 10 10 cm /Scan Do Q q 80 0 0 10 10 100 cm /Scan Do Q", "/XObject << /Scan 7 0 R >>", vec![img]);
    // First draw is partly covered (enters `out.cleared`); second draw is wholly covered (`out.gone`).
    mark(&mut doc, 0, &[[0.0, 0.0, 50.0, 30.0], [0.0, 90.0, 120.0, 120.0]], "");
    let r = apply(&mut doc, None).unwrap();
    assert_eq!((r.images_cleared, r.images_removed), (1, 2), "{r:?}");
    assert!(!content(&doc, 0).contains(" Do"));
    assert!(!saved_streams_hold(&doc, &PIXELS[..4]));
}

#[test]
fn interp_removed_sink_skips_uncovered_glyphs_in_same_string() {
    let mut doc = one_page(b"BT /F1 10 Tf 10 100 Td (AB1234CD) Tj ET", "", vec![]);
    let page = pdfcraft_model::pages(&doc).swap_remove(0);
    let mut budget = pdfcraft_cos::DecodeBudget::page();
    let (_, data) = page_streams_within(&doc, &page.dict, 0, &mut budget).unwrap();
    let res = page.dict.get(b"Resources").and_then(|r| doc.resolve(r).as_dict().cloned()).unwrap();
    let mut rep = Report::default();
    let mut images = pdfcraft_cos::ImageBudget::with_work(0);
    let removed = {
        let mut scope = Scope::new(&[[20.0, 95.0, 40.0, 110.0]], Mode::Apply, &mut rep, budget, &mut images);
        scope.removed = Some(Vec::new());
        process(&mut doc, &mut scope, &data, &res, pdfcraft_content::Matrix::IDENTITY);
        scope.removed.take().unwrap()
    };
    assert_eq!(removed.len(), 1);
    assert_eq!((removed[0].rect, removed[0].codes), (0, 4));
    assert_eq!(removed[0].raw, b"1234");
    assert_eq!(rep.glyphs, 4);
}

#[test]
fn interp_rotated_image_whose_bbox_hits_mark_but_no_pixel_does_is_kept() {
    let img = stream("/Type /XObject /Subtype /Image /Width 4 /Height 4 /ColorSpace /DeviceGray /BitsPerComponent 8", [0xFFu8; 16]);
    // 45-degree rotated square spans [90, 100, 110, 120], but its corner [90, 100, 92, 102] touches no pixel.
    let mut doc = one_page(b"q 10 10 -10 10 100 100 cm /Im0 Do Q", "/XObject << /Im0 7 0 R >>", vec![img]);
    mark(&mut doc, 0, &[[90.0, 100.0, 92.0, 102.0]], "");
    let r = apply(&mut doc, None).unwrap();
    assert_eq!((r.images_cleared, r.images_removed), (0, 0), "{r:?}");
    assert!(content(&doc, 0).contains("/Im0 Do"));
}

#[test]
fn interp_shared_form_whose_mapped_mark_overflows_to_infinity_is_refused() {
    let shrink = "0.0000000001 0 0 0.0000000001 0 0 cm ".repeat(15);
    let grow = "10000000000 0 0 10000000000 0 0 cm ".repeat(20);
    let body = format!("q {shrink}/Fm Do Q q {grow}/Fm Do Q");
    let form = stream("/Type /XObject /Subtype /Form", b"");
    let mut doc = one_page(body.as_bytes(), "/XObject << /Fm 7 0 R >>", vec![form]);
    mark(&mut doc, 0, &[[10.0, 10.0, 20.0, 20.0]], "");
    assert_eq!(apply(&mut doc, None), Err(RedactError::SharedForm(vec![0])));
}

#[test]
fn prune_null_resources_skipped_by_unlink_helpers() {
    let mut doc = Document::new_empty();
    let pages = doc.get(doc.root().unwrap()).as_dict().unwrap().reference(b"Pages").unwrap();
    let page = doc.add(Object::Dict(Dict::from_iter([
        (b"Type".to_vec(), Object::name("Page")),
        (b"Parent".to_vec(), Object::Ref(pages)),
        (b"Resources".to_vec(), Object::Dict(Dict::new())),
    ])));
    doc.update_dict(pages, |d| {
        d.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(page)]));
        d.set(b"Count".to_vec(), Object::Int(1));
        d.set(b"Resources".to_vec(), Object::Null);
    })
    .unwrap();

    assert_eq!(interp::unlink_undrawn(&mut doc).unwrap(), 0);
    interp::unlink_doomed(&mut doc, &[ObjRef::new(99, 0)], &[]).unwrap();
    interp::unlink_pruned_patterns(&mut doc, &[ObjRef::new(99, 0)]).unwrap();
}

#[test]
fn prune_unlink_undrawn_handles_nameless_do_and_state_dict_appearances() {
    let img = || stream("/Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray /BitsPerComponent 8", [0xFFu8]);
    let mut doc = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << /XObject << /Kept 5 0 R /Unused 6 0 R >> >> /Annots [7 0 R] >>"
            .to_vec(),
        stream("", b"123 Do"),
        img(),
        img(),
        b"<< /Type /Annot /Subtype /Widget /Rect [0 0 10 10] /AP << /N << /On 8 0 R >> >> >>".to_vec(),
        stream("/Type /XObject /Subtype /Form /BBox [0 0 10 10]", b"/Kept Do"),
    ]);
    assert_eq!(interp::unlink_undrawn(&mut doc).unwrap(), 1);
    let page = pdfcraft_model::pages(&doc).swap_remove(0);
    let res = doc.resolve(page.dict.get(b"Resources").unwrap()).as_dict().cloned().unwrap();
    let xo = doc.resolve(res.get(b"XObject").unwrap()).as_dict().cloned().unwrap();
    assert!(xo.contains(b"Kept") && !xo.contains(b"Unused"));
}

#[test]
fn prune_names_drawn_respects_form_budget_on_type3_fonts_and_streams() {
    let outer = 500;
    let exact_inner = pdfcraft_cos::MAX_PAGE_FORMS / outer - 1;
    assert_eq!(outer * (exact_inner + 1), pdfcraft_cos::MAX_PAGE_FORMS);

    let build_doc = |inner_count: usize| -> Document {
        let mut doc = Document::new_empty();
        let pages = doc.get(doc.root().unwrap()).as_dict().unwrap().reference(b"Pages").unwrap();
        let t3_leaf = doc.add(Object::Dict(Dict::from_iter([
            (b"Type".to_vec(), Object::name("Font")),
            (b"Subtype".to_vec(), Object::name("Type3")),
            (b"Resources".to_vec(), Object::Dict(Dict::new())),
        ])));
        let mid_fonts: Dict = (0..inner_count).map(|i| (format!("L{i}").into_bytes(), Object::Ref(t3_leaf))).collect();
        let mid_res = doc.add(Object::Dict(Dict::from_iter([(b"Font".to_vec(), Object::Dict(mid_fonts))])));
        let t3_mid = doc.add(Object::Dict(Dict::from_iter([
            (b"Type".to_vec(), Object::name("Font")),
            (b"Subtype".to_vec(), Object::name("Type3")),
            (b"Resources".to_vec(), Object::Ref(mid_res)),
        ])));
        let form = doc.add(Object::Stream(Stream::from_raw(
            Dict::from_iter([(b"Type".to_vec(), Object::name("XObject")), (b"Subtype".to_vec(), Object::name("Form"))]),
            Vec::new(),
        )));
        let page_fonts: Dict = (0..outer).map(|i| (format!("M{i}").into_bytes(), Object::Ref(t3_mid))).collect();
        let page_res = Dict::from_iter([
            (b"XObject".to_vec(), Object::Dict(Dict::from_iter([(b"Fm".to_vec(), Object::Ref(form))]))),
            (b"Font".to_vec(), Object::Dict(page_fonts)),
        ]);
        let page = doc.add(Object::Dict(Dict::from_iter([
            (b"Type".to_vec(), Object::name("Page")),
            (b"Parent".to_vec(), Object::Ref(pages)),
            (b"Resources".to_vec(), Object::Dict(page_res)),
        ])));
        doc.update_dict(pages, |d| {
            d.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(page)]));
            d.set(b"Count".to_vec(), Object::Int(1));
        })
        .unwrap();
        doc
    };

    // Exact budget consumed by Type 3 font resources leaves 0 entries for the queued Form stream.
    let mut doc_stream_cap = build_doc(exact_inner);
    assert_eq!(interp::unlink_undrawn(&mut doc_stream_cap).unwrap(), 0);

    // One more leaf font per mid font exhausts the budget inside the Type 3 font loop itself.
    let mut doc_font_cap = build_doc(exact_inner + 1);
    assert_eq!(interp::unlink_undrawn(&mut doc_font_cap).unwrap(), 0);
}

#[test]
fn prune_unlink_doomed_refuses_deep_inheriting_forms_and_unindexed_pages() {
    // Subcase A: MAX_DEPTH + 1 forms without /Resources hit the depth guard in `names_content_draws`.
    let mut doc = Document::new_empty();
    let pages = doc.get(doc.root().unwrap()).as_dict().unwrap().reference(b"Pages").unwrap();
    let depth = interp::MAX_DEPTH + 1;
    let mut xo = Dict::new();
    for k in 0..depth {
        let next = k + 1;
        let body = if next < depth { format!("/Fm{next} Do").into_bytes() } else { Vec::new() };
        let form = doc.add(Object::Stream(Stream::from_raw(
            Dict::from_iter([(b"Type".to_vec(), Object::name("XObject")), (b"Subtype".to_vec(), Object::name("Form"))]),
            body,
        )));
        xo.set(format!("Fm{k}").into_bytes(), Object::Ref(form));
    }
    let doomed = doc.add(Object::Dict(Dict::new()));
    xo.set(b"Doomed".to_vec(), Object::Ref(doomed));
    let contents = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"/Fm0 Do".to_vec())));
    let page = doc.add(Object::Dict(Dict::from_iter([
        (b"Type".to_vec(), Object::name("Page")),
        (b"Parent".to_vec(), Object::Ref(pages)),
        (b"Contents".to_vec(), Object::Ref(contents)),
        (b"Resources".to_vec(), Object::Dict(Dict::from_iter([(b"XObject".to_vec(), Object::Dict(xo))]))),
    ])));
    doc.update_dict(pages, |d| {
        d.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(page)]));
        d.set(b"Count".to_vec(), Object::Int(1));
    })
    .unwrap();
    assert!(matches!(interp::unlink_doomed(&mut doc, &[doomed], &[]), Err(RedactError::PageRefused { page: 1, .. })));

    // Subcase B: double-indirect /Kids is followed by `resource_holders` (`doc.resolve`) but not
    // by `pdfcraft_model::pages` (`doc.get`), so refusal yields `RedactError::Refused`.
    let mut doc2 = Document::new_empty();
    let pages2 = doc2.get(doc2.root().unwrap()).as_dict().unwrap().reference(b"Pages").unwrap();
    let bad_form = doc2.add(Object::Stream(Stream::from_raw(
        Dict::from_iter([
            (b"Type".to_vec(), Object::name("XObject")),
            (b"Subtype".to_vec(), Object::name("Form")),
            (b"Filter".to_vec(), Object::name("UnknownFilter")),
        ]),
        b"raw".to_vec(),
    )));
    let doomed2 = doc2.add(Object::Dict(Dict::new()));
    let contents2 = doc2.add(Object::Stream(Stream::from_raw(Dict::new(), b"/Bad Do".to_vec())));
    let page2 = doc2.add(Object::Dict(Dict::from_iter([
        (b"Type".to_vec(), Object::name("Page")),
        (b"Contents".to_vec(), Object::Ref(contents2)),
        (
            b"Resources".to_vec(),
            Object::Dict(Dict::from_iter([(
                b"XObject".to_vec(),
                Object::Dict(Dict::from_iter([(b"Bad".to_vec(), Object::Ref(bad_form)), (b"Doomed".to_vec(), Object::Ref(doomed2))])),
            )])),
        ),
    ])));
    let kids_arr = doc2.add(Object::Array(vec![Object::Ref(page2)]));
    let kids_hop = doc2.add(Object::Ref(kids_arr));
    doc2.update_dict(pages2, |d| {
        d.set(b"Kids".to_vec(), Object::Ref(kids_hop));
        d.set(b"Count".to_vec(), Object::Int(1));
    })
    .unwrap();
    assert!(matches!(interp::unlink_doomed(&mut doc2, &[doomed2], &[]), Err(RedactError::Refused(_))));
}

#[test]
fn lib_localize_resources_handles_disagreeing_parents_and_sibling_ancestors() {
    // Missing /Parent with indirect inherited /Resources pins the existing reference in place.
    let mut doc_ref = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 /Resources 4 0 R >>".to_vec(),
        b"<< /Type /Page /MediaBox [0 0 300 300] >>".to_vec(),
        b"<< >>".to_vec(),
    ]);
    localize_resources(&mut doc_ref, &[0]).unwrap();
    assert_eq!(doc_ref.get(ObjRef::new(3, 0)).as_dict().unwrap().get(b"Resources"), Some(&Object::Ref(ObjRef::new(4, 0))));
    assert!(doc_ref.get(ObjRef::new(2, 0)).as_dict().unwrap().contains(b"Resources"));

    // Unselected page inheriting from a different ancestor does not keep the selected ancestor alive.
    let mut doc_sibling = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>".to_vec(),
        b"<< /Type /Pages /Parent 2 0 R /Kids [5 0 R] /Count 1 /Resources << >> >>".to_vec(),
        b"<< /Type /Pages /Parent 2 0 R /Kids [6 0 R] /Count 1 /Resources << >> >>".to_vec(),
        b"<< /Type /Page /Parent 3 0 R /MediaBox [0 0 300 300] >>".to_vec(),
        b"<< /Type /Page /Parent 4 0 R /MediaBox [0 0 300 300] >>".to_vec(),
    ]);
    localize_resources(&mut doc_sibling, &[0]).unwrap();
    assert!(!doc_sibling.get(ObjRef::new(3, 0)).as_dict().unwrap().contains(b"Resources"));
    assert!(doc_sibling.get(ObjRef::new(4, 0)).as_dict().unwrap().contains(b"Resources"));

    // Unselected inheriting page with a missing /Parent conservatively preserves shared ancestors.
    let mut doc_broken = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /Resources << >> >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] >>".to_vec(),
        b"<< /Type /Page /MediaBox [0 0 300 300] >>".to_vec(),
    ]);
    localize_resources(&mut doc_broken, &[0]).unwrap();
    assert!(doc_broken.get(ObjRef::new(2, 0)).as_dict().unwrap().contains(b"Resources"));
}

#[test]
fn lib_check_retired_skips_kidless_pages_node() {
    let mut doc = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 7 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_vec(),
        stream("", b"BT /F1 10 Tf 10 100 Td (SECRET) Tj ET"),
        FONT.replace("95 0 R", "6 0 R").into_bytes(),
        widths(),
        b"<< /Type /Pages /Parent 2 0 R /Count 0 >>".to_vec(),
    ]);
    mark(&mut doc, 0, &[[5.0, 95.0, 60.0, 115.0]], "");
    let r = apply(&mut doc, None).unwrap();
    assert_eq!(r.glyphs, 6);
}

#[test]
fn lib_appearance_refs_ignores_non_reference_state_entries() {
    let doc = Document::new_empty();
    let kept = ObjRef::new(10, 0);
    let states = Dict::from_iter([(b"Inline".to_vec(), Object::Null), (b"Stream".to_vec(), Object::Ref(kept))]);
    let ap = Dict::from_iter([(b"N".to_vec(), Object::Dict(states))]);
    let annot = Dict::from_iter([(b"AP".to_vec(), Object::Dict(ap))]);
    assert_eq!(appearance_refs(&doc, &annot), Some(HashSet::from([kept])));
}

#[test]
fn lib_cross_page_inline_replies_popups_and_non_dict_annots() {
    let mut doc = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 6 0 R] /Count 2 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Annots [5 0 R] >>".to_vec(),
        stream("", b"BT ET"),
        b"<< /Type /Annot /Subtype /Text /Rect [15 15 45 45] /Contents (SECRET) >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 8 0 R /Annots [null 7 0 R << /Type /Annot /Subtype /Popup /Rect [10 10 40 40] /Parent 5 0 R >> << /Type /Annot /Subtype /Text /Rect [10 10 40 40] /IRT 5 0 R /Popup 7 0 R /Contents (reply) >>] >>"
            .to_vec(),
        b"<< /Type /Annot /Subtype /Popup /Rect [50 50 90 90] >>".to_vec(),
        stream("", b"BT ET"),
    ]);
    mark(&mut doc, 0, &[[10.0, 10.0, 50.0, 50.0]], "");
    let r = apply(&mut doc, None).unwrap();
    assert_eq!(r.annotations, 2);
    assert_eq!(annots_of(&doc, &pdfcraft_model::pages(&doc)[1].dict), [Object::Null]);
}

#[test]
fn lib_same_page_inline_popup_and_indirect_annot_hop() {
    let mut doc = one_page(b"BT ET", "", vec![]);
    let parent = doc.add(Object::Dict(Dict::from_iter([
        (b"Type".to_vec(), Object::name("Annot")),
        (b"Subtype".to_vec(), Object::name("Text")),
        (b"Rect".to_vec(), Object::Array([15, 15, 45, 45].into_iter().map(Object::Int).collect())),
    ])));
    let real = doc.add(Object::Dict(Dict::from_iter([
        (b"Type".to_vec(), Object::name("Annot")),
        (b"Subtype".to_vec(), Object::name("Text")),
        (b"Rect".to_vec(), Object::Array([15, 15, 45, 45].into_iter().map(Object::Int).collect())),
    ])));
    // Indirect reference pointing to another reference leaves `doc.get(hop).as_dict() == None`.
    let hop = doc.add(Object::Ref(real));
    let inline_popup = Object::Dict(Dict::from_iter([
        (b"Type".to_vec(), Object::name("Annot")),
        (b"Subtype".to_vec(), Object::name("Popup")),
        (b"Rect".to_vec(), Object::Array([200, 200, 250, 250].into_iter().map(Object::Int).collect())),
        (b"Parent".to_vec(), Object::Ref(parent)),
    ]));
    doc.update_dict(ObjRef::new(3, 0), |d| {
        d.set(b"Annots".to_vec(), Object::Array(vec![Object::Ref(parent), Object::Ref(hop), inline_popup]));
    })
    .unwrap();
    mark(&mut doc, 0, &[[10.0, 10.0, 50.0, 50.0]], "");
    let r = apply(&mut doc, None).unwrap();
    assert_eq!(r.annotations, 2);
    assert!(annots_of(&doc, &pdfcraft_model::pages(&doc)[0].dict).is_empty());
}

#[test]
fn lib_apply_drops_a_malformed_soft_mask_set_inside_a_path() {
    let mut doc = one_page(b"10 10 m /GS1 gs 20 20 l S", "/ExtGState << /GS1 << /Type /ExtGState /SMask 123 >> >>", vec![]);
    assert_eq!(under(&mut doc, 0, &[[0.0, 0.0, 50.0, 50.0]]), 2, "the path and the mask");
    mark(&mut doc, 0, &[[0.0, 0.0, 50.0, 50.0]], "");
    let r = apply(&mut doc, None).unwrap();
    assert_eq!((r.paths_removed, r.forms_removed), (1, 1));
    assert_eq!(under(&mut doc, 0, &[[0.0, 0.0, 50.0, 50.0]]), 0, "{}", content(&doc, 0));
}

#[test]
fn lib_apply_returns_not_read_back_when_rewritten_inline_image_fails_renderer_limit() {
    // Depth 65 parses in `pdfcraft_cos::Lexer` (limit 128) when truncated before `ID`,
    // then fails `hayro_syntax::InlineImageDict` (limit 64) once rewritten with `ID ... EI`.
    let deep = format!("10 10 20 20 re f BI /Value {}0{}", "[".repeat(65), "]".repeat(65));
    let mut doc = one_page(deep.as_bytes(), "", vec![]);
    mark(&mut doc, 0, &[[5.0, 5.0, 50.0, 50.0]], "");
    assert_eq!(apply(&mut doc, None), Err(RedactError::NotReadBack(1)));
}

#[test]
fn lib_split_operator_spanning_inline_null_content_stream_rewrites_cleanly() {
    let mut doc = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents [4 0 R null 7 0 R] /Resources << /Font << /F1 5 0 R >> >> >>".to_vec(),
        stream("", b"BT /F1 10 Tf 10 100"),
        FONT.replace("95 0 R", "6 0 R").into_bytes(),
        widths(),
        stream("", b"Td (SECRET) Tj ET"),
    ]);
    mark(&mut doc, 0, &[[5.0, 95.0, 60.0, 115.0]], "");
    let r = apply(&mut doc, None).unwrap();
    assert_eq!(r.glyphs, 6);
    assert!(!content(&doc, 0).contains("SECRET"));
}

#[test]
fn lib_remove_page_annotations_skips_unselected_mark_and_stops_at_appearance_limit() {
    let mut doc = one_page(b"BT ET", "", vec![]);
    let redact_ref = doc.add(Object::Dict(Dict::from_iter([
        (b"Type".to_vec(), Object::name("Annot")),
        (b"Subtype".to_vec(), Object::name("Redact")),
        (b"Rect".to_vec(), Object::Array([10, 10, 50, 50].into_iter().map(Object::Int).collect())),
    ])));
    let text_ref = doc.add(Object::Dict(Dict::from_iter([
        (b"Type".to_vec(), Object::name("Annot")),
        (b"Subtype".to_vec(), Object::name("Text")),
        (b"Rect".to_vec(), Object::Array([15, 15, 45, 45].into_iter().map(Object::Int).collect())),
    ])));
    doc.update_dict(ObjRef::new(3, 0), |d| {
        d.set(b"Annots".to_vec(), Object::Array(vec![Object::Ref(redact_ref), Object::Ref(text_ref)]));
    })
    .unwrap();
    let page = pdfcraft_model::pages(&doc).swap_remove(0);
    let mut applying = Applying {
        report: Report::default(),
        doomed_fields: Vec::new(),
        doomed_xobjects: Vec::new(),
        retired_properties: Vec::new(),
        widget_owner: Vec::new(),
        removed_everywhere: HashSet::new(),
        shared: interp::Shared::default(),
        retired: HashSet::new(),
        gone_payloads: HashSet::new(),
        removed_text: Vec::new(),
        removed_cut: false,
        removed_room: interp::MAX_REMOVED_BYTES,
        images: pdfcraft_cos::ImageBudget::with_work(0),
        removed_appearances: HashSet::new(),
        appearance_scan_limit: true,
        pruned_patterns: Vec::new(),
    };
    remove_page_annotations(&mut doc, &mut applying, 0, &page, &[[10.0, 10.0, 50.0, 50.0]], &[]).unwrap();
    assert_eq!(applying.report.annotations, 1);
    assert_eq!(annots_of(&doc, &pdfcraft_model::pages(&doc)[0].dict), [Object::Ref(redact_ref)]);
}

#[test]
fn lib_write_image_copies_errors_on_budget_exhaustion_and_unclearable_image() {
    let mut doc = Document::new_empty();

    let original_a = ObjRef::new(50, 0);
    let copy_a = doc.add(Object::Null);
    let img_dict = Dict::from_iter([
        (b"Type".to_vec(), Object::name("XObject")),
        (b"Subtype".to_vec(), Object::name("Image")),
        (b"Width".to_vec(), Object::Int(1)),
        (b"Height".to_vec(), Object::Int(1)),
        (b"ColorSpace".to_vec(), Object::name("DeviceGray")),
        (b"BitsPerComponent".to_vec(), Object::Int(8)),
    ]);
    let copies_a = HashMap::from([(original_a, interp::SharedImage { copy: copy_a, stream: Stream::from_raw(img_dict, vec![0xFF]), draws: 1 })]);
    let gone_a = HashSet::from([original_a]);
    let mut no_budget = pdfcraft_cos::ImageBudget::with_work(0);
    assert_eq!(write_image_copies(&mut doc, copies_a, &gone_a, &mut no_budget), Err(RedactError::ImagesPastAllowance));

    let original_b = ObjRef::new(51, 0);
    let copy_b = doc.add(Object::Null);
    let masked = Dict::from_iter([(b"SMask".to_vec(), Object::Dict(Dict::new()))]);
    let copies_b = HashMap::from([(original_b, interp::SharedImage { copy: copy_b, stream: Stream::from_raw(masked, vec![0xFF]), draws: 1 })]);
    let gone_b = HashSet::from([original_b]);
    let mut budget = pdfcraft_cos::ImageBudget::with_work(1024);
    assert_eq!(write_image_copies(&mut doc, copies_b, &gone_b, &mut budget), Err(RedactError::StillUsed(Vec::new())));
}

#[test]
fn lib_drop_inline_widgets_preserves_other_annotations_on_same_page() {
    let mut doc = pdf(vec![
        b"<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [7 0 R] >> >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Annots [<< /Type /Annot /Subtype /Widget /Rect [20 20 60 30] /Parent 7 0 R >>] >>"
            .to_vec(),
        stream("", b"BT ET"),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 6 0 R /Annots [<< /Type /Annot /Subtype /Widget /Rect [200 200 260 230] /Parent 7 0 R >> 8 0 R] >>"
            .to_vec(),
        stream("", b"BT ET"),
        b"<< /FT /Tx /T (name) /V (SIBLING-SECRET) >>".to_vec(),
        b"<< /Type /Annot /Subtype /Text /Rect [10 10 30 30] /Contents (keep me) >>".to_vec(),
    ]);
    mark(&mut doc, 0, &[[10.0, 10.0, 70.0, 40.0]], "");
    let r = apply(&mut doc, None).unwrap();
    assert_eq!(r.fields, 1);
    assert_eq!(annots_of(&doc, &pdfcraft_model::pages(&doc)[1].dict), [Object::Ref(ObjRef::new(8, 0))]);
}
