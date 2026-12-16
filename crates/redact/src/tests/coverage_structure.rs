//! Targeted unit tests for structure, identification, pattern-guard and Type 3 font branches.

use std::collections::HashSet;

use pdfcraft_cos::{Dict, Document, ObjRef, Object, PdfString, Stream};

use crate::{Claim, Identification, PatternProblem, RedactError, identification, metadata::Search, pattern_guard, tags, type3};

fn set_pages_root(doc: &mut Document, top: ObjRef) {
    let cat = doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Catalog")), (b"Pages".to_vec(), Object::Ref(top))])));
    doc.trailer_mut().set(b"Root".to_vec(), Object::Ref(cat));
}

fn image_xobject(doc: &mut Document) -> ObjRef {
    doc.add(Object::Stream(Stream::from_raw(Dict::from_iter([(b"Subtype".to_vec(), Object::name("Image"))]), Vec::new())))
}

fn single_page_with_t3(doc: &mut Document, char_procs: Dict, font_res: Option<Dict>, content: &[u8]) -> ObjRef {
    let mut font_dict = Dict::from_iter([
        (b"Subtype".to_vec(), Object::name("Type3")),
        (b"Encoding".to_vec(), Object::name("StandardEncoding")),
        (b"CharProcs".to_vec(), Object::Dict(char_procs)),
    ]);
    if let Some(res) = font_res {
        font_dict.set(b"Resources".to_vec(), Object::Dict(res));
    }
    let font = doc.add(Object::Dict(font_dict));
    let contents = doc.add(Object::Stream(Stream::from_raw(Dict::new(), content.to_vec())));
    let page_res = Dict::from_iter([(b"Font".to_vec(), Object::Dict(Dict::from_iter([(b"T3".to_vec(), Object::Ref(font))])))]);
    let page = doc.add(Object::Dict(Dict::from_iter([
        (b"Type".to_vec(), Object::name("Page")),
        (b"Contents".to_vec(), Object::Ref(contents)),
        (b"Resources".to_vec(), Object::Dict(page_res)),
    ])));
    let top = doc.add(Object::Dict(Dict::from_iter([
        (b"Type".to_vec(), Object::name("Pages")),
        (b"Kids".to_vec(), Object::Array(vec![Object::Ref(page)])),
        (b"Count".to_vec(), Object::Int(1)),
    ])));
    set_pages_root(doc, top);
    font
}

#[test]
fn identification_keep_omits_pdfua_extension_without_pdfa_1_to_3() {
    let doc = Document::new_empty();
    let search = Search::new(&["secret".into()], true, 1_000_000);

    // PDF/UA-2 alone: no PDF/A claim, so the PDF/A-1..3 extension schema is not emitted.
    let pdfua_only = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:pdfuaid="http://www.aiim.org/pdfua/ns/id/" pdfuaid:part="2" pdfuaid:rev="2024"/></rdf:RDF></x:xmpmeta>"#;
    let (id, pkt) = identification::keep(&doc, &Object::Stream(Stream::from_raw(Dict::new(), pdfua_only.as_bytes().to_vec())), &search);
    assert_eq!(id, Identification { pdfa: Claim::None, pdfua: Claim::Kept });
    let body = String::from_utf8(pkt.unwrap().raw.to_vec()).unwrap();
    assert!(body.contains("<pdfuaid:part>2</pdfuaid:part>"), "{body}");
    assert!(body.contains("<pdfuaid:rev>2024</pdfuaid:rev>"), "{body}");
    assert!(!body.contains("pdfaExtension"), "{body}");

    // PDF/A-4 with PDF/UA-2: PDF/A-4 does not need the PDF/A-1..3 extension schema either.
    let pdfa4_ua2 = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:pdfaid="http://www.aiim.org/pdfa/ns/id/" xmlns:pdfuaid="http://www.aiim.org/pdfua/ns/id/" pdfaid:part="4" pdfuaid:part="2"/></rdf:RDF></x:xmpmeta>"#;
    let (id, pkt) = identification::keep(&doc, &Object::Stream(Stream::from_raw(Dict::new(), pdfa4_ua2.as_bytes().to_vec())), &search);
    assert_eq!(id, Identification { pdfa: Claim::Kept, pdfua: Claim::Kept });
    let body = String::from_utf8(pkt.unwrap().raw.to_vec()).unwrap();
    assert!(body.contains("<pdfaid:part>4</pdfaid:part>") && body.contains("<pdfuaid:part>2</pdfuaid:part>"), "{body}");
    assert!(!body.contains("pdfaExtension"), "{body}");
}

