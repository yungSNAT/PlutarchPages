//! Regression tests for graphics-state stack depth caps, whitespace-only text clipping masks,
//! and alternate-generation matching in structure-tree pruning.

use super::*;
use crate::sanitize::{Hidden, remove_hidden, scan_only};

fn full_save_holds(doc: &Document, needle: &[u8]) -> bool {
    let bytes = write_full(doc, &SaveOptions { object_streams: false, ..SaveOptions::default() }).expect("full save succeeds");
    let has = |data: &[u8]| data.windows(needle.len()).any(|w| w == needle);
    if has(&bytes) {
        return true;
    }
    let saved = Document::open(Arc::new(bytes)).expect("saved PDF opens cleanly");
    saved.scan_objects().into_iter().any(|(_, o)| matches!(&*o, Object::Stream(s) if s.decoded().is_ok_and(|d| has(&d))))
}

pub(super) fn patch_obj_header_gen(bytes: &mut [u8], obj_num: u32, header_gen: u16) {
    let from = format!("\n{obj_num} 0 obj\n");
    let to = format!("\n{obj_num} {header_gen} obj\n");
    assert_eq!(from.len(), to.len(), "header generation patch must keep byte offsets unchanged");
    let pos = bytes.windows(from.len()).position(|w| w == from.as_bytes()).expect("object header found in built PDF");
    bytes[pos..pos + to.len()].copy_from_slice(to.as_bytes());
}

fn open_with_repaired_gens(objs: Vec<Vec<u8>>, patches: &[(u32, u16)]) -> Document {
    let mut bytes = Pdf::new().objs(objs).build();
    for &(obj_num, header_gen) in patches {
        patch_obj_header_gen(&mut bytes, obj_num, header_gen);
    }
    let doc = Document::open(Arc::new(bytes)).expect("repaired PDF opens cleanly");
    for &(obj_num, header_gen) in patches {
        assert_eq!(doc.accepted_generations(obj_num), vec![0, header_gen], "repaired slot {obj_num} must accept both generations");
    }
    doc
}

fn nested_q_content(depth: usize, tail: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(depth * 4 + tail.len());
    for _ in 0..depth {
        out.extend_from_slice(b"q ");
    }
    out.extend_from_slice(tail.as_bytes());
    for _ in 0..depth {
        out.extend_from_slice(b" Q");
    }
    out
}

#[test]
fn q_stack_at_max_depth_and_balanced_reuse_succeeds() {
    let limit = interp::MAX_SAVED_STATES;
    let body = "Q q BT /F1 10 Tf 10 100 Td (SECRET) Tj ET";
    let mut doc = one_page(&nested_q_content(limit, body), "", vec![]);
    mark(&mut doc, 0, &[[5.0, 95.0, 50.0, 110.0]], "");
    let report = apply(&mut doc, None).expect("redaction at exact saved-state limit succeeds");
    assert_eq!(report.glyphs, 6, "all six glyphs of SECRET must be redacted at exact depth limit");
    assert!(!content(&doc, 0).contains("SECRET"), "redacted text must be removed");

    // Two sequential forms each leaving 2,500 unbalanced q saves peak at 2,500 <= 4,096.
    let unclosed = b"q ".repeat(2500);
    let form1_body = [unclosed.as_slice(), b"BT /F1 10 Tf 10 100 Td (ONE) Tj ET"].concat();
    let form2_body = [unclosed.as_slice(), b"BT /F1 10 Tf 10 120 Td (TWO) Tj ET"].concat();
    let form1 = stream("/Type /XObject /Subtype /Form /BBox [0 0 300 300]", &form1_body);
    let form2 = stream("/Type /XObject /Subtype /Form /BBox [0 0 300 300]", &form2_body);
    let mut doc2 = one_page(b"/F1X Do /F2X Do", "/XObject << /F1X 7 0 R /F2X 8 0 R >>", vec![form1, form2]);
    mark(&mut doc2, 0, &[[5.0, 95.0, 50.0, 135.0]], "");
    let rep2 = apply(&mut doc2, None).expect("sequential unbalanced forms within peak cap succeed");
    assert_eq!(rep2.glyphs, 6, "both forms must redact their glyphs when form-exit restores saved count");
}

