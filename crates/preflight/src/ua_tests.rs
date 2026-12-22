use super::*;
use pdfcraft_cos::{PdfString, Stream};

fn has_issue(issues: &[Issue], clause: &str, needle: &str) -> bool {
    issues.iter().any(|i| i.clause == clause && (i.pattern.contains(needle) || i.message.contains(needle)))
}

fn count_issues(issues: &[Issue], clause: &str, needle: &str) -> usize {
    issues.iter().filter(|i| i.clause == clause && (i.pattern.contains(needle) || i.message.contains(needle))).count()
}

fn make_xmp_stream_raw(doc: &mut Document, xmp: &[u8]) -> ObjRef {
    let mut meta_dict = Dict::new();
    meta_dict.set(b"Type", Object::Name(b"Metadata".to_vec()));
    meta_dict.set(b"Subtype", Object::Name(b"XML".to_vec()));
    doc.add(Object::Stream(Stream::from_raw(meta_dict, xmp.to_vec())))
}

fn make_xmp_stream(doc: &mut Document, part: &str, title: Option<&str>) -> ObjRef {
    let title_xml = title.map_or(String::new(), |t| format!("<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">{t}</rdf:li></rdf:Alt></dc:title>"));
    let xmp = format!(
        "<?xpacket begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
<rdf:Description rdf:about=\"\" xmlns:pdfuaid=\"http://www.aiim.org/pdfua/ns/id/\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\
<pdfuaid:part>{part}</pdfuaid:part>{title_xml}</rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end=\"w\"?>"
    );
    make_xmp_stream_raw(doc, xmp.as_bytes())
}

fn make_ns(doc: &mut Document, uri: &[u8]) -> ObjRef {
    let mut d = Dict::new();
    d.set(b"Type", Object::Name(b"Namespace".to_vec()));
    d.set(b"NS", Object::String(PdfString::literal(uri)));
    doc.add(Object::Dict(d))
}

fn make_ns_with_map(doc: &mut Document, uri: &[u8], role_map_ns: Object) -> ObjRef {
    let mut d = Dict::new();
    d.set(b"NS", Object::String(PdfString::literal(uri)));
    d.set(b"RoleMapNS", role_map_ns);
    doc.add(Object::Dict(d))
}

fn struct_elem(doc: &mut Document, role: &[u8], ns: Option<ObjRef>) -> ObjRef {
    let mut d = Dict::new();
    d.set(b"Type", Object::Name(b"StructElem".to_vec()));
    d.set(b"S", Object::Name(role.to_vec()));
    if let Some(ns_ref) = ns {
        d.set(b"NS", Object::Ref(ns_ref));
    }
    doc.add(Object::Dict(d))
}

fn doc_root_elem(doc: &mut Document, ns: ObjRef, kids: Vec<Object>) -> ObjRef {
    let mut d = Dict::new();
    d.set(b"Type", Object::Name(b"StructElem".to_vec()));
    d.set(b"S", Object::Name(b"Document".to_vec()));
    d.set(b"NS", Object::Ref(ns));
    d.set(b"K", Object::Array(kids));
    doc.add(Object::Dict(d))
}

fn figure_elem(doc: &mut Document, ns: Option<ObjRef>, key: Option<&[u8]>, text: &[u8]) -> ObjRef {
    let mut fig = Dict::new();
    fig.set(b"Type", Object::Name(b"StructElem".to_vec()));
    fig.set(b"S", Object::Name(b"Figure".to_vec()));
    if let Some(ns_ref) = ns {
        fig.set(b"NS", Object::Ref(ns_ref));
    }
    if let Some(k) = key {
        fig.set(k, Object::String(PdfString::literal(text)));
    }
    doc.add(Object::Dict(fig))
}

fn update_catalog(doc: &mut Document, f: impl FnOnce(&mut Dict)) {
    if let Some(root_ref) = doc.root() {
        let mut cat = doc.get(root_ref).as_dict().cloned().unwrap_or_default();
        f(&mut cat);
        doc.set(root_ref, Object::Dict(cat));
    }
}

fn set_struct_root(doc: &mut Document, st_root: Dict) {
    let st_ref = doc.add(Object::Dict(st_root));
    update_catalog(doc, |cat| cat.set(b"StructTreeRoot", Object::Ref(st_ref)));
}

fn set_ua2_root_k(doc: &mut Document, namespaces: &[ObjRef], k: Object, role_map: Option<Dict>) {
    let mut st_root = Dict::new();
    st_root.set(b"Type", Object::Name(b"StructTreeRoot".to_vec()));
    st_root.set(b"Namespaces", Object::Array(namespaces.iter().copied().map(Object::Ref).collect()));
    st_root.set(b"K", k);
    if let Some(map) = role_map {
        st_root.set(b"RoleMap", Object::Dict(map));
    }
    set_struct_root(doc, st_root);
}

fn set_ua2_doc_kids(doc: &mut Document, pdf2_ns: ObjRef, kids: Vec<Object>, extra_ns: &[ObjRef], role_map: Option<Dict>) {
    let doc_elem_ref = doc_root_elem(doc, pdf2_ns, kids);
    let mut namespaces = vec![pdf2_ns];
    namespaces.extend_from_slice(extra_ns);
    set_ua2_root_k(doc, &namespaces, Object::Array(vec![Object::Ref(doc_elem_ref)]), role_map);
}

fn add_page_annot(doc: &mut Document, tabs: Option<&[u8]>) {
    let annot_ref = doc.add(Object::Dict(Dict::new()));
    if let Some(page) = pdfcraft_model::pages(doc).first() {
        let mut page_dict = doc.get(page.obj).as_dict().cloned().unwrap_or_default();
        page_dict.set(b"Annots", Object::Array(vec![Object::Ref(annot_ref)]));
        if let Some(tab) = tabs {
            page_dict.set(b"Tabs", Object::Name(tab.to_vec()));
        }
        doc.set(page.obj, Object::Dict(page_dict));
    }
}

fn empty_catalog_doc() -> Document {
    let mut doc = Document::new_empty();
    let mut cat = Dict::new();
    cat.set(b"Type", Object::Name(b"Catalog".to_vec()));
    let cat_ref = doc.add(Object::Dict(cat));
    doc.trailer_mut().set(b"Root", Object::Ref(cat_ref));
    doc
}

fn base_ua_doc(mut doc: Document, part: &str, st_ref: ObjRef) -> Document {
    let meta_ref = make_xmp_stream(&mut doc, part, Some("Accessible Report"));

    let mut mark_info = Dict::new();
    mark_info.set(b"Marked", Object::Bool(true));
    let mut viewer_prefs = Dict::new();
    viewer_prefs.set(b"DisplayDocTitle", Object::Bool(true));

    let mut page = Dict::new();
    page.set(b"Type", Object::Name(b"Page".to_vec()));
    page.set(b"MediaBox", Object::Array(vec![Object::Int(0), Object::Int(0), Object::Int(612), Object::Int(792)]));
    let page_ref = doc.add(Object::Dict(page));

    let mut pages = Dict::new();
    pages.set(b"Type", Object::Name(b"Pages".to_vec()));
    pages.set(b"Kids", Object::Array(vec![Object::Ref(page_ref)]));
    pages.set(b"Count", Object::Int(1));
    let pages_ref = doc.add(Object::Dict(pages));

    let mut cat = Dict::new();
    cat.set(b"Type", Object::Name(b"Catalog".to_vec()));
    cat.set(b"Pages", Object::Ref(pages_ref));
    cat.set(b"Metadata", Object::Ref(meta_ref));
    cat.set(b"MarkInfo", Object::Dict(mark_info));
    cat.set(b"ViewerPreferences", Object::Dict(viewer_prefs));
    cat.set(b"Lang", Object::String(PdfString::literal(b"en-AU")));
    cat.set(b"StructTreeRoot", Object::Ref(st_ref));
    let cat_ref = doc.add(Object::Dict(cat));
    doc.trailer_mut().set(b"Root", Object::Ref(cat_ref));
    doc
}

fn minimal_ua1_doc() -> Document {
    let mut doc = Document::new_empty();
    let fig_ref = figure_elem(&mut doc, None, Some(b"Alt"), b"Bar chart");
    let h1_ref = struct_elem(&mut doc, b"H1", None);
    let h2_ref = struct_elem(&mut doc, b"H2", None);

    let mut st_root = Dict::new();
    st_root.set(b"Type", Object::Name(b"StructTreeRoot".to_vec()));
    st_root.set(b"K", Object::Array(vec![Object::Ref(h1_ref), Object::Ref(h2_ref), Object::Ref(fig_ref)]));
    let st_ref = doc.add(Object::Dict(st_root));
    base_ua_doc(doc, "1", st_ref)
}

fn minimal_ua2_doc() -> (Document, ObjRef) {
    let mut doc = Document::new_empty();
    doc.set_version("2.0");
    let pdf2_ns = make_ns(&mut doc, PDF2_SSN.as_bytes());
    let fig_ref = figure_elem(&mut doc, Some(pdf2_ns), Some(b"Alt"), b"Bar chart");
    let h1_ref = struct_elem(&mut doc, b"H1", Some(pdf2_ns));
    let h2_ref = struct_elem(&mut doc, b"H2", Some(pdf2_ns));
    let aside_ref = struct_elem(&mut doc, b"Aside", Some(pdf2_ns));
    let doc_elem_ref = doc_root_elem(&mut doc, pdf2_ns, vec![Object::Ref(h1_ref), Object::Ref(h2_ref), Object::Ref(fig_ref), Object::Ref(aside_ref)]);

    let mut st_root = Dict::new();
    st_root.set(b"Type", Object::Name(b"StructTreeRoot".to_vec()));
    st_root.set(b"Namespaces", Object::Array(vec![Object::Ref(pdf2_ns)]));
    st_root.set(b"K", Object::Array(vec![Object::Ref(doc_elem_ref)]));
    let st_ref = doc.add(Object::Dict(st_root));
    (base_ua_doc(doc, "2", st_ref), pdf2_ns)
}

#[test]
fn compliant_pdfua1_document_reports_no_issues() {
    let mut doc = minimal_ua1_doc();
    // /NeedsRendering true is only checked under PDF/UA-2.
    update_catalog(&mut doc, |cat| cat.set(b"NeedsRendering", Object::Bool(true)));
    let issues = verify_ua1(&doc);
    assert!(issues.is_empty(), "unexpected issues: {issues:?}");
}

#[test]
fn missing_ua1_requirements_are_reported() {
    let doc = empty_catalog_doc();
    let issues = verify_ua1(&doc);
    assert!(has_issue(&issues, "7.1", "no XMP metadata"), "{issues:?}");
    assert!(has_issue(&issues, "7.1", "/MarkInfo"), "{issues:?}");
    assert!(has_issue(&issues, "7.1", "DisplayDocTitle"), "{issues:?}");
    assert!(has_issue(&issues, "7.2", "/Lang"), "{issues:?}");
    assert!(has_issue(&issues, "7.1", "no structure tree"), "{issues:?}");
}

#[test]
fn figure_without_alt_and_skipped_headings_are_flagged_once() {
    let mut doc = minimal_ua1_doc();
    let fig1 = figure_elem(&mut doc, None, None, b"");
    let fig2 = figure_elem(&mut doc, None, None, b"");
    let h1 = struct_elem(&mut doc, b"H1", None);
    let h3 = struct_elem(&mut doc, b"H3", None);
    let h5 = struct_elem(&mut doc, b"H5", None);
    let h7 = struct_elem(&mut doc, b"H7", None);

    let mut st_root = Dict::new();
    st_root.set(b"K", Object::Array(vec![Object::Ref(h1), Object::Ref(h3), Object::Ref(h5), Object::Ref(fig1), Object::Ref(fig2), Object::Ref(h7)]));
    set_struct_root(&mut doc, st_root);

    let issues = verify_ua1(&doc);
    assert_eq!(count_issues(&issues, "7.3", "Figure"), 1, "{issues:?}");
    assert_eq!(count_issues(&issues, "7.4", "H1 -> H3"), 1, "{issues:?}");
    // H7 is not a standard PDF/UA-1 role.
    assert_eq!(count_issues(&issues, "7.1", "non-standard role"), 1, "{issues:?}");
}

#[test]
fn rolemap_empty_k_cycles_and_page_tab_order_are_checked() {
    let mut doc = minimal_ua1_doc();

    // RoleMap maps CustomFig -> Figure and CustomSub -> H3, plus cyclic K ref.
    let mut role_map = Dict::new();
    role_map.set(b"CustomFig", Object::Name(b"Figure".to_vec()));
    role_map.set(b"CustomSub", Object::Name(b"H3".to_vec()));

    let fig_ref = struct_elem(&mut doc, b"CustomFig", None);
    let h1_ref = struct_elem(&mut doc, b"H1", None);
    let mut h3 = Dict::new();
    h3.set(b"S", Object::Name(b"CustomSub".to_vec()));
    h3.set(b"K", Object::Ref(h1_ref)); // cycle back to h1_ref
    let h3_ref = doc.add(Object::Dict(h3));

    let mut st_root = Dict::new();
    st_root.set(b"RoleMap", Object::Dict(role_map));
    st_root.set(b"K", Object::Array(vec![Object::Ref(h1_ref), Object::Ref(h3_ref), Object::Ref(fig_ref)]));
    set_struct_root(&mut doc, st_root);
    add_page_annot(&mut doc, None);

    let issues = verify_ua1(&doc);
    assert!(has_issue(&issues, "7.3", "Figure"), "{issues:?}");
    assert!(has_issue(&issues, "7.4", "H1 -> H3"), "{issues:?}");
    assert!(issues.iter().any(|i| i.clause == "7.18.3" && i.page == Some(0) && i.value.as_deref() == Some("1")), "{issues:?}");

    // Empty /K [], bare dict without /S, unmapped /Bogus (reported once), and malformed wrapper.
    let mut empty_st = Dict::new();
    empty_st.set(b"K", Object::Array(Vec::new()));
    set_struct_root(&mut doc, empty_st);
    assert!(has_issue(&verify_ua1(&doc), "7.1", "has no children"));

    let bare_ref = doc.add(Object::Dict(Dict::new()));
    let mut bare_st = Dict::new();
    bare_st.set(b"K", Object::Array(vec![Object::Ref(bare_ref)]));
    set_struct_root(&mut doc, bare_st);
    assert!(has_issue(&verify_ua1(&doc), "7.1", "has no children"));

    let bogus_ref = struct_elem(&mut doc, b"Bogus", None);
    let bogus_ref2 = struct_elem(&mut doc, b"Bogus", None);
    let mut bogus_st = Dict::new();
    bogus_st.set(b"K", Object::Array(vec![Object::Ref(bogus_ref), Object::Ref(bogus_ref2)]));
    set_struct_root(&mut doc, bogus_st);
    let bogus_issues = verify_ua1(&doc);
    assert_eq!(count_issues(&bogus_issues, "7.1", "non-standard role"), 1, "{bogus_issues:?}");
    assert!(has_issue(&bogus_issues, "7.1", "has no children"), "{bogus_issues:?}");

    let child_p_ref = struct_elem(&mut doc, b"P", None);
    let mut wrapper = Dict::new();
    wrapper.set(b"K", Object::Array(vec![Object::Ref(child_p_ref)]));
    let wrapper_ref = doc.add(Object::Dict(wrapper));
    let mut wrap_st = Dict::new();
    wrap_st.set(b"K", Object::Array(vec![Object::Ref(wrapper_ref)]));
    set_struct_root(&mut doc, wrap_st);
    assert!(has_issue(&verify_ua1(&doc), "7.1", "has no children"));
}

#[test]
fn struct_tree_depth_and_node_boundaries_are_enforced() {
    let mut doc = minimal_ua1_doc();

    // Exact MAX_STRUCT_DEPTH - 1 nested chain (128 elements: depths 0..=127) passes without truncation.
    let mut leaf = struct_elem(&mut doc, b"P", None);
    for _ in 1..MAX_STRUCT_DEPTH {
        let mut parent = Dict::new();
        parent.set(b"S", Object::Name(b"Div".to_vec()));
        parent.set(b"K", Object::Ref(leaf));
        leaf = doc.add(Object::Dict(parent));
    }
    let mut ok_depth = Dict::new();
    ok_depth.set(b"K", Object::Ref(leaf));
    set_struct_root(&mut doc, ok_depth);
    assert!(!has_issue(&verify_ua1(&doc), "7.1", "traversal limit"));

    // Wrapping in an array adds one level, reaching depth == MAX_STRUCT_DEPTH and triggering truncation.
    let mut over_depth = Dict::new();
    over_depth.set(b"K", Object::Array(vec![Object::Ref(leaf)]));
    set_struct_root(&mut doc, over_depth);
    assert!(has_issue(&verify_ua1(&doc), "7.1", "traversal limit"));

    // Exact MAX_STRUCT_NODES total nodes (1 array + MAX_STRUCT_NODES - 1 items) passes without truncation.
    let p_ref = struct_elem(&mut doc, b"P", None);
    let mut at_limit = vec![Object::Int(0); MAX_STRUCT_NODES - 1];
    at_limit[0] = Object::Ref(p_ref);
    let mut ok_nodes = Dict::new();
    ok_nodes.set(b"K", Object::Array(at_limit));
    set_struct_root(&mut doc, ok_nodes);
    assert!(!has_issue(&verify_ua1(&doc), "7.1", "traversal limit"));

    // One more item reaches state.nodes == MAX_STRUCT_NODES and triggers truncation.
    let mut over_nodes = Dict::new();
    over_nodes.set(b"K", Object::Array(vec![Object::Int(0); MAX_STRUCT_NODES]));
    set_struct_root(&mut doc, over_nodes);
    assert!(has_issue(&verify_ua1(&doc), "7.1", "traversal limit"));
}

#[test]
fn xmp_part_mismatch_info_title_struct_root_errors_and_rolemap_cycle() {
    let mut doc = minimal_ua1_doc();
    let meta_ref = make_xmp_stream(&mut doc, "2", None);
    update_catalog(&mut doc, |cat| {
        cat.set(b"Metadata", Object::Ref(meta_ref));
        cat.set(b"StructTreeRoot", Object::Int(42));
    });
    let issues = verify_ua1(&doc);
    assert!(has_issue(&issues, "7.1", "PDF/UA-1"), "{issues:?}");
    assert!(has_issue(&issues, "7.1", "has no title"), "{issues:?}");
    assert!(has_issue(&issues, "7.1", "no structure tree"), "{issues:?}");

    // /Info /Title satisfies title requirement when XMP dc:title is absent; /StructTreeRoot without /K reports missing children.
    let mut info = Dict::new();
    info.set(b"Title", Object::String(PdfString::literal(b"Fallback Info Title")));
    let info_ref = doc.add(Object::Dict(info));
    doc.trailer_mut().set(b"Info", Object::Ref(info_ref));
    set_struct_root(&mut doc, Dict::new());
    let issues2 = verify_ua1(&doc);
    assert!(!has_issue(&issues2, "7.1", "has no title"), "{issues2:?}");
    assert!(has_issue(&issues2, "7.1", "has no children"), "{issues2:?}");

    // Cyclic RoleMap (CycleA -> CycleB -> CycleA) terminates and reports non-standard role.
    let mut cyc_map = Dict::new();
    cyc_map.set(b"CycleA", Object::Name(b"CycleB".to_vec()));
    cyc_map.set(b"CycleB", Object::Name(b"CycleA".to_vec()));
    let cyc_elem_ref = struct_elem(&mut doc, b"CycleA", None);
    let mut cyc_st = Dict::new();
    cyc_st.set(b"RoleMap", Object::Dict(cyc_map));
    cyc_st.set(b"K", Object::Array(vec![Object::Ref(cyc_elem_ref)]));
    set_struct_root(&mut doc, cyc_st);
    assert!(has_issue(&verify_ua1(&doc), "7.1", "non-standard role"));

    // Page with /Annots and /Tabs /S passes tab-order check without a 7.18.3 issue.
    add_page_annot(&mut doc, Some(b"S"));
    assert!(!has_issue(&verify_ua1(&doc), "7.18.3", ""));
}

#[test]
fn compliant_pdfua2_document_and_version_variants_report_no_issues() {
    let (mut doc, pdf2_ns) = minimal_ua2_doc();
    update_catalog(&mut doc, |cat| cat.set(b"NeedsRendering", Object::Bool(false)));
    assert!(verify_ua2(&doc).is_empty(), "compliant UA-2 failed: {:?}", verify_ua2(&doc));

    // Version > 2.0 (2.1), Catalog /Version upgrade (1.7 -> 2.0), and header precedence (2.0 > 1.7) pass.
    doc.set_version("2.1");
    assert!(verify_ua2(&doc).is_empty(), "2.1 failed: {:?}", verify_ua2(&doc));

    doc.set_version("1.7");
    update_catalog(&mut doc, |cat| cat.set(b"Version", Object::Name(b"2.0".to_vec())));
    assert!(verify_ua2(&doc).is_empty(), "Catalog /Version /2.0 failed: {:?}", verify_ua2(&doc));

    doc.set_version("2.0");
    update_catalog(&mut doc, |cat| cat.set(b"Version", Object::Name(b"1.7".to_vec())));
    assert!(verify_ua2(&doc).is_empty(), "Header 2.0 with Catalog 1.7 failed: {:?}", verify_ua2(&doc));

    // Custom XML prefix for dc:title works via namespace-aware xmp::title_x_default.
    let prefixed_xmp = br#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description rdf:about="" xmlns:u="http://www.aiim.org/pdfua/ns/id/" xmlns:d="http://purl.org/dc/elements/1.1/">
<u:part>2</u:part><d:title><rdf:Alt><rdf:li xml:lang="x-default">Prefixed Title</rdf:li></rdf:Alt></d:title>
</rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end="w"?>"#;
    let prefixed_meta = make_xmp_stream_raw(&mut doc, prefixed_xmp);
    update_catalog(&mut doc, |cat| cat.set(b"Metadata", Object::Ref(prefixed_meta)));
    assert!(verify_ua2(&doc).is_empty(), "prefixed dc:title failed: {:?}", verify_ua2(&doc));

    // Direct /K pointing to single /Document dict, /Figure with /ActualText, /H, and H6 -> H7 pass.
    let fig_actual = figure_elem(&mut doc, Some(pdf2_ns), Some(b"ActualText"), b"Logo");
    let h_unnumbered = struct_elem(&mut doc, b"H", Some(pdf2_ns));
    let h6 = struct_elem(&mut doc, b"H6", Some(pdf2_ns));
    let h7 = struct_elem(&mut doc, b"H7", Some(pdf2_ns));
    let doc_elem_ref = doc_root_elem(&mut doc, pdf2_ns, vec![Object::Ref(h_unnumbered), Object::Ref(h6), Object::Ref(h7), Object::Ref(fig_actual)]);
    set_ua2_root_k(&mut doc, &[pdf2_ns], Object::Ref(doc_elem_ref), None);
    assert!(verify_ua2(&doc).is_empty(), "direct /K Document + H7 failed: {:?}", verify_ua2(&doc));

    // Role-mapped custom-namespace /Document root passes ISO 14289-2 §8.2.5.2.
    let mut root_map = Dict::new();
    root_map.set(b"MyDoc", Object::Array(vec![Object::Name(b"Document".to_vec()), Object::Ref(pdf2_ns)]));
    let custom_ns = make_ns_with_map(&mut doc, b"http://example.com/doc", Object::Dict(root_map));
    let my_doc = struct_elem(&mut doc, b"MyDoc", Some(custom_ns));
    set_ua2_root_k(&mut doc, &[pdf2_ns, custom_ns], Object::Array(vec![Object::Ref(my_doc)]), None);
    assert!(verify_ua2(&doc).is_empty(), "role-mapped /Document root failed: {:?}", verify_ua2(&doc));
}

#[test]
fn missing_ua2_requirements_and_version_errors_are_reported() {
    let mut doc = empty_catalog_doc();
    let issues = verify_ua2(&doc);
    assert!(has_issue(&issues, "5", "PDF 2.0 or later"), "{issues:?}");
    assert!(has_issue(&issues, "8.10.1", "no XMP metadata"), "{issues:?}");
    assert!(has_issue(&issues, "8.2.1", "/MarkInfo"), "{issues:?}");
    assert!(has_issue(&issues, "8.10.3", "DisplayDocTitle"), "{issues:?}");
    assert!(has_issue(&issues, "8.8", "/Lang"), "{issues:?}");
    assert!(has_issue(&issues, "8.2.1", "no structure tree"), "{issues:?}");

    // Strict ASCII digit validation on version strings and Catalog /Version.
    for bad_ver in ["notaversion", "x.0", "2.x", "+2.0", "2.+0", ".0", "2."] {
        doc.set_version(bad_ver);
        assert!(has_issue(&verify_ua2(&doc), "5", "PDF 2.0"), "version {bad_ver} should fail");
    }
    doc.set_version("1.7");
    for bad_cat_ver in [Object::Int(2), Object::Name(b"+2.0".to_vec()), Object::Name(b"\xff".to_vec())] {
        update_catalog(&mut doc, |c| c.set(b"Version", bad_cat_ver));
        assert!(has_issue(&verify_ua2(&doc), "5", "PDF 2.0"), "invalid Catalog /Version should fail");
    }

    // Non-dict StructTreeRoot, empty StructTreeRoot, and non-dict/non-array /K.
    update_catalog(&mut doc, |c| c.set(b"StructTreeRoot", Object::Int(7)));
    assert!(has_issue(&verify_ua2(&doc), "8.2.1", "no structure tree"));

    set_struct_root(&mut doc, Dict::new());
    let no_k = verify_ua2(&doc);
    assert!(has_issue(&no_k, "8.2.2", "http://iso.org/pdf2/ssn"), "{no_k:?}");
    assert!(has_issue(&no_k, "8.2.1", "has no children"), "{no_k:?}");

    let mut bad_k = Dict::new();
    bad_k.set(b"K", Object::Int(0));
    set_struct_root(&mut doc, bad_k);
    let bad_k_issues = verify_ua2(&doc);
    assert!(has_issue(&bad_k_issues, "8.2.5.2", "Document"), "{bad_k_issues:?}");
    assert!(has_issue(&bad_k_issues, "8.2.1", "has no children"), "{bad_k_issues:?}");
}

#[test]
fn ua2_xmp_title_lang_and_needs_rendering_are_checked() {
    let (mut doc, _) = minimal_ua2_doc();
    // Part 1 in XMP + missing dc:title, even with /Info /Title present, fails both clause 5 and 8.10.2.
    let bad_meta = make_xmp_stream(&mut doc, "1", None);
    let mut info = Dict::new();
    info.set(b"Title", Object::String(PdfString::literal(b"Deprecated Info Title")));
    let info_ref = doc.add(Object::Dict(info));
    doc.trailer_mut().set(b"Info", Object::Ref(info_ref));
    update_catalog(&mut doc, |cat| {
        cat.set(b"Metadata", Object::Ref(bad_meta));
        cat.set(b"Lang", Object::String(PdfString::literal(b"   ")));
        cat.set(b"NeedsRendering", Object::Bool(true));
    });
    let issues = verify_ua2(&doc);
    assert!(has_issue(&issues, "5", "PDF/UA-2"), "{issues:?}");
    assert!(has_issue(&issues, "8.10.2", "dc:title"), "{issues:?}");
    assert!(has_issue(&issues, "8.8", "/Lang"), "{issues:?}");
    assert!(has_issue(&issues, "8.1", "NeedsRendering"), "{issues:?}");

    // Whitespace-only dc:title also fails 8.10.2.
    let blank_meta = make_xmp_stream(&mut doc, "2", Some("   "));
    update_catalog(&mut doc, |cat| cat.set(b"Metadata", Object::Ref(blank_meta)));
    let blank_issues = verify_ua2(&doc);
    assert!(!has_issue(&blank_issues, "5", ""), "{blank_issues:?}");
    assert!(has_issue(&blank_issues, "8.10.2", "dc:title"), "{blank_issues:?}");
}

#[test]
fn ua2_namespace_and_document_root_rules_are_checked() {
    let (mut doc, pdf2_ns) = minimal_ua2_doc();
    let pdf17_ns = make_ns(&mut doc, PDF17_SSN.as_bytes());
    let doc_ok = struct_elem(&mut doc, b"Document", Some(pdf2_ns));
    let h1 = struct_elem(&mut doc, b"H1", Some(pdf2_ns));

    // /Namespaces with only PDF 1.7 namespace reports 8.2.2; multiple root children reports 8.2.5.2.
    set_ua2_root_k(&mut doc, &[pdf17_ns], Object::Array(vec![Object::Ref(doc_ok), Object::Ref(h1)]), None);
    let issues = verify_ua2(&doc);
    assert!(has_issue(&issues, "8.2.2", "http://iso.org/pdf2/ssn"), "{issues:?}");
    assert!(has_issue(&issues, "8.2.5.2", "Document"), "{issues:?}");

    // Single root element that is /Part in PDF 2.0 NS, /Document without /NS, or /Document in PDF 1.7 NS reports 8.2.5.2.
    let bad_roots =
        [struct_elem(&mut doc, b"Part", Some(pdf2_ns)), struct_elem(&mut doc, b"Document", None), struct_elem(&mut doc, b"Document", Some(pdf17_ns))];
    for root_elem in bad_roots {
        set_ua2_root_k(&mut doc, &[pdf2_ns, pdf17_ns], Object::Array(vec![Object::Ref(root_elem)]), None);
        assert!(has_issue(&verify_ua2(&doc), "8.2.5.2", "Document"));
    }

    // Single /Document element with wrong /Type fails both 8.2.5.2 and non-empty children 8.2.1.
    let mut bad_type = Dict::new();
    bad_type.set(b"Type", Object::Name(b"NotStructElem".to_vec()));
    bad_type.set(b"S", Object::Name(b"Document".to_vec()));
    bad_type.set(b"NS", Object::Ref(pdf2_ns));
    let bad_type_ref = doc.add(Object::Dict(bad_type));
    set_ua2_root_k(&mut doc, &[pdf2_ns], Object::Array(vec![Object::Ref(bad_type_ref)]), None);
    let bad_type_issues = verify_ua2(&doc);
    assert!(has_issue(&bad_type_issues, "8.2.5.2", "Document"), "{bad_type_issues:?}");
    assert!(has_issue(&bad_type_issues, "8.2.1", "has no children"), "{bad_type_issues:?}");
}

#[test]
fn ua2_roles_and_multihop_rolemap_ns_are_validated() {
    let (mut doc, pdf2_ns) = minimal_ua2_doc();
    let pdf17_ns = make_ns(&mut doc, PDF17_SSN.as_bytes());

    // Multi-hop /RoleMapNS chain: ns1 (HopFig -> [MidFig, ns2]) -> ns2 (MidFig -> [Figure, pdf2_ns]).
    let mut ns2_map = Dict::new();
    ns2_map.set(b"MidFig", Object::Array(vec![Object::Name(b"Figure".to_vec()), Object::Ref(pdf2_ns)]));
    let ns2 = make_ns_with_map(&mut doc, b"http://example.com/ns2", Object::Dict(ns2_map));

    let mut ns1_map = Dict::new();
    ns1_map.set(b"CustomPara", Object::Name(b"AliasP".to_vec()));
    ns1_map.set(b"CustomArt", Object::Array(vec![Object::Name(b"Art".to_vec()), Object::Ref(pdf17_ns)]));
    ns1_map.set(b"HopFig", Object::Array(vec![Object::Name(b"MidFig".to_vec()), Object::Ref(ns2)]));
    ns1_map.set(b"CustomH8", Object::Array(vec![Object::Name(b"H8".to_vec()), Object::Ref(pdf2_ns)]));
    let ns1 = make_ns_with_map(&mut doc, b"http://example.com/ns1", Object::Dict(ns1_map));

    let mut role_map = Dict::new();
    role_map.set(b"AliasP", Object::Name(b"P".to_vec()));

    let kids = vec![
        Object::Ref(struct_elem(&mut doc, b"AliasP", None)),
        Object::Ref(struct_elem(&mut doc, b"Art", Some(pdf17_ns))),
        Object::Ref(struct_elem(&mut doc, b"CustomPara", Some(ns1))),
        Object::Ref(struct_elem(&mut doc, b"CustomArt", Some(ns1))),
        Object::Ref(struct_elem(&mut doc, b"H6", Some(pdf2_ns))),
        Object::Ref(struct_elem(&mut doc, b"CustomH8", Some(ns1))),
        Object::Ref(struct_elem(&mut doc, b"HopFig", Some(ns1))),
    ];
    set_ua2_doc_kids(&mut doc, pdf2_ns, kids, &[pdf17_ns, ns1, ns2], Some(role_map));
    let issues = verify_ua2(&doc);
    assert!(!has_issue(&issues, "8.2.2", ""), "valid roles flagged: {issues:?}");
    assert_eq!(count_issues(&issues, "8.2.5.28", "Figure"), 1, "{issues:?}");
    assert_eq!(count_issues(&issues, "8.2.5.12", "H6 -> H8"), 1, "{issues:?}");
}

#[test]
fn ua2_invalid_roles_rolemap_ns_cycles_and_hop_limits_are_rejected() {
    let (mut doc, pdf2_ns) = minimal_ua2_doc();
    let pdf17_ns = make_ns(&mut doc, PDF17_SSN.as_bytes());
    let empty_ns = doc.add(Object::Dict(Dict::new()));
    let non_dict_ns = doc.add(Object::Int(99));
    let bad_ns_no_map = make_ns(&mut doc, b"http://example.com/nomap");
    let non_dict_map_ns = make_ns_with_map(&mut doc, b"http://example.com/nondictmap", Object::Int(5));

    let mut bad_map = Dict::new();
    bad_map.set(b"BadName", Object::Name(b"NotStandard".to_vec()));
    bad_map.set(b"BadArrLen", Object::Array(vec![Object::Name(b"P".to_vec())]));
    bad_map.set(b"BadArrFirst", Object::Array(vec![Object::Int(1), Object::Ref(pdf2_ns)]));
    bad_map.set(b"BadTargetNs", Object::Array(vec![Object::Name(b"P".to_vec()), Object::Ref(empty_ns)]));
    bad_map.set(b"BadPdf2Role", Object::Array(vec![Object::Name(b"Art".to_vec()), Object::Ref(pdf2_ns)]));
    bad_map.set(b"BadPdf17Role", Object::Array(vec![Object::Name(b"Aside".to_vec()), Object::Ref(pdf17_ns)]));
    bad_map.set(b"BadType", Object::Int(123));
    let bad_custom_ns = make_ns_with_map(&mut doc, b"http://example.com/bad", Object::Dict(bad_map));

    // Cyclic /RoleMapNS across 2 namespaces: CycA (cyc1) -> CycB (cyc2) -> CycA (cyc1).
    let cyc1_ref = doc.add(Object::Null);
    let mut cyc2_map = Dict::new();
    cyc2_map.set(b"CycB", Object::Array(vec![Object::Name(b"CycA".to_vec()), Object::Ref(cyc1_ref)]));
    let cyc2_ref = make_ns_with_map(&mut doc, b"http://example.com/cyc2", Object::Dict(cyc2_map));
    let mut cyc1_map = Dict::new();
    cyc1_map.set(b"CycA", Object::Array(vec![Object::Name(b"CycB".to_vec()), Object::Ref(cyc2_ref)]));
    let mut cyc1_dict = Dict::new();
    cyc1_dict.set(b"NS", Object::String(PdfString::literal(b"http://example.com/cyc1")));
    cyc1_dict.set(b"RoleMapNS", Object::Dict(cyc1_map));
    doc.set(cyc1_ref, Object::Dict(cyc1_dict));

    // Non-cyclic /RoleMapNS chain exceeding MAX_ROLE_MAP_HOPS.
    let mut hop_target_ns = pdf2_ns;
    let mut hop_target_role = b"P".to_vec();
    for i in (0..MAX_ROLE_MAP_HOPS).rev() {
        let role = format!("Hop{i}").into_bytes();
        let mut m = Dict::new();
        m.set(role.as_slice(), Object::Array(vec![Object::Name(hop_target_role), Object::Ref(hop_target_ns)]));
        hop_target_ns = make_ns_with_map(&mut doc, format!("http://example.com/hop{i}").as_bytes(), Object::Dict(m));
        hop_target_role = role;
    }

    let invalid_elems = [
        struct_elem(&mut doc, b"Art", Some(pdf2_ns)),
        struct_elem(&mut doc, b"Bogus", Some(pdf2_ns)),
        struct_elem(&mut doc, b"H0", Some(pdf2_ns)),
        struct_elem(&mut doc, b"H01", Some(pdf2_ns)),
        struct_elem(&mut doc, b"H+1", Some(pdf2_ns)),
        struct_elem(&mut doc, b"H1a", Some(pdf2_ns)),
        struct_elem(&mut doc, b"H99999", Some(pdf2_ns)),
        struct_elem(&mut doc, b"H\xff", Some(pdf2_ns)),
        struct_elem(&mut doc, b"Aside", Some(pdf17_ns)),
        struct_elem(&mut doc, b"P", Some(empty_ns)),
        struct_elem(&mut doc, b"P", Some(non_dict_ns)),
        struct_elem(&mut doc, b"X", Some(bad_ns_no_map)),
        struct_elem(&mut doc, b"X", Some(non_dict_map_ns)),
        struct_elem(&mut doc, b"MissingKey", Some(bad_custom_ns)),
        struct_elem(&mut doc, b"BadName", Some(bad_custom_ns)),
        struct_elem(&mut doc, b"BadArrLen", Some(bad_custom_ns)),
        struct_elem(&mut doc, b"BadArrFirst", Some(bad_custom_ns)),
        struct_elem(&mut doc, b"BadTargetNs", Some(bad_custom_ns)),
        struct_elem(&mut doc, b"BadPdf2Role", Some(bad_custom_ns)),
        struct_elem(&mut doc, b"BadPdf17Role", Some(bad_custom_ns)),
        struct_elem(&mut doc, b"BadType", Some(bad_custom_ns)),
        struct_elem(&mut doc, b"CycA", Some(cyc1_ref)),
        struct_elem(&mut doc, &hop_target_role, Some(hop_target_ns)),
    ];
    for elem in invalid_elems {
        set_ua2_doc_kids(&mut doc, pdf2_ns, vec![Object::Ref(elem)], &[pdf17_ns], None);
        let res = verify_ua2(&doc);
        assert_eq!(count_issues(&res, "8.2.2", "/RoleMapNS"), 1, "expected 8.2.2: {res:?}");
    }
}

#[test]
fn ua2_figure_blank_alt_page_tabs_and_traversal_limit() {
    let (mut doc, pdf2_ns) = minimal_ua2_doc();
    let blank_fig1 = figure_elem(&mut doc, Some(pdf2_ns), Some(b"Alt"), b"   ");
    let blank_fig2 = figure_elem(&mut doc, Some(pdf2_ns), Some(b"Alt"), b"");
    set_ua2_doc_kids(&mut doc, pdf2_ns, vec![Object::Ref(blank_fig1), Object::Ref(blank_fig2)], &[], None);
    add_page_annot(&mut doc, None);

    let issues = verify_ua2(&doc);
    assert_eq!(count_issues(&issues, "8.2.5.28", "Figure"), 1, "{issues:?}");
    assert!(issues.iter().any(|i| i.clause == "8.9.2.1" && i.page == Some(0) && i.value.as_deref() == Some("1")), "{issues:?}");

    // Adding /Tabs /S clears clause 8.9.2.1.
    add_page_annot(&mut doc, Some(b"S"));
    assert!(!has_issue(&verify_ua2(&doc), "8.9.2.1", ""));

    // Exceeding MAX_STRUCT_NODES reports clause 8.2.1 traversal limit.
    set_ua2_doc_kids(&mut doc, pdf2_ns, vec![Object::Int(0); MAX_STRUCT_NODES], &[], None);
    assert!(has_issue(&verify_ua2(&doc), "8.2.1", "traversal limit"));
}
