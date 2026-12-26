//! Lightweight namespace-aware XML DOM with source byte ranges, backed by `craft_xml`.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
const XMLNS_NS: &str = "http://www.w3.org/2000/xmlns/";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct NodeId(pub(crate) usize);

#[derive(Clone, Debug)]
pub(crate) struct ParsingOptions {
    pub(crate) allow_dtd: bool,
    pub(crate) nodes_limit: u32,
}

impl Default for ParsingOptions {
    fn default() -> Self {
        Self { allow_dtd: false, nodes_limit: u32::MAX }
    }
}

#[derive(Clone, Debug)]
struct AttrData {
    ns: Option<Arc<str>>,
    name: String,
    value: String,
}

/// One element's directly declared `(prefix, uri)` bindings linked to the nearest ancestor frame.
#[derive(Clone, Debug)]
struct NsFrame {
    parent: Option<usize>,
    declared: Vec<(Arc<str>, Arc<str>)>,
}

struct OpenElement {
    id: usize,
    scope_mark: usize,
    ns_frame: Option<usize>,
}

#[derive(Clone, Debug)]
enum NodeKind {
    Element {
        /// Shared by every element with the same one (`intern`): merging prototypes reads the
        /// name of each child, and one copy stays in cache where a copy each did not.
        ns: Option<Arc<str>>,
        name: Arc<str>,
        attrs: Vec<AttrData>,
        /// Nearest `Document::ns_frames` entry holding in-scope `xmlns` declarations.
        ns_frame: Option<usize>,
        /// Whether `ns_frame` holds declarations written directly on this element.
        own_ns: bool,
        range: Range<usize>,
    },
    Text(String),
}

#[derive(Clone, Debug)]
struct NodeData {
    kind: NodeKind,
    children: Vec<usize>,
}

pub(crate) struct Document {
    nodes: Vec<NodeData>,
    ns_frames: Vec<NsFrame>,
    root: usize,
}

#[derive(Clone, Copy)]
pub(crate) struct Node<'a> {
    doc: &'a Document,
    id: usize,
}

impl PartialEq for Node<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && std::ptr::eq(self.doc, other.doc)
    }
}

impl Eq for Node<'_> {}

#[derive(Clone, Copy)]
pub(crate) struct ExpandedName<'a> {
    ns: Option<&'a str>,
    name: &'a str,
}

impl<'a> ExpandedName<'a> {
    pub(crate) fn name(&self) -> &'a str {
        self.name
    }

    pub(crate) fn namespace(&self) -> Option<&'a str> {
        self.ns
    }
}

pub(crate) trait AttributeKey {
    fn matches(&self, ns: Option<&str>, name: &str) -> bool;
}

impl AttributeKey for &str {
    fn matches(&self, ns: Option<&str>, name: &str) -> bool {
        ns.is_none() && name == *self
    }
}

impl AttributeKey for (&str, &str) {
    fn matches(&self, ns: Option<&str>, name: &str) -> bool {
        ns == Some(self.0) && name == self.1
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Attribute<'a> {
    attr: &'a AttrData,
}

impl<'a> Attribute<'a> {
    pub(crate) fn name(&self) -> &'a str {
        &self.attr.name
    }

    pub(crate) fn namespace(&self) -> Option<&'a str> {
        self.attr.ns.as_deref()
    }

    pub(crate) fn value(&self) -> &'a str {
        &self.attr.value
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Namespace<'a> {
    prefix: &'a str,
    uri: &'a str,
}

impl<'a> Namespace<'a> {
    pub(crate) fn name(&self) -> Option<&'a str> {
        (!self.prefix.is_empty()).then_some(self.prefix)
    }

    pub(crate) fn uri(&self) -> &'a str {
        self.uri
    }
}

fn split_qname(qname: &str) -> (&str, &str) {
    match qname.split_once(':') {
        Some((p, l)) => (p, l),
        None => ("", qname),
    }
}

/// The one shared copy of `s` in `names`.
fn intern(names: &mut HashSet<Arc<str>>, s: &str) -> Arc<str> {
    if let Some(shared) = names.get(s) {
        return shared.clone();
    }
    let shared: Arc<str> = Arc::from(s);
    names.insert(shared.clone());
    shared
}