#[test]
fn tags_clean_walks_indirect_root_kid_array() {
    let mut doc = Document::new_empty();
    let page = doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Page"))])));
    let elem = doc.add(Object::Dict(Dict::from_iter([
        (b"S".to_vec(), Object::name("P")),
        (b"Pg".to_vec(), Object::Ref(page)),
        (b"ActualText".to_vec(), Object::String(PdfString::text("SECRET"))),
        (b"K".to_vec(), Object::Int(5)),
    ])));
    let root_kids = doc.add(Object::Array(vec![Object::Ref(elem)]));
    let root = doc.add(Object::Dict(Dict::from_iter([(b"K".to_vec(), Object::Ref(root_kids))])));
    let catalog =
        doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Catalog")), (b"StructTreeRoot".to_vec(), Object::Ref(root))])));
    doc.trailer_mut().set(b"Root".to_vec(), Object::Ref(catalog));

    let cleaned = tags::clean_within(&mut doc, page, None, &HashSet::from([5]), &HashSet::from([5]), 100).unwrap();
    assert_eq!(cleaned, 1);
    let updated = doc.get(elem);
    let dict = updated.as_dict().unwrap();
    assert!(!dict.contains(b"ActualText") && !dict.contains(b"K"));
}

#[test]
fn tags_clean_retargets_stm_without_modifying_unmatched_stm_own() {
    let mut doc = Document::new_empty();
    let page = doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Page"))])));
    let orig = ObjRef::new(50, 0);
    let repl = ObjRef::new(51, 0);
    let other = ObjRef::new(52, 0);

    let inline_mcr =
        Dict::from_iter([(b"Type".to_vec(), Object::name("MCR")), (b"MCID".to_vec(), Object::Int(1)), (b"Stm".to_vec(), Object::Ref(orig))]);
    let indirect_mcr = doc.add(Object::Dict(Dict::from_iter([
        (b"Type".to_vec(), Object::name("MCR")),
        (b"MCID".to_vec(), Object::Int(2)),
        (b"Stm".to_vec(), Object::Ref(orig)),
        (b"StmOwn".to_vec(), Object::Ref(other)),
    ])));
    let elem = doc.add(Object::Dict(Dict::from_iter([
        (b"S".to_vec(), Object::name("P")),
        (b"Pg".to_vec(), Object::Ref(page)),
        (b"K".to_vec(), Object::Array(vec![Object::Dict(inline_mcr), Object::Ref(indirect_mcr)])),
    ])));
    let root = doc.add(Object::Dict(Dict::from_iter([(b"K".to_vec(), Object::Ref(elem))])));
    let catalog =
        doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Catalog")), (b"StructTreeRoot".to_vec(), Object::Ref(root))])));
    doc.trailer_mut().set(b"Root".to_vec(), Object::Ref(catalog));

    let cleaned = tags::clean_within(&mut doc, page, Some((orig, repl)), &HashSet::new(), &HashSet::new(), 100).unwrap();
    assert_eq!(cleaned, 0);

    let updated = doc.get(elem);
    let kids = updated.as_dict().unwrap().get(b"K").unwrap().as_array().unwrap();
    let first = kids[0].as_dict().unwrap();
    assert_eq!(first.get(b"Stm").and_then(Object::as_ref), Some(repl));
    assert!(!first.contains(b"StmOwn"));

    let second_obj = doc.get(indirect_mcr);
    let second = second_obj.as_dict().unwrap();
    assert_eq!(second.get(b"Stm").and_then(Object::as_ref), Some(repl));
    assert_eq!(second.get(b"StmOwn").and_then(Object::as_ref), Some(other));
}

