//! PDF/UA-1 (ISO 14289-1:2014) and PDF/UA-2 (ISO 14289-2:2024) structure preflight verification.
//!
//! Checks the object-graph accessibility requirements that can be decided statically:
//! - PDF 2.0 or later file version (PDF/UA-2);
//! - XMP metadata identifying `pdfuaid:part` (`1` or `2`), the 2024 revision for PDF/UA-2 and a non-empty document title
//!   (XMP `dc:title` is mandatory in PDF/UA-2);
//! - `/MarkInfo << /Marked true >>`, `/ViewerPreferences << /DisplayDocTitle true >>`,
//!   and catalog `/Lang`;
//! - `/NeedsRendering true` forbidden in PDF/UA-2;
//! - `/StructTreeRoot` with valid structure children, plus the PDF 2.0 standard structure
//!   namespace (`http://iso.org/pdf2/ssn`) and single `/Document` root element in PDF/UA-2;
//! - `/Figure` structure elements carrying non-empty `/Alt` or `/ActualText`;
//! - Heading hierarchy (`H1`..`H6` in PDF/UA-1, `H1`..`Hn` in PDF/UA-2) without skipped levels;
//! - Pages with annotations using structure tab order (`/Tabs /S`).

use std::collections::HashSet;

use pdfcraft_cos::{Dict, Document, ObjRef, Object};

use crate::{Issue, catalog, metadata, xmp};

/// Maximum structure elements visited during a PDF/UA tree walk so cyclic or pathological
/// structure trees remain bounded.
const MAX_STRUCT_NODES: usize = 65_536;
const MAX_STRUCT_DEPTH: usize = 128;
const MAX_ROLE_MAP_HOPS: usize = 8;

/// Standard structure namespace URIs defined by ISO 32000-2 §14.7.4.2.
const PDF17_SSN: &str = "http://iso.org/pdf/ssn";
const PDF2_SSN: &str = "http://iso.org/pdf2/ssn";

#[derive(Clone, Copy, PartialEq, Eq)]
enum UaPart {
    Ua1,
    Ua2,
}

impl UaPart {
    fn number(self) -> u8 {
        match self {
            Self::Ua1 => 1,
            Self::Ua2 => 2,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Ua1 => "PDF/UA-1",
            Self::Ua2 => "PDF/UA-2",
        }
    }

