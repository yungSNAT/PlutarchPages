//! PDF/UA-1 (ISO 14289-1:2014) structure preflight verification.
//!
//! Checks the object-graph accessibility requirements that can be decided statically:
//! - XMP metadata identifying `pdfuaid:part` = `1` and a non-empty document title;
//! - `/MarkInfo << /Marked true >>` and `/ViewerPreferences << /DisplayDocTitle true >>`;
//! - `/Lang` natural-language tag on the document catalog;
//! - `/StructTreeRoot` with non-empty `/K` children;
//! - `/Figure` structure elements carrying non-empty `/Alt` or `/ActualText`;
//! - Heading hierarchy (`H1`..`H6`) without skipped levels (e.g. `H1` -> `H3`);
//! - Pages with annotations using structure tab order (`/Tabs /S`).

use std::collections::HashSet;

use pdfcraft_cos::{Dict, Document, ObjRef, Object};

use crate::{Issue, catalog, metadata, xmp};

/// Maximum structure elements visited during a PDF/UA-1 tree walk so cyclic or pathological
/// structure trees remain bounded.
const MAX_STRUCT_NODES: usize = 65_536;
const MAX_STRUCT_DEPTH: usize = 128;

/// Verifies a document against the object-graph clauses of ISO 14289-1:2014 (PDF/UA-1).
#[must_use]
pub fn verify_ua1(doc: &Document) -> Vec<Issue> {
    let mut out = Vec::new();
    let cat = catalog(doc);

    check_xmp_ua1(doc, &cat, &mut out);
    check_catalog_ua1(doc, &cat, &mut out);
    check_struct_tree(doc, &cat, &mut out);
    check_page_tab_order(doc, &mut out);

    out
}

fn ua_issue(clause: &'static str, pattern: &'static str) -> Issue {
    Issue { clause, message: pattern.to_owned(), pattern, value: None, values: Vec::new(), page: None, object: None, fixable: false }
}

fn ua_issue_val(clause: &'static str, pattern: &'static str, value: String) -> Issue {
    let message = crate::fill(pattern, Some(&value), &[]);
    Issue { clause, message, pattern, value: Some(value), values: Vec::new(), page: None, object: None, fixable: false }
}

fn check_xmp_ua1(doc: &Document, cat: &Dict, out: &mut Vec<Issue>) {
    let Some(x) = metadata(doc) else {
        out.push(ua_issue("7.1", "The document has no XMP metadata"));
        return;
    };
    let part = xmp::identifier(&x, xmp::PDFUA_ID, "part").and_then(|p| p.parse::<u8>().ok());
    if part != Some(1) {
        out.push(ua_issue_val("7.1", "The metadata doesn't identify the file as {}", "PDF/UA-1".to_owned()));
    }
    let has_xmp_title = xmp::value(&x, "dc:title").is_some_and(|t| !t.trim().is_empty());
    let has_info_title = doc
        .trailer()
        .get(b"Info")
        .and_then(|o| doc.resolve(o).as_dict().cloned())
        .and_then(|d| d.get(b"Title").and_then(|v| doc.resolve(v).as_string().map(|s| s.to_text())))
        .is_some_and(|t| !t.trim().is_empty());
    if !has_xmp_title && !has_info_title {
        out.push(ua_issue("7.1", "The PDF/UA document has no title"));
    }
    let _ = cat;
}

fn check_catalog_ua1(doc: &Document, cat: &Dict, out: &mut Vec<Issue>) {
    let marked =
        cat.get(b"MarkInfo").and_then(|o| doc.resolve(o).as_dict().cloned()).is_some_and(|d| matches!(d.get(b"Marked"), Some(Object::Bool(true))));
    if !marked {
        out.push(ua_issue("7.1", "The document is not marked as tagged (/MarkInfo /Marked true)"));
    }

    let display_title = cat
        .get(b"ViewerPreferences")
        .and_then(|o| doc.resolve(o).as_dict().cloned())
        .is_some_and(|d| matches!(d.get(b"DisplayDocTitle"), Some(Object::Bool(true))));
    if !display_title {
        out.push(ua_issue("7.1", "ViewerPreferences does not enable DisplayDocTitle"));
    }

    let has_lang = cat.get(b"Lang").and_then(|o| doc.resolve(o).as_string().map(|s| s.to_text())).is_some_and(|s| !s.trim().is_empty());
    if !has_lang {
        out.push(ua_issue("7.2", "The document catalog has no natural language (/Lang)"));
    }
}