fn resolve_ns(active: &HashMap<Arc<str>, Vec<Arc<str>>>, prefix: &str, is_attr: bool) -> Result<Option<Arc<str>>, String> {
    if prefix == "xml" {
        return Ok(Some(Arc::from(XML_NS)));
    }
    if prefix == "xmlns" {
        return Ok(Some(Arc::from(XMLNS_NS)));
    }
    if prefix.is_empty() {
        if is_attr {
            return Ok(None);
        }
        return Ok(active.get("").and_then(|s| s.last()).filter(|u| !u.is_empty()).cloned());
    }
    match active.get(prefix).and_then(|s| s.last()) {
        Some(u) if !u.is_empty() => Ok(Some(Arc::clone(u))),
        _ => Err(format!("undeclared namespace prefix: {prefix}")),
    }
}

impl Document {
    #[cfg(test)]
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        Self::parse_with_options(text, ParsingOptions::default())
    }

    pub(crate) fn parse_with_options(text: &str, options: ParsingOptions) -> Result<Self, String> {
        let default_attrs = craft_xml::Options::default().limits.max_attrs_total;
        Self::parse_with_limits(text, options, default_attrs)
    }

    fn parse_with_limits(text: &str, options: ParsingOptions, max_attrs_total: usize) -> Result<Self, String> {
        let mut opts = craft_xml::Options {
            strict: true,
            doctype: if options.allow_dtd { craft_xml::Doctype::Ignore } else { craft_xml::Doctype::Reject },
            ..Default::default()
        };
        opts.limits.max_nodes = options.nodes_limit as usize;
        opts.limits.max_depth = crate::MAX_XML_DEPTH;
        opts.limits.max_attrs_total = max_attrs_total;

        let mut events = opts.events(text.as_bytes());
        let mut nodes: Vec<NodeData> = Vec::new();
        let mut ns_frames: Vec<NsFrame> = Vec::new();
        let mut open: Vec<OpenElement> = Vec::new();
        let mut active_ns: HashMap<Arc<str>, Vec<Arc<str>>> = HashMap::new();
        let mut scope_keys: Vec<Arc<str>> = Vec::new();
        let mut root: Option<usize> = None;
        let mut names: HashSet<Arc<str>> = HashSet::new();
        let mut total_attrs = 0usize;

        while let Some(ev) = events.next().map_err(|e| e.to_string())? {
            let span = events.span();
            match ev {
                craft_xml::Event::Start { name, attrs } => {
                    if nodes.len() >= options.nodes_limit as usize {
                        return Err("nodes limit reached".to_string());
                    }
                    total_attrs = total_attrs.saturating_add(attrs.len());
                    if total_attrs > max_attrs_total {
                        return Err("attributes limit reached".to_string());
                    }
                    let scope_mark = scope_keys.len();
                    let mut declared: Vec<(Arc<str>, Arc<str>)> = Vec::new();
                    for (k, v) in &attrs {
                        let prefix = if k == "xmlns" { Some("") } else { k.strip_prefix("xmlns:") };
                        if let Some(p) = prefix {
                            let p_arc = intern(&mut names, p);
                            let u_arc = intern(&mut names, v);
                            active_ns.entry(Arc::clone(&p_arc)).or_default().push(Arc::clone(&u_arc));
                            scope_keys.push(Arc::clone(&p_arc));
                            declared.push((p_arc, u_arc));
                        }
                    }
                    let (el_prefix, el_local) = split_qname(&name);
                    let el_ns = resolve_ns(&active_ns, el_prefix, false)?;
                    let mut el_attrs = Vec::new();
                    for (k, v) in attrs {
                        if k == "xmlns" || k.starts_with("xmlns:") {
                            continue;
                        }
                        let (ap, al) = split_qname(&k);
                        let ans = resolve_ns(&active_ns, ap, true)?;
                        el_attrs.push(AttrData { ns: ans, name: al.to_string(), value: v });
                    }
                    let parent_frame = open.last().and_then(|e| e.ns_frame);
                    let own_ns = !declared.is_empty();
                    let ns_frame = if own_ns {
                        let idx = ns_frames.len();
                        ns_frames.push(NsFrame { parent: parent_frame, declared });
                        Some(idx)
                    } else {
                        parent_frame
                    };
                    let id = nodes.len();
                    nodes.push(NodeData {
                        kind: NodeKind::Element {
                            ns: el_ns,
                            name: intern(&mut names, el_local),
                            attrs: el_attrs,
                            ns_frame,
                            own_ns,
                            range: span.start..span.end,
                        },
                        children: Vec::new(),
                    });
                    if let Some(parent) = open.last() {
                        nodes[parent.id].children.push(id);
                    } else if root.is_none() {
                        root = Some(id);
                    }
                    open.push(OpenElement { id, scope_mark, ns_frame });
                }
                craft_xml::Event::End { .. } => {
                    if let Some(closed) = open.pop() {
                        if let NodeKind::Element { range, .. } = &mut nodes[closed.id].kind {
                            range.end = span.end;
                        }
                        for key in scope_keys.drain(closed.scope_mark..) {
                            let _ = active_ns.get_mut(&key).and_then(Vec::pop);
                        }
                    }
                }
                craft_xml::Event::Text(t) | craft_xml::Event::CData(t) => {
                    if let Some(parent) = open.last() {
                        if let Some(&last_child) = nodes[parent.id].children.last()
                            && let NodeKind::Text(existing) = &mut nodes[last_child].kind
                        {
                            existing.push_str(&t);
                            continue;
                        }
                        if nodes.len() >= options.nodes_limit as usize {
                            return Err("nodes limit reached".to_string());
                        }
                        let id = nodes.len();
                        nodes.push(NodeData { kind: NodeKind::Text(t), children: Vec::new() });
                        nodes[parent.id].children.push(id);
                    }
                }
                craft_xml::Event::Pi { .. } | craft_xml::Event::Comment(_) => {}
            }
        }

        let Some(root) = root else {
            return Err("empty XML document".to_string());
        };
        Ok(Self { nodes, ns_frames, root })
    }

    pub(crate) fn root_element(&self) -> Node<'_> {
        Node { doc: self, id: self.root }
    }

    pub(crate) fn get_node(&self, id: NodeId) -> Option<Node<'_>> {
        (id.0 < self.nodes.len()).then_some(Node { doc: self, id: id.0 })
    }

    pub(crate) fn descendants(&self) -> Descendants<'_> {
        Descendants { doc: self, stack: vec![self.root] }
    }
}

