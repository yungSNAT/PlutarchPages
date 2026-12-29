use super::build::{escape, fresh_datasets, xml_name};
use super::merge::{Op, WRAP_CLOSE, WRAP_OPEN, qname};
use super::values::Want;
use super::write::{DatasetsWrite, rewrite};
use super::{DataPath, Document, MAX_DEPTH, MAX_NODES, ObjRef, Object, XFA_DATA_NS, XfaError};

/// Data read from a file, held as a tree so it can be written into any packet with the
/// prefix that packet uses, never as the file's own markup.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportNode {
    pub name: String,
    /// The element's namespace (`None`: none).
    pub ns: Option<String>,
    /// `(namespace, name, value)`.
    pub attrs: Vec<(Option<String>, String, String)>,
    pub text: String,
    pub children: Vec<ImportNode>,
}

/// Deepest data an import keeps.
const MAX_IMPORT_DEPTH: usize = MAX_DEPTH;

/// Most bytes of names, namespaces, attributes and text an import copies out of its file: a
/// namespace declared once is copied into every element and attribute that inherits it.
pub(crate) const MAX_IMPORT_BYTES: usize = 4 * MAX_IMPORT;

/// What an import may still copy: nodes and bytes.
struct ImportBudget {
    nodes: usize,
    bytes: usize,
}

impl ImportBudget {
    fn new() -> ImportBudget {
        ImportBudget { nodes: MAX_NODES as usize, bytes: MAX_IMPORT_BYTES }
    }

    fn take_bytes(&mut self, n: usize) -> Result<(), XfaError> {
        self.bytes = self
            .bytes
            .checked_sub(n)
            .ok_or_else(|| XfaError::TooLarge(format!("the data file expands to more than {} MB", MAX_IMPORT_BYTES >> 20)))?;
        Ok(())
    }
}

/// `n` as an [`ImportNode`], counting nodes and copied bytes against `budget`; `TooLarge` past
/// the depth or either budget.
fn import_node(n: crate::xml::Node, depth: usize, budget: &mut ImportBudget) -> Result<ImportNode, XfaError> {
    if depth > MAX_IMPORT_DEPTH {
        return Err(XfaError::TooLarge(format!("the data file nests more than {MAX_IMPORT_DEPTH} levels deep")));
    }
    budget.nodes = budget.nodes.checked_sub(1).ok_or_else(|| XfaError::TooLarge("the data file holds too many nodes".into()))?;
    let name = n.tag_name().name();
    let ns = n.tag_name().namespace();
    budget.take_bytes(name.len().saturating_add(ns.map_or(0, str::len)))?;
    let mut attrs = Vec::new();
    for a in n.attributes().filter(|a| a.name() != "xmlns" && a.namespace() != Some("http://www.w3.org/2000/xmlns/")) {
        budget.take_bytes(a.namespace().map_or(0, str::len).saturating_add(a.name().len()).saturating_add(a.value().len()))?;
        attrs.push((a.namespace().map(str::to_string), a.name().to_string(), a.value().to_string()));
    }
    let mut children = Vec::new();
    let mut text = String::new();
    for c in n.children() {
        if c.is_element() {
            children.push(import_node(c, depth + 1, budget)?);
        } else if let Some(t) = c.text() {
            budget.take_bytes(t.len())?;
            text.push_str(t);
        }
    }
    // A group's own text is layout whitespace.
    if !children.is_empty() && text.trim().is_empty() {
        text.clear();
    }
    Ok(ImportNode { name: name.to_string(), ns: ns.map(str::to_string), attrs, text, children })
}

/// `nodes` as markup for a packet whose XFA data namespace prefix is `xfa` (declared where
/// they go); other namespaces are declared on the elements and attributes that use them.
pub(super) fn serialize_nodes(nodes: &[ImportNode], xfa: &str) -> String {
    let mut out = String::new();
    for n in nodes {
        serialize_node(n, xfa, &mut out, 0);
    }
    out
}