struct WalkState<'a> {
    visited: HashSet<ObjRef>,
    nodes: usize,
    struct_elems: usize,
    last_heading: Option<u8>,
    missing_alt_reported: bool,
    heading_skip_reported: bool,
    unknown_role_reported: bool,
    truncated_reported: bool,
    role_map: Option<&'a Dict>,
}

const STANDARD_ROLES: &[&[u8]] = &[
    b"Document",
    b"Part",
    b"Art",
    b"Sect",
    b"Div",
    b"BlockQuote",
    b"Caption",
    b"TOC",
    b"TOCI",
    b"Index",
    b"NonStruct",
    b"Private",
    b"P",
    b"H",
    b"H1",
    b"H2",
    b"H3",
    b"H4",
    b"H5",
    b"H6",
    b"L",
    b"LI",
    b"Lbl",
    b"LBody",
    b"Table",
    b"TR",
    b"TH",
    b"TD",
    b"THead",
    b"TBody",
    b"TFoot",
    b"Span",
    b"Quote",
    b"Note",
    b"Reference",
    b"BibEntry",
    b"Code",
    b"Link",
    b"Annot",
    b"Ruby",
    b"RB",
    b"RT",
    b"RP",
    b"Warichu",
    b"WT",
    b"WP",
    b"Figure",
    b"Formula",
    b"Form",
];

fn is_standard_role(role: &[u8]) -> bool {
    STANDARD_ROLES.contains(&role)
}

fn check_struct_tree(doc: &Document, cat: &Dict, out: &mut Vec<Issue>) {
    let Some(root_obj) = cat.get(b"StructTreeRoot") else {
        out.push(ua_issue("7.1", "The document has no structure tree (/StructTreeRoot)"));
        return;
    };
    let root = doc.resolve(root_obj);
    let Some(root_dict) = root.as_dict() else {
        out.push(ua_issue("7.1", "The document has no structure tree (/StructTreeRoot)"));
        return;
    };
    let Some(kids) = root_dict.get(b"K") else {
        out.push(ua_issue("7.1", "The structure tree (/StructTreeRoot) has no children"));
        return;
    };
    let role_map_obj = root_dict.get(b"RoleMap").map(|o| doc.resolve(o));
    let role_map = role_map_obj.as_deref().and_then(Object::as_dict);
    let mut state = WalkState {
        visited: HashSet::new(),
        nodes: 0,
        struct_elems: 0,
        last_heading: None,
        missing_alt_reported: false,
        heading_skip_reported: false,
        unknown_role_reported: false,
        truncated_reported: false,
        role_map,
    };
    walk_kids(doc, kids, 0, &mut state, out);
    if state.struct_elems == 0 && !state.truncated_reported {
        out.push(ua_issue("7.1", "The structure tree (/StructTreeRoot) has no children"));
    }
}

fn walk_kids(doc: &Document, obj: &Object, depth: usize, state: &mut WalkState<'_>, out: &mut Vec<Issue>) {
    if depth >= MAX_STRUCT_DEPTH || state.nodes >= MAX_STRUCT_NODES {
        if !state.truncated_reported {
            state.truncated_reported = true;
            out.push(ua_issue("7.1", "The structure tree exceeds the preflight traversal limit"));
        }
        return;
    }
    state.nodes += 1;
    if let Object::Ref(r) = obj
        && !state.visited.insert(*r)
    {
        return;
    }
    let resolved = doc.resolve(obj);
    match &*resolved {
        Object::Array(arr) => {
            for item in arr {
                walk_kids(doc, item, depth + 1, state, out);
                if state.truncated_reported {
                    break;
                }
            }
        }
        Object::Dict(dict) => {
            let valid_type = dict.get(b"Type").is_none_or(|v| doc.resolve(v).as_name() == Some(b"StructElem"));
            let has_role = dict.get(b"S").is_some_and(|v| doc.resolve(v).as_name().is_some_and(|n| !n.is_empty()));
            if valid_type && has_role {
                inspect_struct_elem(doc, dict, state, out);
                if let Some(k) = dict.get(b"K") {
                    walk_kids(doc, k, depth + 1, state, out);
                }
            }
        }
        _ => {}
    }
}