pub(crate) struct Descendants<'a> {
    doc: &'a Document,
    stack: Vec<usize>,
}

impl<'a> Iterator for Descendants<'a> {
    type Item = Node<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let id = self.stack.pop()?;
        let children = &self.doc.nodes[id].children;
        for &c in children.iter().rev() {
            self.stack.push(c);
        }
        Some(Node { doc: self.doc, id })
    }
}

impl<'a> Node<'a> {
    pub(crate) fn id(&self) -> NodeId {
        NodeId(self.id)
    }

    pub(crate) fn document(&self) -> &'a Document {
        self.doc
    }

    pub(crate) fn is_element(&self) -> bool {
        matches!(self.doc.nodes[self.id].kind, NodeKind::Element { .. })
    }

    pub(crate) fn is_text(&self) -> bool {
        matches!(self.doc.nodes[self.id].kind, NodeKind::Text(_))
    }

    pub(crate) fn tag_name(&self) -> ExpandedName<'a> {
        match &self.doc.nodes[self.id].kind {
            NodeKind::Element { ns, name, .. } => ExpandedName { ns: ns.as_deref(), name },
            NodeKind::Text(_) => ExpandedName { ns: None, name: "" },
        }
    }

    pub(crate) fn attribute<K: AttributeKey>(&self, key: K) -> Option<&'a str> {
        match &self.doc.nodes[self.id].kind {
            NodeKind::Element { attrs, .. } => attrs.iter().find(|a| key.matches(a.ns.as_deref(), &a.name)).map(|a| a.value.as_str()),
            NodeKind::Text(_) => None,
        }
    }

    pub(crate) fn attributes(&self) -> impl ExactSizeIterator<Item = Attribute<'a>> + use<'a> {
        let attrs = match &self.doc.nodes[self.id].kind {
            NodeKind::Element { attrs, .. } => attrs.as_slice(),
            NodeKind::Text(_) => &[],
        };
        attrs.iter().map(|attr| Attribute { attr })
    }

    /// Namespace bindings declared directly on this element (not merely inherited).
    pub(crate) fn own_namespaces(&self) -> impl Iterator<Item = (Option<&'a str>, &'a str)> + use<'a> {
        let declared = match &self.doc.nodes[self.id].kind {
            NodeKind::Element { ns_frame: Some(idx), own_ns: true, .. } => self.doc.ns_frames[*idx].declared.as_slice(),
            _ => &[],
        };
        declared.iter().map(|(p, u)| ((!p.is_empty()).then_some(p.as_ref()), u.as_ref()))
    }

    pub(crate) fn namespaces(&self) -> impl ExactSizeIterator<Item = Namespace<'a>> + use<'a> {
        let mut frame_idx = match &self.doc.nodes[self.id].kind {
            NodeKind::Element { ns_frame, .. } => *ns_frame,
            NodeKind::Text(_) => None,
        };
        let mut out: Vec<Namespace<'a>> = Vec::new();
        let mut seen: HashSet<&'a str> = HashSet::new();
        while let Some(idx) = frame_idx {
            let frame = &self.doc.ns_frames[idx];
            for (p, u) in frame.declared.iter().rev() {
                if seen.insert(p.as_ref()) && !u.is_empty() {
                    out.push(Namespace { prefix: p, uri: u });
                }
            }
            frame_idx = frame.parent;
        }
        out.into_iter()
    }

    pub(crate) fn lookup_prefix(&self, uri: &str) -> Option<&'a str> {
        if uri == XML_NS {
            return Some("xml");
        }
        let mut frame_idx = match &self.doc.nodes[self.id].kind {
            NodeKind::Element { ns_frame, .. } => *ns_frame,
            NodeKind::Text(_) => None,
        };
        let mut seen: HashSet<&'a str> = HashSet::new();
        while let Some(idx) = frame_idx {
            let frame = &self.doc.ns_frames[idx];
            for (p, u) in frame.declared.iter().rev() {
                if seen.insert(p.as_ref()) && !u.is_empty() && u.as_ref() == uri {
                    return Some(p.as_ref());
                }
            }
            frame_idx = frame.parent;
        }
        None
    }

    pub(crate) fn lookup_namespace_uri(&self, prefix: Option<&str>) -> Option<&'a str> {
        if prefix == Some("xml") {
            return Some(XML_NS);
        }
        if prefix == Some("xmlns") {
            return Some(XMLNS_NS);
        }
        let target = prefix.unwrap_or("");
        let mut frame_idx = match &self.doc.nodes[self.id].kind {
            NodeKind::Element { ns_frame, .. } => *ns_frame,
            NodeKind::Text(_) => None,
        };
        while let Some(idx) = frame_idx {
            let frame = &self.doc.ns_frames[idx];
            for (p, u) in frame.declared.iter().rev() {
                if p.as_ref() == target {
                    return (!u.is_empty()).then_some(u.as_ref());
                }
            }
            frame_idx = frame.parent;
        }
        None
    }

    pub(crate) fn children(&self) -> impl Iterator<Item = Node<'a>> + use<'a> {
        let doc = self.doc;
        doc.nodes[self.id].children.iter().map(move |&id| Node { doc, id })
    }

    pub(crate) fn descendants(&self) -> Descendants<'a> {
        Descendants { doc: self.doc, stack: vec![self.id] }
    }

    pub(crate) fn text(&self) -> Option<&'a str> {
        match &self.doc.nodes[self.id].kind {
            NodeKind::Text(t) => Some(t.as_str()),
            NodeKind::Element { .. } => self.doc.nodes[self.id].children.first().and_then(|&cid| match &self.doc.nodes[cid].kind {
                NodeKind::Text(t) => Some(t.as_str()),
                _ => None,
            }),
        }
    }

    pub(crate) fn range(&self) -> Range<usize> {
        match &self.doc.nodes[self.id].kind {
            NodeKind::Element { range, .. } => range.clone(),
            NodeKind::Text(_) => 0..0,
        }
    }
}