#[test]
fn q_stack_past_max_depth_refuses_apply_hidden_text_and_nested_forms() {
    let over = interp::MAX_SAVED_STATES + 1;
    let mut doc = one_page(&nested_q_content(over, "BT /F1 10 Tf 10 100 Td (SECRET) Tj ET"), "", vec![]);
    mark(&mut doc, 0, &[[5.0, 95.0, 50.0, 110.0]], "");
    let err = apply(&mut doc, None).expect_err("nesting past MAX_SAVED_STATES must fail closed");
    assert!(
        matches!(&err, RedactError::PageRefused { page: 1, reason } if reason.contains("4096")),
        "expected PageRefused naming the 4096 limit, got {err:?}"
    );
    assert!(content(&doc, 0).contains("SECRET"), "failed apply must leave caller document untouched");

    let mut hidden_doc = one_page(&nested_q_content(over, "BT /F1 10 Tf 3 Tr 10 100 Td (HIDDEN) Tj ET"), "", vec![]);
    let hidden_err = remove_hidden(&mut hidden_doc, &[Hidden::HiddenText]).expect_err("hidden-text removal must refuse past MAX_SAVED_STATES");
    assert!(
        matches!(&hidden_err, RedactError::PageRefused { page: 1, reason } if reason.contains("4096")),
        "expected PageRefused on hidden-text removal, got {hidden_err:?}"
    );

    // Combined depth across page (3,000) and nested form (1,097) exceeds 4,096 and fails closed.
    let form_body = nested_q_content(over - 3000, "BT /F1 10 Tf 10 100 Td (SECRET) Tj ET");
    let form = stream("/Type /XObject /Subtype /Form /BBox [0 0 300 300]", &form_body);
    let mut nested_doc = one_page(&nested_q_content(3000, "/Fm Do"), "/XObject << /Fm 7 0 R >>", vec![form]);
    mark(&mut nested_doc, 0, &[[5.0, 95.0, 50.0, 110.0]], "");
    let nested_err = apply(&mut nested_doc, None).expect_err("combined page and form q depth past limit must fail closed");
    assert!(
        matches!(&nested_err, RedactError::PageRefused { page: 1, reason } if reason.contains("4096")),
        "expected PageRefused on nested form q overflow, got {nested_err:?}"
    );
}

#[test]
fn q_stack_overflow_aborts_immediately_in_verify_scan_and_apply() {
    let excess = b"q ".repeat(interp::MAX_SAVED_STATES + 5);
    let mut doc = one_page(&excess, "", vec![]);
    assert_eq!(under(&mut doc, 0, &[[5.0, 95.0, 50.0, 110.0]]), 1, "verify pass must stop after first overflow");

    let scan = scan_only(&doc, &[Hidden::HiddenText]);
    assert_eq!(scan, vec![(Hidden::HiddenText, 1)], "hidden-text scan must count overflow once and stop");

    // Multi-piece stream: piece 1 changes content, piece 2 overflows q -> early return skips output serialization.
    let res = pdfcraft_model::pages(&doc)[0].dict.get(b"Resources").and_then(|r| doc.resolve(r).as_dict().cloned()).unwrap_or_default();
    let mut rep = Report::default();
    let mut images = pdfcraft_cos::ImageBudget::with_work(0);
    let mut scope = Scope::new(&[[5.0, 95.0, 50.0, 110.0]], Mode::Apply, &mut rep, pdfcraft_cos::DecodeBudget::page(), &mut images);
    let pieces = vec![b"BT /F1 10 Tf 10 100 Td (SECRET) Tj ET".to_vec(), excess];
    let out = process(&mut doc, &mut scope, &pieces, &res, pdfcraft_content::Matrix::IDENTITY);
    assert!(out.error.is_some(), "apply walk must report q-stack overflow error");
    assert!(out.streams.is_empty(), "aborted apply walk must return before serializing rewritten streams");
}