fn serialize_node(n: &ImportNode, xfa: &str, out: &mut String, depth: usize) {
    if depth > MAX_IMPORT_DEPTH {
        return;
    }
    let mut decls: Vec<(String, String)> = Vec::new();
    let mut next_ns = 0usize;
    let mut qualify = |ns: &Option<String>, name: &str| -> String {
        match ns.as_deref() {
            None => xml_name(name),
            Some(uri) if uri == XFA_DATA_NS => format!("{xfa}:{}", xml_name(name)),
            Some("http://www.w3.org/XML/1998/namespace") => format!("xml:{}", xml_name(name)),
            Some(uri) => {
                let p = match decls.iter().find(|(_, u)| u == uri) {
                    Some((p, _)) => p.clone(),
                    None => {
                        // The data namespace's prefix is the only one taken, so the next is free.
                        if format!("n{next_ns}") == xfa {
                            next_ns += 1;
                        }
                        let p = format!("n{next_ns}");
                        next_ns += 1;
                        decls.push((p.clone(), uri.to_string()));
                        p
                    }
                };
                format!("{p}:{}", xml_name(name))
            }
        }
    };
    let tag = qualify(&n.ns, &n.name);
    let mut seen_attrs = std::collections::HashSet::new();
    let attrs: Vec<String> = n
        .attrs
        .iter()
        .take(256)
        .filter_map(|(ns, name, value)| {
            let q = qualify(ns, name);
            seen_attrs.insert(q.clone()).then(|| format!(" {q}=\"{}\"", escape(value).0))
        })
        .collect();
    out.push('<');
    out.push_str(&tag);
    for (p, uri) in &decls {
        out.push_str(&format!(" xmlns:{p}=\"{}\"", escape(uri).0));
    }
    for a in &attrs {
        out.push_str(a);
    }
    if n.text.is_empty() && n.children.is_empty() {
        out.push_str("/>");
        return;
    }
    out.push('>');
    out.push_str(&escape(&n.text).0);
    for c in &n.children {
        serialize_node(c, xfa, out, depth + 1);
    }
    out.push_str(&format!("</{tag}>"));
}

/// Largest picture written into the data (its bytes, before base64): with the 64 MB cap on
/// all packets together, several pictures still fit.
const MAX_DATA_IMAGE: usize = 8 << 20;

/// Longest data file imported.
const MAX_IMPORT: usize = 16 << 20;

/// Put a picture into the data node at `path` as Designer saves one a user chose: base64, with
/// its content type (`image/png`, …) as `xfa:contentType` (in the packet's own prefix). The
/// node is made when missing; a data group is refused rather than wiped. `reuse`: the stream
/// this edit already wrote.
pub fn write_data_image(
    doc: &mut Document,
    path: &DataPath,
    content_type: &str,
    bytes: &[u8],
    reuse: Option<ObjRef>,
) -> Result<DatasetsWrite, XfaError> {
    use base64::Engine;
    if path.is_empty() {
        return Err(XfaError::Malformed("a picture needs a data path".into()));
    }
    if bytes.len() > MAX_DATA_IMAGE {
        return Err(XfaError::TooLarge(format!("the picture is larger than {} MB", MAX_DATA_IMAGE >> 20)));
    }
    let ct: String = content_type.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '.' | '+')).take(64).collect();
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    let ensure = [Want { som: String::new(), path: path.clone(), text: String::new(), ensure: true }];
    rewrite(doc, &[Op::Values(&ensure), Op::Picture(path, &ct, &b64)], reuse)
}

/// What an import of a data file did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DataImport {
    /// Element nodes the new data holds.
    pub nodes: usize,
    pub warnings: Vec<String>,
    /// The datasets stream written.
    pub stream: Option<ObjRef>,
}