fn resolve_role(doc: &Document, role_map: Option<&Dict>, raw: &[u8]) -> Vec<u8> {
    let mut current = raw.to_vec();
    let Some(map) = role_map else {
        return current;
    };
    let mut seen: HashSet<Vec<u8>> = HashSet::new();
    for _ in 0..8 {
        if !seen.insert(current.clone()) {
            break;
        }
        let Some(next) = map.get(&current).and_then(|v| doc.resolve(v).as_name().map(<[u8]>::to_vec)) else {
            break;
        };
        current = next;
    }
    current
}

fn inspect_struct_elem(doc: &Document, dict: &Dict, state: &mut WalkState<'_>, out: &mut Vec<Issue>) {
    let Some(raw_role) = dict.get(b"S").and_then(|v| doc.resolve(v).as_name().filter(|n| !n.is_empty()).map(<[u8]>::to_vec)) else {
        return;
    };
    let role = resolve_role(doc, state.role_map, &raw_role);
    if !is_standard_role(&role) {
        if !state.unknown_role_reported {
            state.unknown_role_reported = true;
            out.push(ua_issue("7.1", "A structure element uses a non-standard role not mapped through /RoleMap"));
        }
        return;
    }
    state.struct_elems += 1;
    if role.as_slice() == b"Figure" && !state.missing_alt_reported {
        let has_alt = dict.get(b"Alt").and_then(|v| doc.resolve(v).as_string().map(|s| s.to_text())).is_some_and(|s| !s.trim().is_empty());
        let has_actual = dict.get(b"ActualText").and_then(|v| doc.resolve(v).as_string().map(|s| s.to_text())).is_some_and(|s| !s.trim().is_empty());
        if !has_alt && !has_actual {
            state.missing_alt_reported = true;
            out.push(ua_issue("7.3", "A Figure structure element has no Alt or ActualText description"));
        }
    }
    if let Some(level) = heading_level(&role) {
        if let Some(prev) = state.last_heading
            && level > prev.saturating_add(1)
            && !state.heading_skip_reported
        {
            state.heading_skip_reported = true;
            out.push(ua_issue_val("7.4", "Heading hierarchy skips a level ({})", format!("H{prev} -> H{level}")));
        }
        state.last_heading = Some(level);
    }
}

fn heading_level(role: &[u8]) -> Option<u8> {
    if role.len() == 2 && role[0] == b'H' && (b'1'..=b'6').contains(&role[1]) { Some(role[1] - b'0') } else { None }
}

fn check_page_tab_order(doc: &Document, out: &mut Vec<Issue>) {
    for (idx, page) in pdfcraft_model::pages(doc).iter().enumerate() {
        let page_dict = &page.dict;
        let has_annots = page_dict.get(b"Annots").and_then(|o| doc.resolve(o).as_array().map(|a| !a.is_empty())).unwrap_or(false);
        if !has_annots {
            continue;
        }
        let tab_s = page_dict.get(b"Tabs").and_then(|v| doc.resolve(v).as_name().map(|n| n == b"S")).unwrap_or(false);
        if !tab_s {
            let mut issue = ua_issue_val("7.18.3", "Page {} has annotations without structure tab order (/Tabs /S)", (idx + 1).to_string());
            issue.page = Some(idx);
            out.push(issue);
        }
    }
}

#[cfg(test)]
mod tests {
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

        // Unmapped non-standard role (/S /Bogus) fails both standard-role and non-empty checks.
        let mut bogus = Dict::new();
        bogus.set(b"S", Object::Name(b"Bogus".to_vec()));
        let bogus_ref = doc.add(Object::Dict(bogus));
        let mut bogus_st = Dict::new();
        bogus_st.set(b"K", Object::Array(vec![Object::Ref(bogus_ref)]));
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
}