#[test]
fn clipping_text_keeping_only_spaces_emits_empty_clip() {
    for mode in 4..=7 {
        let src = format!("q BT /F1 10 Tf {mode} Tr 10 100 Td (TITLE   ) Tj ET 0 0 1 rg 0 0 300 300 re f Q");
        let mut doc = one_page(src.as_bytes(), "", vec![]);
        mark(&mut doc, 0, &[[5.0, 95.0, 35.0, 110.0]], "");
        let rep = apply(&mut doc, None).expect("redaction of clipping text with trailing spaces succeeds");
        assert_eq!(rep.glyphs, 5, "mode {mode} must redact only TITLE and leave trailing spaces outside mark");
        let c = content(&reopen(&doc), 0);
        assert!(!c.contains("TITLE"), "redacted clipping text survived in mode {mode}: {c}");
        assert_eq!(text_empty_clips(&c), 1, "mode {mode} keeping only spaces must emit an empty clip: {c}");
    }

    for (runs, expect_empty, expect_text) in [
        ("7 Tr (TITLE) Tj 0 100 Td (   ) Tj", true, None),
        ("7 Tr (TITLE ) Tj 0 Tr (VISIBLE) Tj", true, Some("VISIBLE")),
        ("7 Tr (TITLE MASK) Tj", false, Some("MASK")),
    ] {
        let src = format!("q BT /F1 10 Tf 10 100 Td {runs} ET 0 0 1 rg 0 0 300 300 re f Q");
        let mut doc = one_page(src.as_bytes(), "", vec![]);
        mark(&mut doc, 0, &[[5.0, 95.0, 35.0, 110.0]], "");
        apply(&mut doc, None).expect("clipping text redaction succeeds");
        let c = content(&reopen(&doc), 0);
        assert_eq!(text_empty_clips(&c) != 0, expect_empty, "unexpected empty-clip state for {runs}: {c}");
        if let Some(kept) = expect_text {
            assert!(c.contains(kept), "surviving text {kept} was stripped for {runs}: {c}");
        }
    }
}

fn single_font_page(content: &[u8], font_name: &[u8], font_obj: ObjRef, extra: Vec<Vec<u8>>) -> Document {
    let mut doc = one_page(content, "", extra);
    let page = pdfcraft_model::pages(&doc)[0].obj;
    let fonts = Dict::from_iter([(font_name.to_vec(), Object::Ref(font_obj))]);
    doc.update_dict(page, |d| {
        d.set(b"Resources".to_vec(), Object::Dict(Dict::from_iter([(b"Font".to_vec(), Object::Dict(fonts))])));
    })
    .expect("set single font resource");
    doc
}

#[test]
fn clipping_text_handles_composite_unicode_spaces() {
    // Composite font whose ToUnicode maps code <0002> to U+00A0 (non-breaking space).
    let cmap = concat!(
        "/CIDInit /ProcSet findresource begin 12 dict begin begincmap /CMapType 2 def\n",
        "1 begincodespacerange <0000> <FFFF> endcodespacerange\n",
        "2 beginbfchar <0001> <0041> <0002> <00A0> endbfchar\n",
        "endcmap CMapName currentdict /CMap defineresource pop end end\n",
    );
    let cid = b"<< /Type /Font /Subtype /CIDFontType2 /BaseFont /TestCID /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /DW 500 >>";
    let t0 = b"<< /Type /Font /Subtype /Type0 /BaseFont /TestCID /Encoding /Identity-H /DescendantFonts [8 0 R] /ToUnicode 9 0 R >>";
    let mut doc = single_font_page(
        b"q BT /F2 10 Tf 7 Tr 10 100 Td <00010002> Tj ET 0 0 1 rg 0 0 300 300 re f Q",
        b"F2",
        ObjRef::new(7, 0),
        vec![t0.to_vec(), cid.to_vec(), stream("", cmap.as_bytes())],
    );
    mark(&mut doc, 0, &[[9.0, 95.0, 14.9, 110.0]], "");
    assert_eq!(apply(&mut doc, None).expect("composite clip redaction succeeds").glyphs, 1, "only glyph <0001> redacted");
    assert_eq!(text_empty_clips(&content(&doc, 0)), 1, "surviving NBSP glyph must emit empty clip");
}