/// The data a file holds, as the children of `xfa:data`: an XDP or datasets document (Export
/// Data's output, Designer's), a bare data element, or a data document whose root is the
/// form's root data node (named `expect_root`, when the caller knows it). A bare XML root
/// with a namespace is accepted when its local name matches `expect_root`. Other namespaced
/// documents are refused unless they are recognized XFA data containers.
pub fn parse_data_file(text: &str, expect_root: Option<&str>) -> Result<Vec<ImportNode>, XfaError> {
    if text.len() > MAX_IMPORT {
        return Err(XfaError::TooLarge(format!("the data file is larger than {} MB", MAX_IMPORT >> 20)));
    }
    let text = text.trim_start_matches('\u{feff}');
    if crate::xml_nesting_depth(text) > MAX_IMPORT_DEPTH {
        return Err(XfaError::TooLarge(format!("the data file nests more than {MAX_IMPORT_DEPTH} levels deep")));
    }
    let opts = crate::xml::ParsingOptions { allow_dtd: false, nodes_limit: MAX_NODES };
    let parsed = crate::xml::Document::parse_with_options(text, opts).map_err(|e| {
        // The pinned shared parser exposes string errors. Its namespace-copy admission
        // limit is a resource refusal, not malformed XML; keep every other error distinct.
        if e == "namespace retention budget exceeded" {
            XfaError::TooLarge(format!("the data file exceeds the XML namespace retention budget: {e}"))
        } else {
            XfaError::Malformed(format!("the data file is not XML: {e}"))
        }
    })?;
    let root = parsed.root_element();
    let local = root.tag_name().name();
    let in_xfa = |n: &crate::xml::Node| n.tag_name().namespace().is_none_or(|ns| ns == XFA_DATA_NS);
    let is = |n: &crate::xml::Node, name: &str| n.is_element() && n.tag_name().name() == name && in_xfa(n);
    let data = match local {
        "xdp" if root.tag_name().namespace().is_none_or(|ns| ns == "http://ns.adobe.com/xdp/") => {
            let ds = root.children().find(|n| is(n, "datasets")).ok_or_else(|| XfaError::Malformed("the XDP holds no datasets".into()))?;
            ds.children().find(|n| is(n, "data")).ok_or_else(|| XfaError::Malformed("the datasets hold no data element".into()))?
        }
        "datasets" if in_xfa(&root) => {
            root.children().find(|n| is(n, "data")).ok_or_else(|| XfaError::Malformed("the datasets hold no data element".into()))?
        }
        "data" if in_xfa(&root) => root,
        _ => {
            if let Some(want) = expect_root {
                if local != want {
                    return Err(XfaError::Malformed(format!("the data file's root is <{local}>; this form's data root is <{want}>")));
                }
            } else if root.tag_name().namespace().is_some() {
                return Err(XfaError::Malformed(format!("<{local}> is not XFA form data")));
            }
            let node = import_node(root, 0, &mut ImportBudget::new())?;
            return Ok(vec![node]);
        }
    };
    let mut budget = ImportBudget::new();
    let mut out = Vec::new();
    for c in data.children().filter(|c| c.is_element()) {
        out.push(import_node(c, 1, &mut budget)?);
    }
    Ok(out)
}

/// Replace the form's data with what the file `text` holds (see [`parse_data_file`]), keeping
/// the rest of the datasets (data descriptions, say). `reuse`: the stream this edit already
/// wrote.
pub fn import_data(doc: &mut Document, text: &str, expect_root: Option<&str>, reuse: Option<ObjRef>) -> Result<DataImport, XfaError> {
    let nodes = parse_data_file(text, expect_root)?;
    fn count(n: &[ImportNode]) -> usize {
        n.iter().map(|c| 1 + count(&c.children)).sum()
    }
    let r = rewrite(doc, &[Op::ReplaceData(&nodes)], reuse)?;
    if !r.written {
        return Err(XfaError::Malformed(r.warnings.first().cloned().unwrap_or_else(|| "the data could not be written".into())));
    }
    Ok(DataImport { nodes: count(&nodes), warnings: r.warnings, stream: r.stream })
}