#[test]
fn pattern_guard_allows_plain_stream_and_clean_properties_inside_pattern() {
    let mut doc = Document::new_empty();
    let plain_stream = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"plain metadata".to_vec())));
    let mc0 = doc.add(Object::Dict(Dict::from_iter([(b"MCID".to_vec(), Object::Int(1))])));
    let pat_res = Dict::from_iter([(b"Properties".to_vec(), Object::Dict(Dict::from_iter([(b"MC0".to_vec(), Object::Ref(mc0))])))]);
    let pat_dict = Dict::from_iter([
        (b"PatternType".to_vec(), Object::Int(1)),
        (b"Resources".to_vec(), Object::Dict(pat_res)),
        (b"Metadata".to_vec(), Object::Ref(plain_stream)),
    ]);
    let pat = doc.add(Object::Stream(Stream::from_raw(pat_dict, b"/Span << /MCID 0 >> BDC 0 0 10 10 re f EMC".to_vec())));
    let page_res = Dict::from_iter([(b"Pattern".to_vec(), Object::Dict(Dict::from_iter([(b"P1".to_vec(), Object::Ref(pat))])))]);
    let page = doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Page")), (b"Resources".to_vec(), Object::Dict(page_res))])));
    let top = doc.add(Object::Dict(Dict::from_iter([
        (b"Type".to_vec(), Object::name("Pages")),
        (b"Kids".to_vec(), Object::Array(vec![Object::Ref(page)])),
        (b"Count".to_vec(), Object::Int(1)),
    ])));
    set_pages_root(&mut doc, top);

    assert_eq!(pattern_guard::check(&doc, &[0], false), Ok(()));

    // Adding replacement text to the same property dictionary must fail closed.
    doc.update_dict(mc0, |d| d.set(b"ActualText".to_vec(), Object::String(PdfString::text("LEAK")))).unwrap();
    assert_eq!(pattern_guard::check(&doc, &[0], false), Err(RedactError::Pattern { page: 1, reason: PatternProblem::Content }));
}

#[test]
fn pattern_guard_refuses_non_integer_decode_parms_entry() {
    let mut doc = Document::new_empty();
    let pat_dict = Dict::from_iter([
        (b"PatternType".to_vec(), Object::Int(1)),
        (b"Resources".to_vec(), Object::Dict(Dict::new())),
        (b"Filter".to_vec(), Object::name("FlateDecode")),
        (b"DecodeParms".to_vec(), Object::Dict(Dict::from_iter([(b"Predictor".to_vec(), Object::name("NotAnInt"))]))),
    ]);
    let pat = doc.add(Object::Stream(Stream::from_raw(pat_dict, Vec::new())));
    let page_res = Dict::from_iter([(b"Pattern".to_vec(), Object::Dict(Dict::from_iter([(b"P1".to_vec(), Object::Ref(pat))])))]);
    let page = doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Page")), (b"Resources".to_vec(), Object::Dict(page_res))])));
    let top = doc.add(Object::Dict(Dict::from_iter([
        (b"Type".to_vec(), Object::name("Pages")),
        (b"Kids".to_vec(), Object::Array(vec![Object::Ref(page)])),
        (b"Count".to_vec(), Object::Int(1)),
    ])));
    set_pages_root(&mut doc, top);

    assert_eq!(pattern_guard::check(&doc, &[0], false), Err(RedactError::Pattern { page: 1, reason: PatternProblem::Unreadable }));
}

#[test]
fn pattern_guard_tree_holders_skips_seen_kids_and_non_dict_nodes() {
    let mut doc = Document::new_empty();
    let page = doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Page"))])));
    let non_dict = doc.add(Object::Int(42));
    let extra = doc.add(Object::Dict(Dict::new()));
    let top = doc.add(Object::Dict(Dict::from_iter([
        (b"Type".to_vec(), Object::name("Pages")),
        (b"Kids".to_vec(), Object::Array(vec![Object::Ref(page)])),
        (b"Count".to_vec(), Object::Int(1)),
        (b"Parent".to_vec(), Object::Ref(extra)),
    ])));
    doc.update_dict(extra, |d| {
        d.set(b"Type".to_vec(), Object::name("Pages"));
        d.set(b"Kids".to_vec(), Object::Array(vec![Object::Ref(top), Object::Ref(non_dict)]));
    })
    .unwrap();
    set_pages_root(&mut doc, top);

    assert_eq!(pattern_guard::check(&doc, &[0], true), Ok(()));
}

