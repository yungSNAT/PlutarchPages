use super::*;
use pdfcraft_cos::{PdfString, Stream};

fn minimal_ua1_doc() -> Document {
    let mut doc = Document::new_empty();
    let xmp = br#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about="" xmlns:pdfuaid="http://www.aiim.org/pdfua/ns/id/" xmlns:dc="http://purl.org/dc/elements/1.1/">
   <pdfuaid:part>1</pdfuaid:part>
   <dc:title><rdf:Alt><rdf:li xml:lang="x-default">Accessible Report</rdf:li></rdf:Alt></dc:title>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"#;
    let mut meta_dict = Dict::new();
    meta_dict.set(b"Type", Object::Name(b"Metadata".to_vec()));
    meta_dict.set(b"Subtype", Object::Name(b"XML".to_vec()));
    let meta_ref = doc.add(Object::Stream(Stream::from_raw(meta_dict, xmp.to_vec())));

    let mut fig = Dict::new();
    fig.set(b"Type", Object::Name(b"StructElem".to_vec()));
    fig.set(b"S", Object::Name(b"Figure".to_vec()));
    fig.set(b"Alt", Object::String(PdfString::literal(b"Bar chart")));
    let fig_ref = doc.add(Object::Dict(fig));

    let mut h1 = Dict::new();
    h1.set(b"Type", Object::Name(b"StructElem".to_vec()));
    h1.set(b"S", Object::Name(b"H1".to_vec()));
    let h1_ref = doc.add(Object::Dict(h1));

    let mut h2 = Dict::new();
    h2.set(b"Type", Object::Name(b"StructElem".to_vec()));
    h2.set(b"S", Object::Name(b"H2".to_vec()));
    let h2_ref = doc.add(Object::Dict(h2));

    let mut st_root = Dict::new();
    st_root.set(b"Type", Object::Name(b"StructTreeRoot".to_vec()));
    st_root.set(b"K", Object::Array(vec![Object::Ref(h1_ref), Object::Ref(h2_ref), Object::Ref(fig_ref)]));
    let st_ref = doc.add(Object::Dict(st_root));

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

#[test]
fn compliant_pdfua1_document_reports_no_issues() {
    let doc = minimal_ua1_doc();
    let issues = verify_ua1(&doc);
    assert!(issues.is_empty(), "unexpected issues: {issues:?}");
}

#[test]
fn missing_ua1_requirements_are_reported() {
    let mut doc = Document::new_empty();
    let mut cat = Dict::new();
    cat.set(b"Type", Object::Name(b"Catalog".to_vec()));
    let cat_ref = doc.add(Object::Dict(cat));
    doc.trailer_mut().set(b"Root", Object::Ref(cat_ref));

    let issues = verify_ua1(&doc);
    let msgs: Vec<&str> = issues.iter().map(|i| i.pattern).collect();
    assert!(msgs.contains(&"The document has no XMP metadata"));
    assert!(msgs.contains(&"The document is not marked as tagged (/MarkInfo /Marked true)"));
    assert!(msgs.contains(&"ViewerPreferences does not enable DisplayDocTitle"));
    assert!(msgs.contains(&"The document catalog has no natural language (/Lang)"));
    assert!(msgs.contains(&"The document has no structure tree (/StructTreeRoot)"));
}

#[test]
fn figure_without_alt_and_skipped_headings_are_flagged() {
    let mut doc = minimal_ua1_doc();
    let mut fig = Dict::new();
    fig.set(b"S", Object::Name(b"Figure".to_vec()));
    let fig_ref = doc.add(Object::Dict(fig));

    let mut h1 = Dict::new();
    h1.set(b"S", Object::Name(b"H1".to_vec()));
    let h1_ref = doc.add(Object::Dict(h1));

    let mut h3 = Dict::new();
    h3.set(b"S", Object::Name(b"H3".to_vec()));
    let h3_ref = doc.add(Object::Dict(h3));

    let mut st_root = Dict::new();
    st_root.set(b"K", Object::Array(vec![Object::Ref(h1_ref), Object::Ref(h3_ref), Object::Ref(fig_ref)]));
    let st_ref = doc.add(Object::Dict(st_root));
    if let Some(root_ref) = doc.root() {
        let mut cat = doc.get(root_ref).as_dict().cloned().unwrap_or_default();
        cat.set(b"StructTreeRoot", Object::Ref(st_ref));
        doc.set(root_ref, Object::Dict(cat));
    }

    let issues = verify_ua1(&doc);
    assert!(issues.iter().any(|i| i.clause == "7.3" && i.message.contains("Figure")));
    assert!(issues.iter().any(|i| i.clause == "7.4" && i.message.contains("H1 -> H3")));
}

#[test]
fn rolemap_empty_k_cycles_and_page_tab_order_are_checked() {
    let mut doc = minimal_ua1_doc();

    // RoleMap maps CustomFig -> Figure and CustomSub -> H3, plus cyclic K ref.
    let mut role_map = Dict::new();
    role_map.set(b"CustomFig", Object::Name(b"Figure".to_vec()));
    role_map.set(b"CustomSub", Object::Name(b"H3".to_vec()));

    let mut fig = Dict::new();
    fig.set(b"S", Object::Name(b"CustomFig".to_vec()));
    let fig_ref = doc.add(Object::Dict(fig));

    let mut h1 = Dict::new();
    h1.set(b"S", Object::Name(b"H1".to_vec()));
    let h1_ref = doc.add(Object::Dict(h1));

    let mut h3 = Dict::new();
    h3.set(b"S", Object::Name(b"CustomSub".to_vec()));
    h3.set(b"K", Object::Ref(h1_ref)); // cycle back to h1_ref
    let h3_ref = doc.add(Object::Dict(h3));

    let mut st_root = Dict::new();
    st_root.set(b"RoleMap", Object::Dict(role_map));
    st_root.set(b"K", Object::Array(vec![Object::Ref(h1_ref), Object::Ref(h3_ref), Object::Ref(fig_ref)]));
    let st_ref = doc.add(Object::Dict(st_root));

    // Add an annotation to page 1 without /Tabs /S.
    let annot_ref = doc.add(Object::Dict(Dict::new()));
    let page_ref = pdfcraft_model::pages(&doc)[0].obj;
    let mut page_dict = doc.get(page_ref).as_dict().cloned().unwrap_or_default();
    page_dict.set(b"Annots", Object::Array(vec![Object::Ref(annot_ref)]));
    doc.set(page_ref, Object::Dict(page_dict));

    if let Some(root_ref) = doc.root() {
        let mut cat = doc.get(root_ref).as_dict().cloned().unwrap_or_default();
        cat.set(b"StructTreeRoot", Object::Ref(st_ref));
        doc.set(root_ref, Object::Dict(cat));
    }
    let issues = verify_ua1(&doc);
    assert!(issues.iter().any(|i| i.clause == "7.3"));
    assert!(issues.iter().any(|i| i.clause == "7.4"));
    assert!(issues.iter().any(|i| i.clause == "7.18.3" && i.page == Some(0)));

    // Empty /K [] reports missing children.
    let mut empty_st = Dict::new();
    empty_st.set(b"K", Object::Array(Vec::new()));
    let empty_st_ref = doc.add(Object::Dict(empty_st));
    if let Some(root_ref) = doc.root() {
        let mut cat = doc.get(root_ref).as_dict().cloned().unwrap_or_default();
        cat.set(b"StructTreeRoot", Object::Ref(empty_st_ref));
        doc.set(root_ref, Object::Dict(cat));
    }
    let empty_issues = verify_ua1(&doc);
    assert!(empty_issues.iter().any(|i| i.pattern == "The structure tree (/StructTreeRoot) has no children"));

    // Bare empty dictionary without /S does not count as a valid structure element.
    let bare_ref = doc.add(Object::Dict(Dict::new()));
    let mut bare_st = Dict::new();
    bare_st.set(b"K", Object::Array(vec![Object::Ref(bare_ref)]));
    let bare_st_ref = doc.add(Object::Dict(bare_st));
    if let Some(root_ref) = doc.root() {
        let mut cat = doc.get(root_ref).as_dict().cloned().unwrap_or_default();
        cat.set(b"StructTreeRoot", Object::Ref(bare_st_ref));
        doc.set(root_ref, Object::Dict(cat));
    }
    let bare_issues = verify_ua1(&doc);
    assert!(bare_issues.iter().any(|i| i.pattern == "The structure tree (/StructTreeRoot) has no children"));

    // Unmapped non-standard roles (/S /Bogus) report once and fail non-empty check.
    let mut bogus = Dict::new();
    bogus.set(b"S", Object::Name(b"Bogus".to_vec()));
    let bogus_ref = doc.add(Object::Dict(bogus.clone()));
    let bogus_ref2 = doc.add(Object::Dict(bogus));
    let mut bogus_st = Dict::new();
    bogus_st.set(b"K", Object::Array(vec![Object::Ref(bogus_ref), Object::Ref(bogus_ref2)]));
    let bogus_st_ref = doc.add(Object::Dict(bogus_st));
    if let Some(root_ref) = doc.root() {
        let mut cat = doc.get(root_ref).as_dict().cloned().unwrap_or_default();
        cat.set(b"StructTreeRoot", Object::Ref(bogus_st_ref));
        doc.set(root_ref, Object::Dict(cat));
    }
    let bogus_issues = verify_ua1(&doc);
    assert!(bogus_issues.iter().any(|i| i.pattern.contains("non-standard role")));
    assert!(bogus_issues.iter().any(|i| i.pattern == "The structure tree (/StructTreeRoot) has no children"));

    // Malformed intermediate dict without /S does not recurse into nested /K.
    let mut child_p = Dict::new();
    child_p.set(b"S", Object::Name(b"P".to_vec()));
    let child_p_ref = doc.add(Object::Dict(child_p));
    let mut wrapper = Dict::new();
    wrapper.set(b"K", Object::Array(vec![Object::Ref(child_p_ref)]));
    let wrapper_ref = doc.add(Object::Dict(wrapper));
    let mut wrap_st = Dict::new();
    wrap_st.set(b"K", Object::Array(vec![Object::Ref(wrapper_ref)]));
    let wrap_st_ref = doc.add(Object::Dict(wrap_st));
    if let Some(root_ref) = doc.root() {
        let mut cat = doc.get(root_ref).as_dict().cloned().unwrap_or_default();
        cat.set(b"StructTreeRoot", Object::Ref(wrap_st_ref));
        doc.set(root_ref, Object::Dict(cat));
    }
    let wrap_issues = verify_ua1(&doc);
    assert!(wrap_issues.iter().any(|i| i.pattern == "The structure tree (/StructTreeRoot) has no children"));

    // Large array of primitives consumes MAX_STRUCT_NODES and triggers truncation.
    let mut huge_st = Dict::new();
    huge_st.set(b"K", Object::Array(vec![Object::Int(0); MAX_STRUCT_NODES + 2]));
    let huge_st_ref = doc.add(Object::Dict(huge_st));
    if let Some(root_ref) = doc.root() {
        let mut cat = doc.get(root_ref).as_dict().cloned().unwrap_or_default();
        cat.set(b"StructTreeRoot", Object::Ref(huge_st_ref));
        doc.set(root_ref, Object::Dict(cat));
    }
    let huge_issues = verify_ua1(&doc);
    assert!(huge_issues.iter().any(|i| i.pattern.contains("traversal limit")));
}

#[test]
fn xmp_part_mismatch_info_title_struct_root_errors_and_rolemap_cycle() {
    let mut doc = minimal_ua1_doc();
    let bad_xmp = br#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about="" xmlns:pdfuaid="http://www.aiim.org/pdfua/ns/id/">
   <pdfuaid:part>2</pdfuaid:part>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"#;
    let mut meta_dict = Dict::new();
    meta_dict.set(b"Type", Object::Name(b"Metadata".to_vec()));
    meta_dict.set(b"Subtype", Object::Name(b"XML".to_vec()));
    let meta_ref = doc.add(Object::Stream(Stream::from_raw(meta_dict, bad_xmp.to_vec())));
    if let Some(root_ref) = doc.root() {
        let mut cat = doc.get(root_ref).as_dict().cloned().unwrap_or_default();
        cat.set(b"Metadata", Object::Ref(meta_ref));
        cat.set(b"StructTreeRoot", Object::Int(42));
        doc.set(root_ref, Object::Dict(cat));
    }
    let issues = verify_ua1(&doc);
    assert!(issues.iter().any(|i| i.message.contains("PDF/UA-1")));
    assert!(issues.iter().any(|i| i.pattern == "The PDF/UA document has no title"));
    assert!(issues.iter().any(|i| i.pattern == "The document has no structure tree (/StructTreeRoot)"));

    // /Info /Title satisfies title requirement when XMP dc:title is absent; /StructTreeRoot without /K reports missing children.
    let mut info = Dict::new();
    info.set(b"Title", Object::String(PdfString::literal(b"Fallback Info Title")));
    let info_ref = doc.add(Object::Dict(info));
    doc.trailer_mut().set(b"Info", Object::Ref(info_ref));
    let no_k_ref = doc.add(Object::Dict(Dict::new()));
    if let Some(root_ref) = doc.root() {
        let mut cat = doc.get(root_ref).as_dict().cloned().unwrap_or_default();
        cat.set(b"StructTreeRoot", Object::Ref(no_k_ref));
        doc.set(root_ref, Object::Dict(cat));
    }
    let issues2 = verify_ua1(&doc);
    assert!(!issues2.iter().any(|i| i.pattern == "The PDF/UA document has no title"));
    assert!(issues2.iter().any(|i| i.pattern == "The structure tree (/StructTreeRoot) has no children"));

    // Cyclic RoleMap (CycleA -> CycleB -> CycleA) terminates and reports non-standard role.
    let mut cyc_map = Dict::new();
    cyc_map.set(b"CycleA", Object::Name(b"CycleB".to_vec()));
    cyc_map.set(b"CycleB", Object::Name(b"CycleA".to_vec()));
    let mut cyc_elem = Dict::new();
    cyc_elem.set(b"S", Object::Name(b"CycleA".to_vec()));
    let cyc_elem_ref = doc.add(Object::Dict(cyc_elem));
    let mut cyc_st = Dict::new();
    cyc_st.set(b"RoleMap", Object::Dict(cyc_map));
    cyc_st.set(b"K", Object::Array(vec![Object::Ref(cyc_elem_ref)]));
    let cyc_st_ref = doc.add(Object::Dict(cyc_st));
    if let Some(root_ref) = doc.root() {
        let mut cat = doc.get(root_ref).as_dict().cloned().unwrap_or_default();
        cat.set(b"StructTreeRoot", Object::Ref(cyc_st_ref));
        doc.set(root_ref, Object::Dict(cat));
    }
    let cyc_issues = verify_ua1(&doc);
    assert!(cyc_issues.iter().any(|i| i.pattern.contains("non-standard role")));

    // Page with /Annots and /Tabs /S passes tab-order check without a 7.18.3 issue.
    let annot_ref = doc.add(Object::Dict(Dict::new()));
    let page_ref = pdfcraft_model::pages(&doc)[0].obj;
    let mut page_dict = doc.get(page_ref).as_dict().cloned().unwrap_or_default();
    page_dict.set(b"Annots", Object::Array(vec![Object::Ref(annot_ref)]));
    page_dict.set(b"Tabs", Object::Name(b"S".to_vec()));
    doc.set(page_ref, Object::Dict(page_dict));
    let tab_ok_issues = verify_ua1(&doc);
    assert!(!tab_ok_issues.iter().any(|i| i.clause == "7.18.3"));
}