    fn select(self, ua1: &'static str, ua2: &'static str) -> &'static str {
        match self {
            Self::Ua1 => ua1,
            Self::Ua2 => ua2,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StandardNs {
    Pdf17,
    Pdf2,
}

/// Verifies a document against the object-graph clauses of ISO 14289-1:2014 (PDF/UA-1).
#[must_use]
pub fn verify_ua1(doc: &Document) -> Vec<Issue> {
    verify_ua(doc, UaPart::Ua1)
}

/// Verifies a document against the object-graph clauses of ISO 14289-2:2024 (PDF/UA-2).
#[must_use]
pub fn verify_ua2(doc: &Document) -> Vec<Issue> {
    verify_ua(doc, UaPart::Ua2)
}

fn verify_ua(doc: &Document, part: UaPart) -> Vec<Issue> {
    let mut out = Vec::new();
    let cat = catalog(doc);

    if part == UaPart::Ua2 && !is_pdf_2_or_later(doc, &cat) {
        out.push(ua_issue("5", "PDF/UA-2 requires PDF 2.0 or later"));
    }
    check_xmp(doc, part, &mut out);
    check_catalog(doc, &cat, part, &mut out);
    check_struct_tree(doc, &cat, part, &mut out);
    check_page_tab_order(doc, part, &mut out);

    out
}

fn ua_issue(clause: &'static str, pattern: &'static str) -> Issue {
    Issue { clause, message: pattern.to_owned(), pattern, value: None, values: Vec::new(), page: None, object: None, fixable: false }
}

fn ua_issue_val(clause: &'static str, pattern: &'static str, value: String) -> Issue {
    let message = crate::fill(pattern, Some(&value), &[]);
    Issue { clause, message, pattern, value: Some(value), values: Vec::new(), page: None, object: None, fixable: false }
}

fn parse_ascii_uint<T: std::str::FromStr>(raw: &str) -> Option<T> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse::<T>().ok()
}

fn parse_pdf_version(raw: &str) -> Option<(u8, u8)> {
    let (major, minor) = raw.trim().split_once('.')?;
    Some((parse_ascii_uint(major)?, parse_ascii_uint(minor)?))
}

fn is_pdf_2_or_later(doc: &Document, cat: &Dict) -> bool {
    let header = parse_pdf_version(doc.version());
    let catalog_ver =
        cat.get(b"Version").and_then(|v| doc.resolve(v).as_name().and_then(|n| std::str::from_utf8(n).ok()).and_then(parse_pdf_version));
    [header, catalog_ver].into_iter().flatten().max().is_some_and(|v| v >= (2, 0))
}

fn dict_text(doc: &Document, dict: &Dict, key: &[u8]) -> Option<String> {
    dict.get(key).and_then(|v| doc.resolve(v).as_string().map(|s| s.to_text()))
}

fn has_nonempty_text(doc: &Document, dict: &Dict, key: &[u8]) -> bool {
    dict_text(doc, dict, key).is_some_and(|s| !s.trim().is_empty())
}

fn dict_bool_true(doc: &Document, dict: &Dict, key: &[u8]) -> bool {
    dict.get(key).is_some_and(|v| matches!(&*doc.resolve(v), Object::Bool(true)))
}

fn is_valid_struct_type(doc: &Document, dict: &Dict) -> bool {
    dict.get(b"Type").is_none_or(|v| doc.resolve(v).as_name() == Some(b"StructElem"))
}

fn has_info_title(doc: &Document) -> bool {
    doc.trailer().get(b"Info").and_then(|o| doc.resolve(o).as_dict().cloned()).is_some_and(|d| has_nonempty_text(doc, &d, b"Title"))
}

fn check_xmp(doc: &Document, part: UaPart, out: &mut Vec<Issue>) {
    let Some(x) = metadata(doc) else {
        out.push(ua_issue(part.select("7.1", "8.10.1"), "The document has no XMP metadata"));
        return;
    };
    let declared = xmp::identifier(&x, xmp::PDFUA_ID, "part").and_then(|p| p.parse::<u8>().ok());
    if declared != Some(part.number()) {
        out.push(ua_issue_val(part.select("7.1", "5"), "The metadata doesn't identify the file as {}", part.label().to_owned()));
    }
    match part {
        UaPart::Ua1 => {
            let has_xmp_title = xmp::value(&x, "dc:title").is_some_and(|t| !t.trim().is_empty());
            if !has_xmp_title && !has_info_title(doc) {
                out.push(ua_issue("7.1", "The PDF/UA document has no title"));
            }
        }
        UaPart::Ua2 => {
            if xmp::identifier(&x, xmp::PDFUA_ID, "rev").as_deref() != Some("2024") {
                out.push(ua_issue("5", "The PDF/UA-2 metadata must identify pdfuaid:rev as 2024"));
            }
            if xmp::title_x_default(&x).is_none_or(|t| t.is_empty()) {
                out.push(ua_issue("8.10.2", "The PDF/UA-2 document has no XMP dc:title"));
            }
        }
    }
}

fn check_catalog(doc: &Document, cat: &Dict, part: UaPart, out: &mut Vec<Issue>) {
    let marked = cat.get(b"MarkInfo").and_then(|o| doc.resolve(o).as_dict().cloned()).is_some_and(|d| dict_bool_true(doc, &d, b"Marked"));
    if !marked {
        out.push(ua_issue(part.select("7.1", "8.2.1"), "The document is not marked as tagged (/MarkInfo /Marked true)"));
    }

    let display_title =
        cat.get(b"ViewerPreferences").and_then(|o| doc.resolve(o).as_dict().cloned()).is_some_and(|d| dict_bool_true(doc, &d, b"DisplayDocTitle"));
    if !display_title {
        out.push(ua_issue(part.select("7.1", "8.10.3"), "ViewerPreferences does not enable DisplayDocTitle"));
    }

    if !has_nonempty_text(doc, cat, b"Lang") {
        out.push(ua_issue(part.select("7.2", "8.8"), "The document catalog has no natural language (/Lang)"));
    }

    if part == UaPart::Ua2 && dict_bool_true(doc, cat, b"NeedsRendering") {
        out.push(ua_issue("8.1", "Dynamic XFA rendering (/NeedsRendering true) is forbidden in PDF/UA-2"));
    }
}

struct WalkState<'a> {
    part: UaPart,
    /// Check PDF/UA-2 element references until the first unregistered namespace is reported.
    namespaces: Option<HashSet<ObjRef>>,
    visited: HashSet<ObjRef>,
    nodes: usize,
    struct_elems: usize,
    last_heading: Option<u16>,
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

/// Roles defined in the PDF 1.7 standard namespace that ISO 32000-2 removed from `http://iso.org/pdf2/ssn`.
const PDF17_ONLY_ROLES: &[&[u8]] = &[b"Art", b"BlockQuote", b"TOC", b"TOCI", b"Index", b"Private", b"Note"];

/// Standard structure roles introduced by ISO 32000-2 in `http://iso.org/pdf2/ssn`.
const PDF2_ONLY_ROLES: &[&[u8]] = &[b"DocumentFragment", b"Aside", b"Title", b"FENote", b"Sub", b"Em", b"Strong", b"Artifact"];

fn is_standard_role(role: &[u8]) -> bool {
    STANDARD_ROLES.contains(&role)
}

fn is_pdf2_standard_role(role: &[u8]) -> bool {
    (STANDARD_ROLES.contains(&role) && !PDF17_ONLY_ROLES.contains(&role)) || PDF2_ONLY_ROLES.contains(&role) || heading_level(role).is_some()
}

fn declared_namespaces(doc: &Document, root: &Dict) -> HashSet<ObjRef> {
    let array = root.get(b"Namespaces").map(|o| doc.resolve(o));
    array.as_deref().and_then(Object::as_array).into_iter().flatten().filter_map(Object::as_ref).collect()
}

fn is_pdf2_document_elem(doc: &Document, dict: &Dict, role_map: Option<&Dict>) -> bool {
    is_valid_struct_type(doc, dict)
        && dict.get(b"S").and_then(|v| doc.resolve(v).as_name().map(<[u8]>::to_vec)).is_some_and(|raw| {
            resolve_ua2_role(doc, dict, &raw, role_map).is_some_and(|(role, ns)| role.as_slice() == b"Document" && ns == StandardNs::Pdf2)
        })
}

fn has_pdf2_document_root(doc: &Document, kids: &Object, role_map: Option<&Dict>) -> bool {
    match &*doc.resolve(kids) {
        Object::Dict(d) => is_pdf2_document_elem(doc, d, role_map),
        Object::Array(arr) => match arr.as_slice() {
            [only] => doc.resolve(only).as_dict().is_some_and(|d| is_pdf2_document_elem(doc, d, role_map)),
            _ => false,
        },
        _ => false,
    }
}

fn check_struct_tree(doc: &Document, cat: &Dict, part: UaPart, out: &mut Vec<Issue>) {
    let struct_clause = part.select("7.1", "8.2.1");
    let root = cat.get(b"StructTreeRoot").map(|o| doc.resolve(o));
    let Some(root_dict) = root.as_deref().and_then(Object::as_dict) else {
        out.push(ua_issue(struct_clause, "The document has no structure tree (/StructTreeRoot)"));
        return;
    };
    let namespaces = (part == UaPart::Ua2).then(|| declared_namespaces(doc, root_dict));
    if namespaces.as_ref().is_some_and(HashSet::is_empty) {
        out.push(ua_issue("8.2.2", "The structure tree has no registered namespaces in /Namespaces"));
    }
    let Some(kids) = root_dict.get(b"K") else {
        out.push(ua_issue(struct_clause, "The structure tree (/StructTreeRoot) has no children"));
        return;
    };
    let role_map_obj = root_dict.get(b"RoleMap").map(|o| doc.resolve(o));
    let role_map = role_map_obj.as_deref().and_then(Object::as_dict);
    if part == UaPart::Ua2 && !has_pdf2_document_root(doc, kids, role_map) {
        out.push(ua_issue("8.2.5.2", "The structure tree root must contain a single Document element in the PDF 2.0 namespace"));
    }
    let mut state = WalkState {
        part,
        namespaces,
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
        out.push(ua_issue(struct_clause, "The structure tree (/StructTreeRoot) has no children"));
    }
}

fn walk_kids(doc: &Document, obj: &Object, depth: usize, state: &mut WalkState<'_>, out: &mut Vec<Issue>) {
    if depth >= MAX_STRUCT_DEPTH || state.nodes >= MAX_STRUCT_NODES {
        state.truncated_reported = true;
        out.push(ua_issue(state.part.select("7.1", "8.2.1"), "The structure tree exceeds the preflight traversal limit"));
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
            let valid_type = is_valid_struct_type(doc, dict);
            let raw_role = dict.get(b"S").and_then(|v| doc.resolve(v).as_name().filter(|n| !n.is_empty()).map(<[u8]>::to_vec));
            if valid_type && let Some(raw_role) = raw_role {
                inspect_struct_elem(doc, dict, &raw_role, state, out);
                if let Some(k) = dict.get(b"K") {
                    walk_kids(doc, k, depth + 1, state, out);
                }
            }
        }
        _ => {}
    }
}