#[test]
fn pattern_guard_tree_holders_enforces_inline_parent_and_holder_limits() {
    // 513 indirect nodes each carrying a direct /Parent push `inline.len()` past MAX_DEPTH (512).
    let mut doc = Document::new_empty();
    let inline_kids: Vec<Object> =
        (0..513).map(|_| Object::Ref(doc.add(Object::Dict(Dict::from_iter([(b"Parent".to_vec(), Object::Dict(Dict::new()))]))))).collect();
    let extra = doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Pages")), (b"Kids".to_vec(), Object::Array(inline_kids))])));
    let top = doc.add(Object::Dict(Dict::from_iter([
        (b"Type".to_vec(), Object::name("Pages")),
        (b"Kids".to_vec(), Object::Array(Vec::new())),
        (b"Count".to_vec(), Object::Int(0)),
        (b"Parent".to_vec(), Object::Ref(extra)),
    ])));
    set_pages_root(&mut doc, top);
    assert_eq!(pattern_guard::check(&doc, &[0], true), Err(RedactError::Pattern { page: 1, reason: PatternProblem::Limit }));

    // 16_385 non-page nodes each carrying /Resources push `holders.len()` past MAX_OBJECTS (16_384).
    let mut doc = Document::new_empty();
    let holder_kids: Vec<Object> =
        (0..16_385).map(|_| Object::Ref(doc.add(Object::Dict(Dict::from_iter([(b"Resources".to_vec(), Object::Null)]))))).collect();
    let extra = doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Pages")), (b"Kids".to_vec(), Object::Array(holder_kids))])));
    let top = doc.add(Object::Dict(Dict::from_iter([
        (b"Type".to_vec(), Object::name("Pages")),
        (b"Kids".to_vec(), Object::Array(Vec::new())),
        (b"Count".to_vec(), Object::Int(0)),
        (b"Parent".to_vec(), Object::Ref(extra)),
    ])));
    set_pages_root(&mut doc, top);
    assert_eq!(pattern_guard::check(&doc, &[0], true), Err(RedactError::Pattern { page: 1, reason: PatternProblem::Limit }));
}

#[test]
fn pattern_guard_tree_holders_enforces_tree_node_limit() {
    let mut doc = Document::new_empty();
    let huge_root = doc.add(Object::Dict(Dict::new()));
    let top = doc.add(Object::Dict(Dict::from_iter([
        (b"Type".to_vec(), Object::name("Pages")),
        (b"Kids".to_vec(), Object::Array(Vec::new())),
        (b"Count".to_vec(), Object::Int(0)),
        (b"Parent".to_vec(), Object::Ref(huge_root)),
    ])));
    set_pages_root(&mut doc, top);
    let base = doc.root().unwrap().num.max(top.num).max(huge_root.num) + 1;
    let kids: Vec<Object> = (0..999_999u32).map(|i| Object::Ref(ObjRef::new(base + i, 0))).collect();
    doc.update_dict(huge_root, |d| {
        d.set(b"Type".to_vec(), Object::name("Pages"));
        d.set(b"Kids".to_vec(), Object::Array(kids));
    })
    .unwrap();

    assert_eq!(pattern_guard::check(&doc, &[0], true), Err(RedactError::Pattern { page: 1, reason: PatternProblem::Limit }));
}