#[cfg(test)]
mod cov_tests {
    use super::{Document, ParsingOptions, XML_NS, XMLNS_NS};

    #[test]
    fn xml_text_node_accessors_namespaces_and_nodes_limit() {
        let doc = Document::parse("<root xmlns:a=\"http://example.com/a\">hello<child/></root>").unwrap();
        let root = doc.root_element();
        assert_eq!(root.lookup_prefix(XML_NS), Some("xml"));
        assert_eq!(root.lookup_namespace_uri(Some("xml")), Some(XML_NS));
        assert_eq!(root.lookup_namespace_uri(Some("xmlns")), Some(XMLNS_NS));

        // Text node accessors: attributes, namespaces, lookup_prefix, lookup_namespace_uri, range.
        let text = root.children().find(|c| c.is_text()).unwrap();
        assert_eq!(text.attributes().count(), 0);
        assert_eq!(text.namespaces().count(), 0);
        assert_eq!(text.lookup_prefix("http://example.com/a"), None);
        assert_eq!(text.lookup_namespace_uri(Some("a")), None);
        assert_eq!(text.range(), 0..0);

        // Element whose first child is an element (not text) returns None for text().
        let doc2 = Document::parse("<r><c/></r>").unwrap();
        assert_eq!(doc2.root_element().text(), None);

        // nodes_limit hit on a text node returns Err.
        let opts = ParsingOptions { allow_dtd: false, nodes_limit: 1 };
        assert!(Document::parse_with_options("<a>hi</a>", opts).is_err());

        // max_attrs_total bounds cumulative attributes across elements.
        let xml = "<r a=\"1\" b=\"2\"><c d=\"3\"/></r>";
        assert!(Document::parse_with_limits(xml, ParsingOptions::default(), 3).is_ok());
        assert!(Document::parse_with_limits(xml, ParsingOptions::default(), 2).is_err());

        // own_namespaces reports only declarations written on the element itself.
        let child = root.children().find(|c| c.is_element()).unwrap();
        assert_eq!(root.own_namespaces().collect::<Vec<_>>(), vec![(Some("a"), "http://example.com/a")]);
        assert!(child.own_namespaces().next().is_none());
        assert!(text.own_namespaces().next().is_none());

        // resolve_ns handles the reserved xmlns prefix.
        assert_eq!(super::resolve_ns(&std::collections::HashMap::new(), "xmlns", true).unwrap().as_deref(), Some(XMLNS_NS));
    }