/// The datasets packet's text: from the XFA array's `datasets` item, or the whole XDP.
pub(super) fn datasets_packet(doc: &Document) -> Result<Option<String>, XfaError> {
    Ok(packet_bytes(doc, "datasets")?.and_then(|b| crate::packets::decode(&b)).map(|(t, _)| t))
}

/// The decoded bytes of the XFA array's packet `name`, or of the whole XDP. `None` when there is
/// no such stream.
pub(super) fn packet_bytes(doc: &Document, name: &str) -> Result<Option<Vec<u8>>, XfaError> {
    let Some(root) = doc.root() else { return Ok(None) };
    let catalog = doc.get(root);
    let Some(acro) = catalog.as_dict().and_then(|c| c.get(b"AcroForm")).map(|a| doc.resolve(a)) else { return Ok(None) };
    let Some(xfa) = acro.as_dict().and_then(|a| a.get(b"XFA")).map(|x| doc.resolve(x)) else { return Ok(None) };
    let bytes_of = |o: &Object| -> Result<Option<Vec<u8>>, XfaError> {
        match &*doc.resolve(o) {
            Object::Stream(s) => Ok(Some(s.decoded_within(crate::packets::MAX_XDP)?)),
            _ => Ok(None),
        }
    };
    match &*xfa {
        Object::Array(items) => match super::write::packet_index(items, name).and_then(|i| items.get(i + 1)) {
            Some(o) => bytes_of(o),
            None => Ok(None),
        },
        Object::Stream(_) => bytes_of(&xfa),
        _ => Ok(None),
    }
}

/// The data to export, as Acrobat's Export Data writes it: `xdp` false gives an XML document
/// holding the data alone (the form's root data node at the root, or the data element when
/// there are several); true gives an XDP holding the whole datasets and a reference to the
/// PDF, named `pdf_name`. A document whose packets can't be read is an error, not empty data.
pub fn export_data(doc: &Document, xdp: bool, pdf_name: &str) -> Result<String, XfaError> {
    if crate::read_packets(doc)?.is_none() {
        return Err(XfaError::NotXfa);
    }
    let packet = datasets_packet(doc)?;
    let (datasets, data) = match &packet {
        Some(text) => match datasets_markup(text) {
            Ok(Some(m)) => m,
            Ok(None) => (fresh_datasets(""), String::new()),
            Err(()) => return Err(XfaError::Malformed("the XFA data could not be read".into())),
        },
        None => (fresh_datasets(""), String::new()),
    };
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    if xdp {
        let (name, _) = escape(pdf_name);
        out.push_str("<xdp:xdp xmlns:xdp=\"http://ns.adobe.com/xdp/\">\n");
        out.push_str(&datasets);
        out.push_str(&format!("\n<pdf href=\"{name}\" xmlns=\"http://ns.adobe.com/xdp/pdf/\"/>\n</xdp:xdp>\n"));
    } else {
        out.push_str(if data.is_empty() { &datasets } else { &data });
        out.push('\n');
    }
    Ok(out)
}

/// The `xfa:datasets` element of `text` as written, and the data alone (its one child, or the
/// data element), each with the namespaces it uses declared on it. `Ok(None)`: no datasets
/// element; `Err`: the text can't be read.
fn datasets_markup(text: &str) -> Result<Option<(String, String)>, ()> {
    let opts = || crate::xml::ParsingOptions { allow_dtd: false, nodes_limit: MAX_NODES };
    if crate::xml_nesting_depth(text) > crate::MAX_XML_DEPTH {
        return Err(());
    }
    let wrapped = format!("{WRAP_OPEN}{text}{WRAP_CLOSE}");
    let (src, parsed) = match crate::xml::Document::parse_with_options(text, opts()) {
        Ok(d) => (text, d),
        Err(_) => (wrapped.as_str(), crate::xml::Document::parse_with_options(&wrapped, opts()).map_err(|_| ())?),
    };
    let Some(ds) = parsed.descendants().find(|n| n.is_element() && n.tag_name().name() == "datasets") else { return Ok(None) };
    let data = ds.children().find(|n| n.is_element() && n.tag_name().name() == "data");
    let data_alone = match data {
        Some(d) => {
            let kids: Vec<crate::xml::Node> = d.children().filter(|c| c.is_element()).collect();
            match kids.as_slice() {
                [one] => element_markup(src, *one).ok_or(())?,
                _ => element_markup(src, d).ok_or(())?,
            }
        }
        None => String::new(),
    };
    Ok(Some((element_markup(src, ds).ok_or(())?, data_alone)))
}