#[test]
fn type3_prune_font_forms_deduplicates_shared_form_and_refuses_deep_chain() {
    // Two resource aliases pointing to the same Form XObject hit the `seen` deduplication guard.
    let mut doc = Document::new_empty();
    let unused_img = image_xobject(&mut doc);
    let form_res = Dict::from_iter([(b"XObject".to_vec(), Object::Dict(Dict::from_iter([(b"Unused".to_vec(), Object::Ref(unused_img))])))]);
    let form = doc.add(Object::Stream(Stream::from_raw(
        Dict::from_iter([(b"Subtype".to_vec(), Object::name("Form")), (b"Resources".to_vec(), Object::Dict(form_res))]),
        Vec::new(),
    )));
    let glyph_a = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"10 0 d0 /Fm1 Do /Fm2 Do".to_vec())));
    let font_res = Dict::from_iter([(
        b"XObject".to_vec(),
        Object::Dict(Dict::from_iter([(b"Fm1".to_vec(), Object::Ref(form)), (b"Fm2".to_vec(), Object::Ref(form))])),
    )]);
    single_page_with_t3(&mut doc, Dict::from_iter([(b"a".to_vec(), Object::Ref(glyph_a))]), Some(font_res), b"BT /T3 12 Tf (a) Tj ET");

    type3::unlink_type3(&mut doc).unwrap();
    let updated_form = doc.get(form);
    let updated_res = updated_form.as_dict().unwrap().get(b"Resources").unwrap().as_dict().unwrap();
    assert!(!updated_res.contains(b"XObject"), "unused XObject inside the form must be pruned");

    // A 66-deep Form chain inside a Type 3 font's resources exceeds MAX_DEPTH (64) and refuses.
    let mut doc = Document::new_empty();
    let mut next = doc.add(Object::Stream(Stream::from_raw(
        Dict::from_iter([(b"Subtype".to_vec(), Object::name("Form")), (b"Resources".to_vec(), Object::Dict(Dict::new()))]),
        Vec::new(),
    )));
    for _ in 0..65 {
        let res = Dict::from_iter([(b"XObject".to_vec(), Object::Dict(Dict::from_iter([(b"Next".to_vec(), Object::Ref(next))])))]);
        next = doc.add(Object::Stream(Stream::from_raw(
            Dict::from_iter([(b"Subtype".to_vec(), Object::name("Form")), (b"Resources".to_vec(), Object::Dict(res))]),
            b"/Next Do".to_vec(),
        )));
    }
    let glyph_a = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"10 0 d0 /F0 Do".to_vec())));
    let font_res = Dict::from_iter([(b"XObject".to_vec(), Object::Dict(Dict::from_iter([(b"F0".to_vec(), Object::Ref(next))])))]);
    single_page_with_t3(&mut doc, Dict::from_iter([(b"a".to_vec(), Object::Ref(glyph_a))]), Some(font_res), b"BT /T3 12 Tf (a) Tj ET");

    let err = type3::unlink_type3(&mut doc).unwrap_err();
    assert!(matches!(&err, RedactError::Refused(msg) if msg.contains("nest deeper")), "{err:?}");
}

#[test]
fn type3_unlink_dedups_page_tree_skips_non_dict_resources_and_uses_holder_fallback() {
    let mut doc = Document::new_empty();
    let glyph_a = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"10 0 d0".to_vec())));
    let glyph_b = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"10 0 d0".to_vec())));
    let font = doc.add(Object::Dict(Dict::from_iter([
        (b"Subtype".to_vec(), Object::name("Type3")),
        (b"Encoding".to_vec(), Object::name("StandardEncoding")),
        (b"CharProcs".to_vec(), Object::Dict(Dict::from_iter([(b"a".to_vec(), Object::Ref(glyph_a)), (b"b".to_vec(), Object::Ref(glyph_b))]))),
    ])));
    let contents = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"BT /T3 12 Tf (a) Tj ET".to_vec())));
    let page = doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Page")), (b"Contents".to_vec(), Object::Ref(contents))])));
    // `pdfcraft_model::pages` walks `/Kids` left-to-right (seeing `page` under `branch_no_res`
    // without `/Resources`), while `unlink_type3` pops its stack right-to-left (recording `page`
    // under `branch_with_res`, and deduplicating the second visit).
    let branch_no_res = doc.add(Object::Dict(Dict::from_iter([
        (b"Type".to_vec(), Object::name("Pages")),
        (b"Kids".to_vec(), Object::Array(vec![Object::Ref(page)])),
        (b"Count".to_vec(), Object::Int(1)),
    ])));
    let branch_res = Dict::from_iter([(b"Font".to_vec(), Object::Dict(Dict::from_iter([(b"T3".to_vec(), Object::Ref(font))])))]);
    let branch_with_res = doc.add(Object::Dict(Dict::from_iter([
        (b"Type".to_vec(), Object::name("Pages")),
        (b"Kids".to_vec(), Object::Array(vec![Object::Ref(page)])),
        (b"Count".to_vec(), Object::Int(1)),
        (b"Resources".to_vec(), Object::Dict(branch_res)),
    ])));
    let null_res_page = doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Page")), (b"Resources".to_vec(), Object::Null)])));
    let top = doc.add(Object::Dict(Dict::from_iter([
        (b"Type".to_vec(), Object::name("Pages")),
        (b"Kids".to_vec(), Object::Array(vec![Object::Ref(branch_no_res), Object::Ref(branch_with_res), Object::Ref(null_res_page)])),
        (b"Count".to_vec(), Object::Int(2)),
    ])));
    set_pages_root(&mut doc, top);

    type3::unlink_type3(&mut doc).unwrap();
    let updated = doc.get(font);
    let char_procs = updated.as_dict().unwrap().get(b"CharProcs").unwrap().as_dict().unwrap();
    assert!(char_procs.contains(b"a"), "used glyph must stay via holder resources fallback");
    assert!(!char_procs.contains(b"b"), "unused glyph must be unlinked");
}