#[test]
fn clipping_text_handles_remapped_space_and_symbolic_fonts() {
    // Simple font remapping byte 0x20 to visible /A keeps its clip.
    let remapped = b"<< /Type /Font /Subtype /TrueType /BaseFont /Remapped /FirstChar 32 /LastChar 126 /Widths 6 0 R /Encoding << /Type /Encoding /BaseEncoding /WinAnsiEncoding /Differences [32 /A] >> >>";
    let mut remap_doc =
        single_font_page(b"q BT /FR 10 Tf 7 Tr 10 100 Td (B ) Tj ET 0 0 1 rg 0 0 300 300 re f Q", b"FR", ObjRef::new(7, 0), vec![remapped.to_vec()]);
    mark(&mut remap_doc, 0, &[[9.0, 95.0, 14.9, 110.0]], "");
    apply(&mut remap_doc, None).expect("remapped space redaction succeeds");
    assert_eq!(text_empty_clips(&content(&remap_doc, 0)), 0, "byte 0x20 remapped to /A draws a visible clip outline");

    // Symbol font (no ToUnicode, text_of == None): space 0x20 emits empty clip, visible 0x61 keeps clip.
    let sym = b"<< /Type /Font /Subtype /Type1 /BaseFont /Symbol /FirstChar 32 /LastChar 126 /Widths 6 0 R >>";
    for (tail, expect_empty) in [("(a ) Tj", true), ("(ab) Tj", false)] {
        let body = format!("q BT /FS 10 Tf 7 Tr 10 100 Td {tail} ET 0 0 1 rg 0 0 300 300 re f Q");
        let mut sym_doc = single_font_page(body.as_bytes(), b"FS", ObjRef::new(7, 0), vec![sym.to_vec()]);
        mark(&mut sym_doc, 0, &[[9.0, 95.0, 14.9, 110.0]], "");
        apply(&mut sym_doc, None).expect("Symbol clip redaction succeeds");
        assert_eq!(text_empty_clips(&content(&sym_doc, 0)) != 0, expect_empty, "Symbol font case {tail} failed");
    }
}

#[test]
fn alternate_generation_page_ref_in_structure_elements_is_cleaned() {
    let content_bytes = concat!(
        "/P << /MCID 0 >> BDC BT /F1 10 Tf 10 200 Td (SECRET1) Tj ET EMC ",
        "/P << /MCID 1 >> BDC BT /F1 10 Tf 10 150 Td (SECRET2) Tj ET EMC ",
        "/P << /MCID 2 >> BDC BT /F1 10 Tf 10 100 Td (Public) Tj ET EMC",
    );
    let objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 7 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_vec(),
        stream("", content_bytes.as_bytes()),
        FONT.replace("95 0 R", "6 0 R").into_bytes(),
        widths(),
        b"<< /Type /StructTreeRoot /K [8 0 R 9 0 R 10 0 R] >>".to_vec(),
        b"<< /Type /StructElem /S /P /Pg 3 1 R /K 0 /ActualText (PAGE_ALT_INT_LEAK) >>".to_vec(),
        b"<< /Type /StructElem /S /P /K << /Type /MCR /Pg 3 1 R /MCID 1 >> /Alt (PAGE_ALT_MCR_LEAK) >>".to_vec(),
        b"<< /Type /StructElem /S /P /Pg 3 2 R /K 0 /ActualText (DANGLING_GEN_KEPT) >>".to_vec(),
    ];
    let mut doc = open_with_repaired_gens(objs, &[(3, 1)]);
    mark(&mut doc, 0, &[[5.0, 145.0, 70.0, 215.0]], "");
    let report = apply(&mut doc, None).expect("redaction cleans alternate-generation /Pg elements");
    assert_eq!(report.tags, 2, "only the two accepted-generation elements must be cleaned");
    assert!(!full_save_holds(&doc, b"PAGE_ALT_INT_LEAK"), "alternate-generation int-MCID /ActualText survived");
    assert!(!full_save_holds(&doc, b"PAGE_ALT_MCR_LEAK"), "alternate-generation MCR /Alt survived");
    assert!(full_save_holds(&doc, b"DANGLING_GEN_KEPT"), "dangling generation /Pg must not falsely match");

    // Direct inline structure element naming the repaired page under its alternate generation fails closed.
    let inline_objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 7 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_vec(),
        stream("", b"/P << /MCID 0 >> BDC BT /F1 10 Tf 10 200 Td (SECRET) Tj ET EMC"),
        FONT.replace("95 0 R", "6 0 R").into_bytes(),
        widths(),
        b"<< /Type /StructTreeRoot /K << /Type /StructElem /S /P /Pg 3 1 R /K 0 /ActualText (INLINE_LEAK) >> >>".to_vec(),
    ];
    let mut inline_doc = open_with_repaired_gens(inline_objs, &[(3, 1)]);
    mark(&mut inline_doc, 0, &[[5.0, 195.0, 70.0, 215.0]], "");
    assert_eq!(apply(&mut inline_doc, None), Err(RedactError::Tags), "inline alternate-generation /Pg element must fail closed");
}