/// `n` as written in `src`, with the namespace declarations in scope that its start tag lacks
/// added to it, so it stands alone.
fn element_markup(src: &str, n: crate::xml::Node) -> Option<String> {
    let range = n.range();
    let text = src.get(range.clone())?;
    let own: std::collections::HashSet<Option<&str>> = n.own_namespaces().map(|(p, _)| p).collect();
    let mut decls = String::new();
    for ns in n.namespaces() {
        if !own.contains(&ns.name()) {
            let attr = match ns.name() {
                Some(p) => format!("xmlns:{p}="),
                None => "xmlns=".to_string(),
            };
            decls.push_str(&format!(" {attr}\"{}\"", escape(ns.uri()).0));
        }
    }
    if decls.is_empty() {
        return Some(text.to_string());
    }
    let name_end = qname(src, &range)?.len() + 1;
    Some(format!("{}{decls}{}", text.get(..name_end)?, text.get(name_end..)?))
}

#[cfg(test)]
mod cov_tests {
    use super::{
        ImportNode, MAX_IMPORT_DEPTH, datasets_markup, datasets_packet, element_markup, export_data, import_data, parse_data_file, serialize_node,
    };
    use crate::{MAX_XML_DEPTH, XfaError};
    use pdfcraft_cos::{Dict, Document, Object, PdfString, Stream};