fn resolve_role(doc: &Document, role_map: Option<&Dict>, raw: &[u8], hops: usize) -> Vec<u8> {
    let mut current = raw.to_vec();
    let Some(map) = role_map else {
        return current;
    };
    let mut seen: HashSet<Vec<u8>> = HashSet::new();
    for _ in 0..hops {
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

fn resolve_pdf17_role(doc: &Document, role_map: Option<&Dict>, raw_role: &[u8], hops: usize) -> Option<Vec<u8>> {
    let role = resolve_role(doc, role_map, raw_role, hops);
    is_standard_role(&role).then_some(role)
}

fn resolve_in_ns(doc: &Document, ns_obj: &Object, raw_role: &[u8], role_map: Option<&Dict>) -> Option<(Vec<u8>, StandardNs)> {
    let mut current_ns = doc.resolve(ns_obj);
    let mut current_role = raw_role.to_vec();
    let mut seen: HashSet<(String, Vec<u8>)> = HashSet::new();
    let mut remaining = MAX_ROLE_MAP_HOPS;
    loop {
        let ns_dict = current_ns.as_dict()?;
        let uri = dict_text(doc, ns_dict, b"NS")?;
        if uri == PDF2_SSN {
            return is_pdf2_standard_role(&current_role).then_some((current_role, StandardNs::Pdf2));
        }
        if uri == PDF17_SSN {
            return resolve_pdf17_role(doc, role_map, &current_role, remaining).map(|r| (r, StandardNs::Pdf17));
        }
        // Only a mapping consumes a hop. Its final standard namespace is still readable.
        remaining = remaining.checked_sub(1)?;
        if !seen.insert((uri, current_role.clone())) {
            return None;
        }
        let map = ns_dict.get(b"RoleMapNS").map(|o| doc.resolve(o))?;
        let target = map.as_dict()?.get(&current_role)?;
        match &*doc.resolve(target) {
            Object::Name(name) => return resolve_pdf17_role(doc, role_map, name, remaining).map(|r| (r, StandardNs::Pdf17)),
            Object::Array(arr) => {
                let [role_obj, next_ns] = arr.as_slice() else { return None };
                current_role = doc.resolve(role_obj).as_name()?.to_vec();
                current_ns = doc.resolve(next_ns);
            }
            _ => return None,
        }
    }
}

fn resolve_ua2_role(doc: &Document, dict: &Dict, raw_role: &[u8], role_map: Option<&Dict>) -> Option<(Vec<u8>, StandardNs)> {
    let Some(ns_obj) = dict.get(b"NS") else {
        return resolve_pdf17_role(doc, role_map, raw_role, MAX_ROLE_MAP_HOPS).map(|r| (r, StandardNs::Pdf17));
    };
    resolve_in_ns(doc, ns_obj, raw_role, role_map)
}

fn inspect_struct_elem(doc: &Document, dict: &Dict, raw_role: &[u8], state: &mut WalkState<'_>, out: &mut Vec<Issue>) {
    // ISO 32000-2 Tables 354 and 355 require the element's own NS reference in Namespaces.
    if let (Some(ids), Some(ns)) = (&state.namespaces, dict.get(b"NS"))
        && ns.as_ref().is_none_or(|id| !ids.contains(&id))
    {
        out.push(ua_issue("8.2.2", "A structure element references a namespace missing from /Namespaces"));
        state.namespaces = None;
    }
    let resolved = match state.part {
        UaPart::Ua1 => resolve_pdf17_role(doc, state.role_map, raw_role, MAX_ROLE_MAP_HOPS),
        UaPart::Ua2 => resolve_ua2_role(doc, dict, raw_role, state.role_map).map(|(role, _)| role),
    };
    let Some(role) = resolved else {
        if !state.unknown_role_reported {
            state.unknown_role_reported = true;
            let pattern = state.part.select(
                "A structure element uses a non-standard role not mapped through /RoleMap",
                "A structure element uses a non-standard role not mapped to a standard namespace via /RoleMap or /RoleMapNS",
            );
            out.push(ua_issue(state.part.select("7.1", "8.2.2"), pattern));
        }
        return;
    };
    state.struct_elems += 1;
    if role.as_slice() == b"Figure" && !state.missing_alt_reported {
        let has_alt = has_nonempty_text(doc, dict, b"Alt");
        let has_actual = has_nonempty_text(doc, dict, b"ActualText");
        if !has_alt && !has_actual {
            state.missing_alt_reported = true;
            out.push(ua_issue(state.part.select("7.3", "8.2.5.28"), "A Figure structure element has no Alt or ActualText description"));
        }
    }
    if let Some(level) = heading_level(&role) {
        if let Some(prev) = state.last_heading
            && level > prev.saturating_add(1)
            && !state.heading_skip_reported
        {
            state.heading_skip_reported = true;
            out.push(ua_issue_val(state.part.select("7.4", "8.2.5.12"), "Heading hierarchy skips a level ({})", format!("H{prev} -> H{level}")));
        }
        state.last_heading = Some(level);
    }
}

fn heading_level(role: &[u8]) -> Option<u16> {
    let digits = role.strip_prefix(b"H")?;
    if digits.first() == Some(&b'0') {
        return None;
    }
    std::str::from_utf8(digits).ok().and_then(parse_ascii_uint)
}

fn check_page_tab_order(doc: &Document, part: UaPart, out: &mut Vec<Issue>) {
    for (idx, page) in pdfcraft_model::pages(doc).iter().enumerate() {
        let page_dict = &page.dict;
        let has_annots = page_dict.get(b"Annots").and_then(|o| doc.resolve(o).as_array().map(|a| !a.is_empty())).unwrap_or(false);
        if !has_annots {
            continue;
        }
        let tab_s = page_dict.get(b"Tabs").and_then(|v| doc.resolve(v).as_name().map(|n| n == b"S")).unwrap_or(false);
        if !tab_s {
            let mut issue = ua_issue_val(
                part.select("7.18.3", "8.9.2.1"),
                "Page {} has annotations without structure tab order (/Tabs /S)",
                (idx + 1).to_string(),
            );
            issue.page = Some(idx);
            out.push(issue);
        }
    }
}

#[cfg(test)]
#[path = "ua_tests.rs"]
mod tests;