#[test]
fn alternate_generation_form_stm_and_stmown_in_mcr_are_cleaned_and_retargeted() {
    let form_content =
        concat!("/P << /MCID 0 >> BDC BT /F1 10 Tf 10 200 Td (SECRET) Tj ET EMC ", "/P << /MCID 1 >> BDC BT /F1 10 Tf 10 100 Td (Public) Tj ET EMC",);
    let objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 8 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> /XObject << /Fm 7 0 R >> >> >>"
            .to_vec(),
        stream("", b"/Fm Do"),
        FONT.replace("95 0 R", "6 0 R").into_bytes(),
        widths(),
        stream("/Type /XObject /Subtype /Form /BBox [0 0 300 300]", form_content.as_bytes()),
        b"<< /Type /StructTreeRoot /K [9 0 R 10 0 R 11 0 R 12 0 R] >>".to_vec(),
        b"<< /Type /StructElem /S /P /K << /Type /MCR /Pg 3 1 R /Stm 7 1 R /MCID 0 >> /ActualText (FORM_ALT_STM_LEAK) >>".to_vec(),
        b"<< /Type /StructElem /S /P /K << /Type /MCR /Pg 3 1 R /Stm 7 1 R /StmOwn 7 1 R /MCID 1 >> >>".to_vec(),
        b"<< /Type /StructElem /S /P /K << /Type /MCR /Pg 3 0 R /Stm 7 1 R /StmOwn 99 0 R /MCID 1 >> >>".to_vec(),
        b"<< /Type /StructElem /S /P /K << /Type /MCR /Pg 3 0 R /Stm 7 2 R /MCID 0 >> /ActualText (DANGLING_STM_KEPT) >>".to_vec(),
    ];
    let mut doc = open_with_repaired_gens(objs, &[(3, 1), (7, 1)]);
    mark(&mut doc, 0, &[[5.0, 195.0, 60.0, 212.0]], "");
    let report = apply(&mut doc, None).expect("form redaction cleans and retargets alternate-generation /Stm MCRs");
    assert_eq!(report.forms_rewritten, 1, "form XObject must be rewritten");
    assert!(!full_save_holds(&doc, b"FORM_ALT_STM_LEAK"), "alternate-generation form MCR /ActualText survived");
    assert!(!full_save_holds(&doc, b"SECRET"), "original form stream survived full save");
    assert!(full_save_holds(&doc, b"Public"), "surviving form text must remain");
    assert!(full_save_holds(&doc, b"DANGLING_STM_KEPT"), "dangling generation /Stm must not falsely match");

    let elem_same_owner = doc.get(ObjRef::new(10, 0)).as_dict().expect("elem 10 dict").clone();
    let mcr_same = elem_same_owner.get(b"K").and_then(Object::as_dict).expect("elem 10 MCR");
    let repl = mcr_same.get(b"Stm").and_then(Object::as_ref).expect("retargeted /Stm");
    assert_ne!(repl.num, 7, "/Stm must point to rewritten replacement form");
    assert_eq!(mcr_same.get(b"StmOwn").and_then(Object::as_ref), Some(repl), "matching alternate-generation /StmOwn must retarget");

    let elem_other_owner = doc.get(ObjRef::new(11, 0)).as_dict().expect("elem 11 dict").clone();
    let mcr_other = elem_other_owner.get(b"K").and_then(Object::as_dict).expect("elem 11 MCR");
    assert_eq!(mcr_other.get(b"Stm").and_then(Object::as_ref), Some(repl), "/Stm must retarget even with distinct /StmOwn");
    assert_eq!(mcr_other.get(b"StmOwn").and_then(Object::as_ref), Some(ObjRef::new(99, 0)), "unrelated /StmOwn must remain intact");
}