    #[test]
    fn import_depth_serialize_namespaces_and_export_edges() {
        // Depth exceeded in parse_data_file.
        let deep = format!("{}x{}", "<a>".repeat(MAX_IMPORT_DEPTH + 2), "</a>".repeat(MAX_IMPORT_DEPTH + 2));
        assert!(matches!(parse_data_file(&deep, None), Err(XfaError::TooLarge(_))));

        // serialize_node depth guard, xml: namespace, and repeated custom namespace prefix.
        let n = ImportNode {
            name: "a".into(),
            ns: Some("http://example.com/ns".into()),
            attrs: vec![
                (Some("http://www.w3.org/XML/1998/namespace".into()), "lang".into(), "en".into()),
                (Some("http://example.com/ns".into()), "k".into(), "v".into()),
            ],
            text: String::new(),
            children: Vec::new(),
        };
        let mut s = String::new();
        serialize_node(&n, "xfa", &mut s, MAX_IMPORT_DEPTH + 1);
        assert!(s.is_empty());
        serialize_node(&n, "xfa", &mut s, 0);
        assert!(s.contains("xml:lang=\"en\""));
        assert!(s.contains("n0:k=\"v\""));

        // datasets_markup: depth overflow, wrapped packet fallback, multiple children, missing <xfa:data>, default xmlns, no extra decls.
        let too_deep = format!("{}{}", "<a>".repeat(MAX_XML_DEPTH + 2), "</a>".repeat(MAX_XML_DEPTH + 2));
        assert!(datasets_markup(&too_deep).is_err());
        let wrapped = datasets_markup("<xfa:datasets><xfa:data><a/><b/></xfa:data></xfa:datasets>").unwrap().unwrap();
        assert!(wrapped.1.contains("<xfa:data"));
        let no_data = datasets_markup("<xfa:datasets xmlns:xfa=\"http://www.xfa.org/schema/xfa-data/1.0/\"/>").unwrap().unwrap();
        assert!(no_data.1.is_empty());
        let doc_xml = crate::xml::Document::parse("<root xmlns=\"http://example.com/def\"><child/></root>").unwrap();
        let child = doc_xml.descendants().find(|x| x.is_element() && x.tag_name().name() == "child").unwrap();
        assert!(element_markup("<root xmlns=\"http://example.com/def\"><child/></root>", child).unwrap().contains("xmlns="));
        let plain = crate::xml::Document::parse("<a/>").unwrap();
        assert_eq!(element_markup("<a/>", plain.root_element()).as_deref(), Some("<a/>"));

        // export_data on non-XFA doc returns NotXfa; datasets_packet edge shapes (non-stream item, odd array, non-array/stream XFA).
        let mut doc = Document::new_empty();
        assert!(matches!(export_data(&doc, false, "a.pdf"), Err(XfaError::NotXfa)));
        let root = doc.root().unwrap();
        let mut af = Dict::new();
        af.set(b"XFA".to_vec(), Object::Array(vec![Object::String(PdfString::text("datasets")), Object::Int(0)]));
        doc.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(af))).unwrap();
        assert_eq!(datasets_packet(&doc).unwrap(), None);
        let mut af2 = Dict::new();
        af2.set(b"XFA".to_vec(), Object::Array(vec![Object::String(PdfString::text("datasets"))]));
        doc.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(af2))).unwrap();
        assert_eq!(datasets_packet(&doc).unwrap(), None);
        let mut af3 = Dict::new();
        af3.set(b"XFA".to_vec(), Object::Int(7));
        doc.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(af3))).unwrap();
        assert_eq!(datasets_packet(&doc).unwrap(), None);
        assert!(import_data(&mut doc, "<f><a/></f>", None, None).is_err());

        // export_data with XFA template only (no datasets packet) and with malformed datasets packet.
        let tpl_stream = doc.add(Object::Stream(Stream::flate(Dict::new(), b"<template/>")));
        let mut af4 = Dict::new();
        af4.set(b"XFA".to_vec(), Object::Array(vec![Object::String(PdfString::text("template")), Object::Ref(tpl_stream)]));
        doc.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(af4))).unwrap();
        assert!(export_data(&doc, true, "a.pdf").unwrap().contains("xfa:datasets"));
        let bad_ds = doc.add(Object::Stream(Stream::flate(Dict::new(), b"<xfa:datasets><unclosed")));
        let mut af5 = Dict::new();
        af5.set(
            b"XFA".to_vec(),
            Object::Array(vec![
                Object::String(PdfString::text("template")),
                Object::Ref(tpl_stream),
                Object::String(PdfString::text("datasets")),
                Object::Ref(bad_ds),
            ]),
        );
        doc.update_dict(root, |c| c.set(b"AcroForm".to_vec(), Object::Dict(af5))).unwrap();
        assert!(matches!(export_data(&doc, false, "a.pdf"), Err(XfaError::Malformed(_))));

        // import_node depth guard past MAX_IMPORT_DEPTH returns TooLarge.
        let xml_doc = crate::xml::Document::parse("<a/>").unwrap();
        let mut budget = super::ImportBudget::new();
        assert!(matches!(super::import_node(xml_doc.root_element(), MAX_IMPORT_DEPTH + 1, &mut budget), Err(XfaError::TooLarge(_))));
    }

    #[test]
    fn import_accepts_namespaced_root_and_rejects_wrong_xdp_namespace() {
        // Namespaced bare roots are accepted when their local name matches `expect_root` and
        // rejected otherwise; foreign-namespace `<xdp>` is treated as bare data, not XDP.
        for incoming in [
            r#"<inv:form xmlns:inv="urn:example:invoice"><inv:page1><inv:country>CA</inv:country></inv:page1></inv:form>"#,
            r#"<form xmlns="urn:example:invoice"><page1><country>CA</country></page1></form>"#,
        ] {
            let nodes = parse_data_file(incoming, Some("form")).unwrap();
            assert_eq!(nodes[0].name, "form");
            assert_eq!(nodes[0].ns.as_deref(), Some("urn:example:invoice"));
            assert_eq!(nodes[0].children[0].children[0].text, "CA");
            assert!(parse_data_file(incoming, Some("another")).is_err());
            assert!(parse_data_file(incoming, None).is_err());
        }
        let foreign_xdp = r#"<d:xdp xmlns:d="urn:example:data"><datasets><data><wrong/></data></datasets></d:xdp>"#;
        let xdp_nodes = parse_data_file(foreign_xdp, Some("xdp")).unwrap();
        assert_eq!(xdp_nodes[0].name, "xdp");
        assert_eq!(xdp_nodes[0].ns.as_deref(), Some("urn:example:data"));
        assert!(parse_data_file(foreign_xdp, Some("form")).is_err());

        let plain_xdp = "<xdp><datasets><data><form><k>v</k></form></data></datasets></xdp>";
        let plain_nodes = parse_data_file(plain_xdp, Some("form")).unwrap();
        assert_eq!(plain_nodes[0].name, "form");
        assert_eq!(plain_nodes[0].children[0].text, "v");

        // serialize_node skips the active xfa prefix when allocating custom prefixes and deduplicates sanitised attributes.
        let mut out = String::new();
        let node = ImportNode {
            name: "item".into(),
            ns: Some("urn:custom".into()),
            attrs: vec![
                (None, "a!b".into(), "first".into()),
                (None, "a?b".into(), "second".into()),
                (Some("urn:custom".into()), "k".into(), "v".into()),
            ],
            text: String::new(),
            children: Vec::new(),
        };
        serialize_node(&node, "n0", &mut out, 0);
        assert!(out.contains("xmlns:n1=\"urn:custom\""), "{out}");
        assert!(!out.contains("xmlns:n0="), "{out}");
        assert!(out.contains("a_b=\"first\"") && !out.contains("second"), "{out}");
        assert!(crate::xml::Document::parse(&out).is_ok(), "{out}");

        // Each namespace gets a prefix of its own on either side of the one the data takes.
        let mut two = String::new();
        let node = ImportNode {
            name: "item".into(),
            ns: Some("urn:a".into()),
            attrs: vec![(Some("urn:b".into()), "k".into(), "v".into()), (Some("urn:c".into()), "k".into(), "w".into())],
            text: String::new(),
            children: Vec::new(),
        };
        serialize_node(&node, "n1", &mut two, 0);
        assert_eq!(two, r#"<n0:item xmlns:n0="urn:a" xmlns:n2="urn:b" xmlns:n3="urn:c" n2:k="v" n3:k="w"/>"#);

        // element_markup inspects declared namespaces structurally rather than by substring search.
        let xml = r#"<root xmlns="urn:outer" xmlns:p="urn:p"><child data-xmlns="1" xmlns = "urn:inner"><leaf data-xmlns="x"/></child></root>"#;
        let doc = crate::xml::Document::parse(xml).unwrap();
        let child = doc.root_element().children().find(|c| c.is_element()).unwrap();
        let child_markup = element_markup(xml, child).unwrap();
        assert!(!child_markup.contains("xmlns=\"urn:outer\"") && child_markup.contains("xmlns = \"urn:inner\""), "{child_markup}");
        assert!(child_markup.contains("xmlns:p=\"urn:p\""), "{child_markup}");
        assert!(crate::xml::Document::parse(&child_markup).is_ok(), "{child_markup}");
        let leaf = child.children().find(|c| c.is_element()).unwrap();
        let leaf_markup = element_markup(xml, leaf).unwrap();
        assert!(leaf_markup.contains("xmlns=\"urn:inner\"") && leaf_markup.contains("xmlns:p=\"urn:p\""), "{leaf_markup}");
        assert!(crate::xml::Document::parse(&leaf_markup).is_ok(), "{leaf_markup}");
    }
}