#[test]
fn type3_clean_font_caches_shared_glyphs_handles_inline_glyph_and_refuses_non_stream() {
    // Two surviving glyphs sharing one indirect stream hit the `GlyphReads` cache on the second.
    let mut doc = Document::new_empty();
    let kept = image_xobject(&mut doc);
    let dropped = image_xobject(&mut doc);
    let shared_glyph = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"10 0 d0 /Kept Do".to_vec())));
    let font_res = Dict::from_iter([(
        b"XObject".to_vec(),
        Object::Dict(Dict::from_iter([(b"Kept".to_vec(), Object::Ref(kept)), (b"Dropped".to_vec(), Object::Ref(dropped))])),
    )]);
    let font = single_page_with_t3(
        &mut doc,
        Dict::from_iter([(b"a".to_vec(), Object::Ref(shared_glyph)), (b"b".to_vec(), Object::Ref(shared_glyph))]),
        Some(font_res),
        b"BT /T3 12 Tf (ab) Tj ET",
    );
    type3::unlink_type3(&mut doc).unwrap();
    let font_obj = doc.get(font);
    let xo = font_obj.as_dict().unwrap().get(b"Resources").unwrap().as_dict().unwrap().get(b"XObject").unwrap().as_dict().unwrap();
    assert!(xo.contains(b"Kept") && !xo.contains(b"Dropped"));

    // A direct inline stream in `/CharProcs` skips the indirect cache insert.
    let mut doc = Document::new_empty();
    let kept = image_xobject(&mut doc);
    let dropped = image_xobject(&mut doc);
    let inline_glyph = Object::Stream(Stream::from_raw(Dict::new(), b"10 0 d0 /Kept Do".to_vec()));
    let font_res = Dict::from_iter([(
        b"XObject".to_vec(),
        Object::Dict(Dict::from_iter([(b"Kept".to_vec(), Object::Ref(kept)), (b"Dropped".to_vec(), Object::Ref(dropped))])),
    )]);
    let font = single_page_with_t3(&mut doc, Dict::from_iter([(b"a".to_vec(), inline_glyph)]), Some(font_res), b"BT /T3 12 Tf (a) Tj ET");
    type3::unlink_type3(&mut doc).unwrap();
    let font_obj = doc.get(font);
    let xo = font_obj.as_dict().unwrap().get(b"Resources").unwrap().as_dict().unwrap().get(b"XObject").unwrap().as_dict().unwrap();
    assert!(xo.contains(b"Kept") && !xo.contains(b"Dropped"));

    // A surviving glyph whose `/CharProcs` entry is not a stream refuses fail-closed.
    let mut doc = Document::new_empty();
    let bad_glyph = doc.add(Object::Dict(Dict::new()));
    single_page_with_t3(&mut doc, Dict::from_iter([(b"a".to_vec(), Object::Ref(bad_glyph))]), Some(Dict::new()), b"BT /T3 12 Tf (a) Tj ET");
    let err = type3::unlink_type3(&mut doc).unwrap_err();
    assert!(matches!(&err, RedactError::Refused(msg) if msg.contains("isn't a stream")), "{err:?}");
}