    #[test]
    fn namespace_inheritance_shadowing_unbinding_and_large_fanout() {
        use std::fmt::Write;
        let xml = r#"<root xmlns="urn:default" xmlns:a="urn:a1"><plain/><inner xmlns="" xmlns:a="urn:a2"><leaf/><unbind xmlns:a=""/></inner><after/></root>"#;
        let doc = Document::parse(xml).unwrap();
        let root = doc.root_element();
        assert_eq!(root.lookup_prefix("urn:a1"), Some("a"));
        let children: Vec<_> = root.children().collect();
        assert_eq!(children[0].lookup_namespace_uri(None), Some("urn:default"));
        assert_eq!(children[0].lookup_namespace_uri(Some("a")), Some("urn:a1"));
        assert_eq!(children[1].namespaces().len(), 1);
        assert_eq!(children[1].lookup_namespace_uri(None), None);
        assert_eq!(children[1].lookup_namespace_uri(Some("a")), Some("urn:a2"));
        assert_eq!(children[1].lookup_prefix("urn:a1"), None);
        assert_eq!(children[1].lookup_prefix("urn:a2"), Some("a"));
        assert_eq!(children[1].lookup_prefix(""), None);
        let inner_kids: Vec<_> = children[1].children().collect();
        assert_eq!(inner_kids[0].lookup_namespace_uri(None), None);
        assert_eq!(inner_kids[0].lookup_namespace_uri(Some("a")), Some("urn:a2"));
        assert_eq!(inner_kids[1].lookup_namespace_uri(Some("a")), None);
        assert_eq!(inner_kids[1].lookup_prefix("urn:a2"), None);
        assert_eq!(inner_kids[1].namespaces().len(), 0);
        assert_eq!(children[2].lookup_namespace_uri(None), Some("urn:default"));
        assert_eq!(children[2].lookup_namespace_uri(Some("a")), Some("urn:a1"));
        assert!(matches!(
            Document::parse(r#"<root xmlns:a="urn:a1"><unbind xmlns:a=""><a:x/></unbind></root>"#),
            Err(ref e) if e.contains("undeclared namespace prefix: a")
        ));

        // Many namespaces inherited across many child elements, including 1-xmlns-per-child fanout.
        let mut big = String::from("<root");
        for i in 0..200 {
            let _ = write!(big, " xmlns:n{i}=\"urn:{i}\"");
        }
        big.push('>');
        for _ in 0..1_000 {
            big.push_str("<c/>");
        }
        for i in 0..1_000 {
            let _ = write!(big, "<d xmlns:x=\"urn:x{i}\"/>");
        }
        big.push_str("</root>");
        let big_doc = Document::parse(&big).unwrap();
        let mut kids = big_doc.root_element().children();
        let first_plain = kids.next().unwrap();
        assert_eq!(first_plain.namespaces().len(), 200);
        assert_eq!(first_plain.lookup_namespace_uri(Some("n199")), Some("urn:199"));
        let first_delta = kids.nth(999).unwrap();
        assert_eq!(first_delta.namespaces().len(), 201);
        assert_eq!(first_delta.lookup_namespace_uri(Some("x")), Some("urn:x0"));
        assert_eq!(first_delta.lookup_namespace_uri(Some("n199")), Some("urn:199"));
    }
}
