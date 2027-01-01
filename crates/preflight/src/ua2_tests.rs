use super::*;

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
<u:part>2</u:part><u:rev>2024</u:rev><d:title><rdf:Alt><rdf:li xml:lang="x-default">Prefixed Title</rdf:li></rdf:Alt></d:title>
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
    set_ua2_root_k(&mut doc, &[custom_ns], Object::Array(vec![Object::Ref(my_doc)]), None);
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
    assert!(has_issue(&no_k, "8.2.2", "/Namespaces"), "{no_k:?}");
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
fn ua2_requires_the_2024_revision() {
    let (mut doc, _) = minimal_ua2_doc();
    for revision in [None, Some(""), Some("2023"), Some("20240")] {
        let metadata = make_xmp_with_revision(&mut doc, "2", Some("Title"), revision);
        update_catalog(&mut doc, |cat| cat.set(b"Metadata", Object::Ref(metadata)));
        let issues = verify_ua2(&doc);
        assert_eq!(issues.len(), 1, "{revision:?}: {issues:?}");
        assert!(has_issue(&issues, "5", "pdfuaid:rev"), "{issues:?}");
    }
}

#[test]
fn ua2_registers_the_namespace_dictionary_used_by_the_element() {
    let (mut doc, pdf2_ns) = minimal_ua2_doc();
    let same_uri = make_ns(&mut doc, PDF2_SSN.as_bytes());
    let elem = struct_elem(&mut doc, b"P", Some(same_uri));
    set_ua2_doc_kids(&mut doc, pdf2_ns, vec![Object::Ref(elem)], &[], None);
    let issues = verify_ua2(&doc);
    assert_eq!(count_issues(&issues, "8.2.2", "/Namespaces"), 1, "{issues:?}");
    set_ua2_doc_kids(&mut doc, pdf2_ns, vec![Object::Ref(elem)], &[same_uri], None);
    assert!(verify_ua2(&doc).is_empty());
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
    assert!(has_issue(&issues, "8.2.2", "/Namespaces"), "{issues:?}");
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
    ];
    for elem in invalid_elems {
        set_ua2_doc_kids(&mut doc, pdf2_ns, vec![Object::Ref(elem)], &[pdf17_ns], None);
        let res = verify_ua2(&doc);
        assert_eq!(count_issues(&res, "8.2.2", "/RoleMapNS"), 1, "expected 8.2.2: {res:?}");
    }
}

#[test]
fn ua2_counts_role_map_transitions_without_charging_the_terminal_namespace() {
    let (mut doc, pdf2_ns) = minimal_ua2_doc();
    let mut target = pdf2_ns;
    for hop in 1..=MAX_ROLE_MAP_HOPS + 1 {
        let mut map = Dict::new();
        map.set(b"P", Object::Array(vec![Object::Name(b"P".to_vec()), Object::Ref(target)]));
        target = make_ns_with_map(&mut doc, format!("http://example.com/hop{hop}").as_bytes(), Object::Dict(map));
        let elem = struct_elem(&mut doc, b"P", Some(target));
        // Only the structure element's namespace is directly referenced by the tree.
        set_ua2_doc_kids(&mut doc, pdf2_ns, vec![Object::Ref(elem)], &[target], None);
        let issues = verify_ua2(&doc);
        assert_eq!(has_issue(&issues, "8.2.2", "/RoleMapNS"), hop > MAX_ROLE_MAP_HOPS, "{hop}: {issues:?}");
        assert!(!has_issue(&issues, "8.2.2", "/Namespaces"), "{issues:?}");
    }
}

#[test]
fn ua2_shares_the_hop_limit_when_a_role_map_switches_to_pdf_17() {
    let (mut doc, pdf2_ns) = minimal_ua2_doc();
    let pdf17_ns = make_ns(&mut doc, PDF17_SSN.as_bytes());
    for target in [Object::name("Alias"), Object::Array(vec![Object::name("Alias"), Object::Ref(pdf17_ns)])] {
        let mut ns_map = Dict::new();
        ns_map.set(b"Custom", target);
        let ns = make_ns_with_map(&mut doc, b"http://example.com/mixed", Object::Dict(ns_map));
        let elem = struct_elem(&mut doc, b"Custom", Some(ns));
        let mut role_map = Dict::new();
        let mut role = b"P".to_vec();
        for hop in 1..=MAX_ROLE_MAP_HOPS {
            role_map.set(b"Alias", Object::Name(role.clone()));
            set_ua2_doc_kids(&mut doc, pdf2_ns, vec![Object::Ref(elem)], &[ns], Some(role_map.clone()));
            let issues = verify_ua2(&doc);
            assert_eq!(has_issue(&issues, "8.2.2", "/RoleMapNS"), hop == MAX_ROLE_MAP_HOPS, "{hop}: {issues:?}");
            let next = format!("R{hop}").into_bytes();
            role_map.set(next.as_slice(), Object::Name(role));
            role = next;
        }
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