#[test]
fn type3_remove_font_leaves_unrelated_form_resources_untouched() {
    let mut doc = Document::new_empty();
    let glyph_a = doc.add(Object::Stream(Stream::from_raw(Dict::new(), b"10 0 d0".to_vec())));
    let font = doc.add(Object::Dict(Dict::from_iter([
        (b"Subtype".to_vec(), Object::name("Type3")),
        (b"Encoding".to_vec(), Object::name("StandardEncoding")),
        (b"CharProcs".to_vec(), Object::Dict(Dict::from_iter([(b"a".to_vec(), Object::Ref(glyph_a))]))),
    ])));
    let other_font =
        doc.add(Object::Dict(Dict::from_iter([(b"Subtype".to_vec(), Object::name("Type1")), (b"BaseFont".to_vec(), Object::name("Helvetica"))])));
    let form_res = Dict::from_iter([(b"Font".to_vec(), Object::Dict(Dict::from_iter([(b"F1".to_vec(), Object::Ref(other_font))])))]);
    let form = doc.add(Object::Stream(Stream::from_raw(
        Dict::from_iter([(b"Subtype".to_vec(), Object::name("Form")), (b"Resources".to_vec(), Object::Dict(form_res))]),
        Vec::new(),
    )));
    let page_res = Dict::from_iter([
        (b"Font".to_vec(), Object::Dict(Dict::from_iter([(b"T3".to_vec(), Object::Ref(font))]))),
        (b"XObject".to_vec(), Object::Dict(Dict::from_iter([(b"Fm".to_vec(), Object::Ref(form))]))),
    ]);
    let page = doc.add(Object::Dict(Dict::from_iter([(b"Type".to_vec(), Object::name("Page")), (b"Resources".to_vec(), Object::Dict(page_res))])));
    let top = doc.add(Object::Dict(Dict::from_iter([
        (b"Type".to_vec(), Object::name("Pages")),
        (b"Kids".to_vec(), Object::Array(vec![Object::Ref(page)])),
        (b"Count".to_vec(), Object::Int(1)),
    ])));
    set_pages_root(&mut doc, top);

    type3::unlink_type3(&mut doc).unwrap();
    assert!(!doc.get(font).as_dict().unwrap().contains(b"CharProcs"));
    let page_obj = doc.get(page);
    let page_res_after = page_obj.as_dict().unwrap().get(b"Resources").unwrap().as_dict().unwrap();
    assert!(!page_res_after.contains(b"Font"));
    let form_obj = doc.get(form);
    let form_fonts = form_obj.as_dict().unwrap().get(b"Resources").unwrap().as_dict().unwrap().get(b"Font").unwrap().as_dict().unwrap();
    assert!(form_fonts.contains(b"F1"));
}

#[test]
fn type3_reachable_form_holders_enforces_holder_limit() {
    const HOLDERS: usize = 20_001; // 20_001 * 50 = 1_000_050 > MAX_HOLDERS (1_000_000)

    let mut doc = Document::new_empty();
    let keys: Vec<Vec<u8>> = (b'A'..=b'Z').chain(b'a'..=b'x').map(|b| vec![b]).collect();
    let mut next_ref = 100_000u32;
    let mut kids = Vec::with_capacity(HOLDERS);
    for _ in 0..HOLDERS {
        let xobjects = Dict::from_iter(keys.iter().map(|key| {
            let r = ObjRef::new(next_ref, 0);
            next_ref += 1;
            (key.clone(), Object::Ref(r))
        }));
        let xo_ref = doc.add(Object::Dict(xobjects));
        let res = Dict::from_iter([(b"XObject".to_vec(), Object::Ref(xo_ref))]);
        let holder = doc.add(Object::Dict(Dict::from_iter([(b"Resources".to_vec(), Object::Dict(res))])));
        kids.push(Object::Ref(holder));
    }
    let top = doc.add(Object::Dict(Dict::from_iter([
        (b"Type".to_vec(), Object::name("Pages")),
        (b"Kids".to_vec(), Object::Array(kids)),
        (b"Count".to_vec(), Object::Int(0)),
    ])));
    set_pages_root(&mut doc, top);

    let err = type3::unlink_type3(&mut doc).unwrap_err();
    assert!(matches!(&err, RedactError::Refused(msg) if msg.contains("more than can be followed")), "{err:?}");
}