#[test]
fn alternate_generation_objr_for_removed_annotation_is_dropped() {
    let objs = vec![
        b"<< /Type /Catalog /Pages 2 0 R /StructTreeRoot 8 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 300] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> /Annots [7 0 R] >>".to_vec(),
        stream("", b"BT /F1 10 Tf 10 200 Td (Public) Tj ET"),
        FONT.replace("95 0 R", "6 0 R").into_bytes(),
        widths(),
        b"<< /Type /Annot /Subtype /Text /Rect [10 10 40 40] /Contents (ALT_GEN_ANNOT_SECRET) >>".to_vec(),
        b"<< /Type /StructTreeRoot /K 9 0 R >>".to_vec(),
        b"<< /Type /StructElem /S /Annot /K << /Type /OBJR /Obj 7 1 R >> /Alt (ALT_GEN_OBJR_DESC) >>".to_vec(),
    ];
    let mut doc = open_with_repaired_gens(objs, &[(7, 1)]);
    mark(&mut doc, 0, &[[5.0, 5.0, 50.0, 50.0]], "");
    let report = apply(&mut doc, None).expect("redaction drops alternate-generation OBJR for removed annotation");
    assert_eq!(report.annotations, 1, "marked annotation must be removed");
    assert!(!full_save_holds(&doc, b"ALT_GEN_ANNOT_SECRET"), "removed annotation kept alive by alternate-generation OBJR");
    assert!(!full_save_holds(&doc, b"ALT_GEN_OBJR_DESC"), "OBJR description survived annotation removal");
}

#[test]
fn clean_within_refuses_changed_non_empty_inline_element_and_skips_unrelated_remap() {
    let mut doc = Document::new_empty();
    let page = doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Page"))])));
    let inline_elem =
        Object::Dict(Dict::from_iter([(b"S".to_vec(), Object::name("P")), (b"Pg".to_vec(), Object::Ref(page)), (b"K".to_vec(), Object::Int(0))]));
    let root = doc.add(Object::Dict(Dict::from_iter([(b"K".to_vec(), inline_elem)])));
    let catalog =
        doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Catalog")), (b"StructTreeRoot".to_vec(), Object::Ref(root))])));
    doc.trailer_mut().set(b"Root".to_vec(), Object::Ref(catalog));

    // Changed but non-empty MCID on an inline element still fails closed when stream is None.
    let changed = std::collections::HashSet::from([0]);
    let empty = std::collections::HashSet::new();
    assert_eq!(tags::clean_within(&mut doc, page, None, &changed, &empty, 100), Err(RedactError::Tags));

    // Unrelated indirect element with an indirect /K array must not be rewritten during stream remap.
    let mut doc2 = Document::new_empty();
    let page2 = doc2.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Page"))])));
    let indirect_k = doc2.add(Object::Array(vec![Object::Int(99)]));
    let unrelated = doc2.add(Object::Dict(Dict::from_iter([
        (b"S".to_vec(), Object::name("P")),
        (b"Pg".to_vec(), Object::Ref(page2)),
        (b"K".to_vec(), Object::Ref(indirect_k)),
    ])));
    let root2 = doc2.add(Object::Dict(Dict::from_iter([(b"K".to_vec(), Object::Ref(unrelated))])));
    let cat2 =
        doc2.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Catalog")), (b"StructTreeRoot".to_vec(), Object::Ref(root2))])));
    doc2.trailer_mut().set(b"Root".to_vec(), Object::Ref(cat2));

    let stream = Some((ObjRef::new(50, 0), ObjRef::new(51, 0)));
    assert_eq!(tags::clean_within(&mut doc2, page2, stream, &empty, &empty, 100), Ok(0));
    let k_after = doc2.get(unrelated).as_dict().and_then(|d| d.get(b"K").and_then(Object::as_ref));
    assert_eq!(k_after, Some(indirect_k), "unrelated element's indirect /K must remain untouched");
}
